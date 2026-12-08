//! Chapter 15: Two Cores — Multicore Embassy — Nucleo-U545RE (Single-Core Control Group).
//!
//! Demonstrates:
//! - Portability by subtraction: the single-core Nucleo runs the exact same
//!   Channel-isolated Domain 0 / Domain 1 topology by collapsing Core 1 onto
//!   a high-priority `InterruptExecutor` (`TIM7` at `P5`) while Domain 0 runs
//!   on the thread-mode executor (`P15`).
//! - Two heartbeats of unlike periods (`1000 ms` Domain 0, `700 ms` Domain 1) proving
//!   concurrent preemption in one shared log.
//! - Recipe 15.2 hop-latency probe pins: `pin_send` (Domain 1) and
//!   `pin_hop` (Domain 0), strictly partitioned per domain.
//!
//! Hardware pins, clocks, and `TIM7` priority are isolated in `cookbook-boards`
//! (`cookbook_boards::multicore`).
//!
//! Priority Table (STM32U545RE, 4-bit NVIC P0..P15):
//! | Tier             | Priority | Owner                                       |
//! |------------------|----------|---------------------------------------------|
//! | Hardware IRQs    | P2       | EXTI13, time driver                         |
//! | Domain 1 (fast)  | P5       | `TIM7` -> `fast_sampler`, `domain1_beat`    |
//! | Domain 0 (main)  | P15      | `machine_task`, `domain0_beat`, `led`       |

#![no_std]
#![no_main]

use ch15_multicore_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::multicore as bsp;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use defmt::info;
use defmt_rtt as _;
use embassy_executor::{InterruptExecutor, Spawner};
use embassy_futures::select::{select, Either};
use embassy_stm32::interrupt;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Ticker, Timer};
use panic_probe as _;
use static_cell::StaticCell;

static EXECUTOR_DOMAIN1: InterruptExecutor = InterruptExecutor::new();

#[cortex_m_rt::interrupt]
// SAFETY: Hardware interrupt vector for TIM7; exclusively dispatches EXECUTOR_DOMAIN1.
unsafe fn TIM7() {
    // SAFETY: EXECUTOR_DOMAIN1 is started for TIM7 in main and only polled from this ISR.
    unsafe { EXECUTOR_DOMAIN1.on_interrupt() }
}

#[derive(Clone, Copy)]
pub enum AppEvent {
    Machine(HsmEvent),
    Domain1Sample(u32),
    ButtonPressed,
}

#[derive(Clone, Copy)]
pub enum Domain1Cmd {
    SetPaused(bool),
}

#[derive(defmt::Format, Clone, Copy)]
pub enum LedCmd {
    Off,
    SlowBeat,
    BlinkFast,
}

type EventTx = Sender<'static, CriticalSectionRawMutex, AppEvent, 32>;
type EventRx = Receiver<'static, CriticalSectionRawMutex, AppEvent, 32>;
type CmdTx = Sender<'static, CriticalSectionRawMutex, Domain1Cmd, 8>;
type CmdRx = Receiver<'static, CriticalSectionRawMutex, Domain1Cmd, 8>;
type LedTx = Sender<'static, ThreadModeRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, ThreadModeRawMutex, LedCmd, 8>;

// Rule M3/M5: CriticalSectionRawMutex — cross-tier channel (Domain 1 TIM7 @ P5 -> Domain 0 thread executor).
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, 32>> = StaticCell::new();
// Rule M3/M5: CriticalSectionRawMutex — cross-tier command channel (Domain 0 -> Domain 1 TIM7 @ P5).
static DOMAIN1_CMD_CELL: StaticCell<Channel<CriticalSectionRawMutex, Domain1Cmd, 8>> =
    StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — machine_task and led_worker share Domain 0 thread-mode executor.
static LED_CELL: StaticCell<Channel<ThreadModeRawMutex, LedCmd, 8>> = StaticCell::new();
static DOMAIN1_PAUSED: AtomicBool = AtomicBool::new(false);
static DROPPED_SAMPLES: AtomicU32 = AtomicU32::new(0);

#[embassy_executor::task]
async fn domain1_sampler(mut pin_send: bsp::ProbePin, cmds: CmdRx, events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_millis(10));
    let mut seq: u32 = 0;

    loop {
        while let Ok(cmd) = cmds.try_receive() {
            match cmd {
                Domain1Cmd::SetPaused(p) => DOMAIN1_PAUSED.store(p, Ordering::Relaxed),
            }
        }
        ticker.next().await;
        if DOMAIN1_PAUSED.load(Ordering::Relaxed) {
            continue;
        }
        seq = seq.wrapping_add(1);
        pin_send.set_high();
        if events.try_send(AppEvent::Domain1Sample(seq)).is_err() {
            DROPPED_SAMPLES.fetch_add(1, Ordering::Relaxed);
        }
        pin_send.set_low();
    }
}

#[embassy_executor::task]
async fn domain1_heartbeat() {
    let mut ticker = Ticker::every(Duration::from_millis(700));
    let mut beat: u32 = 0;
    loop {
        ticker.next().await;
        beat = beat.wrapping_add(1);
        if !DOMAIN1_PAUSED.load(Ordering::Relaxed) {
            info!("[domain1] beat1={}", beat);
        }
    }
}

#[embassy_executor::task]
async fn domain0_heartbeat() {
    let mut ticker = Ticker::every(Duration::from_millis(1000));
    let mut beat: u32 = 0;
    loop {
        ticker.next().await;
        beat = beat.wrapping_add(1);
        info!("[domain0] beat0={}", beat);
    }
}

#[embassy_executor::task]
async fn button_task(mut button: bsp::ButtonInput, events: EventTx) {
    loop {
        button.wait_for_falling_edge().await;
        loop {
            let quiet = Timer::after(Duration::from_millis(20));
            match select(quiet, button.wait_for_any_edge()).await {
                Either::First(_) => break,
                Either::Second(_) => continue,
            }
        }
        if button.is_low() {
            events.send(AppEvent::ButtonPressed).await;
        }
    }
}

#[embassy_executor::task]
async fn publisher_task(events: EventTx) {
    loop {
        Timer::after(Duration::from_millis(400)).await;
        let _ = events.try_send(AppEvent::Machine(HsmEvent::Published));
    }
}

fn dispatch_action(action: &str, domain1_cmds: &CmdTx, led: &LedTx) {
    match action {
        "start_sampler" => {
            let _ = domain1_cmds.try_send(Domain1Cmd::SetPaused(false));
            let _ = led.try_send(LedCmd::SlowBeat);
        }
        "connect_network" => {
            let _ = domain1_cmds.try_send(Domain1Cmd::SetPaused(false));
            let _ = led.try_send(LedCmd::BlinkFast);
        }
        "shut_down_radios" => {
            let _ = domain1_cmds.try_send(Domain1Cmd::SetPaused(true));
            let _ = led.try_send(LedCmd::Off);
        }
        _ => {}
    }
}

#[embassy_executor::task]
async fn machine_task(
    mut pin_hop: bsp::ProbePin,
    events: EventRx,
    domain1_cmds: CmdTx,
    led: LedTx,
) {
    let mut rt = HsmRuntime::new(0);
    let mut last_leaf = rt.snapshot().leaf_state;
    let mut sample_count: u32 = 0;
    let (init_acts, init_n) = rt.drain_actions();
    for &action in init_acts[..init_n].iter().flatten() {
        dispatch_action(action, &domain1_cmds, &led);
    }

    loop {
        let ev = events.receive().await;
        pin_hop.set_high();

        let mut hsm_ev: Option<HsmEvent> = None;
        match ev {
            AppEvent::Domain1Sample(seq) => {
                sample_count = sample_count.wrapping_add(1);
                if sample_count % 200 == 0 {
                    info!(
                        "[domain0] 200 cross-domain samples (seq={}, dropped={}) -> SampleReady",
                        seq,
                        DROPPED_SAMPLES.load(Ordering::Relaxed)
                    );
                    hsm_ev = Some(HsmEvent::SampleReady);
                }
            }
            AppEvent::Machine(m_ev) => hsm_ev = Some(m_ev),
            // The producer reports the press; the chart gives it its meaning
            // in each state.
            AppEvent::ButtonPressed => hsm_ev = Some(HsmEvent::ButtonShort),
        }

        if let Some(step_ev) = hsm_ev {
            let (snap, acts, n, _, _) = rt.step_and_collect(step_ev);
            for &action in acts[..n].iter().flatten() {
                dispatch_action(action, &domain1_cmds, &led);
            }
            if snap.leaf_state != last_leaf {
                info!("[machine] {} -> {}", last_leaf, snap.leaf_state);
                last_leaf = snap.leaf_state;
            }
        }

        pin_hop.set_low();
    }
}

#[embassy_executor::task]
async fn led_worker(cmds: LedRx, mut led: bsp::LedOutput) {
    let mut mode = LedCmd::SlowBeat;
    let mut slow_ticker = Ticker::every(Duration::from_millis(1000));
    let mut fast_ticker = Ticker::every(Duration::from_millis(120));

    loop {
        match mode {
            LedCmd::Off => {
                led.set_low();
                mode = cmds.receive().await;
            }
            LedCmd::SlowBeat => match select(slow_ticker.next(), cmds.receive()).await {
                Either::First(_) => led.toggle(),
                Either::Second(next_mode) => mode = next_mode,
            },
            LedCmd::BlinkFast => match select(fast_ticker.next(), cmds.receive()).await {
                Either::First(_) => led.toggle(),
                Either::Second(next_mode) => mode = next_mode,
            },
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let (d0, d1) = bsp::init();
    info!("15-multicore nucleo_u545 ready (single-core control group)");

    let events = EVENTS_CELL.init(Channel::new());
    let domain1_cmds = DOMAIN1_CMD_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());

    let spawner_d1 = EXECUTOR_DOMAIN1.start(interrupt::TIM7);
    spawner_d1.spawn(
        domain1_sampler(d1.pin_send, domain1_cmds.receiver(), events.sender())
            .expect("spawn domain1_sampler"),
    );
    spawner_d1.spawn(domain1_heartbeat().expect("spawn domain1_heartbeat"));

    spawner.spawn(domain0_heartbeat().expect("spawn domain0_heartbeat"));
    spawner.spawn(button_task(d0.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(publisher_task(events.sender()).expect("spawn publisher_task"));
    spawner.spawn(
        machine_task(
            d0.pin_hop,
            events.receiver(),
            domain1_cmds.sender(),
            leds.sender(),
        )
        .expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), d0.led).expect("spawn led_worker"));
}
