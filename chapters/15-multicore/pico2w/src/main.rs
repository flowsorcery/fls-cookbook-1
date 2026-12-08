//! Chapter 15: Two Cores — Multicore Embassy — Pico 2 W.
//!
//! Demonstrates:
//! - Recipe 15.1: Waking Core 1 via `spawn_core1(c0.core1, stack, ...)` with two
//!   heartbeats of unlike periods (`1000 ms` on Core 0, `700 ms` on Core 1)
//! - Recipe 15.2: Cross-core `Channel<CriticalSectionRawMutex, AppEvent, 32>` over
//!   RP2350 hardware spinlocks (`critical-section-impl`) + hop-latency probe pins
//!   (`pin_send` owned by Core 1, `pin_hop` owned by Core 0)
//! - Recipe 15.3: Per-core NVIC partitioning — `SWI_IRQ_1` configured and started
//!   *inside* Core 1's entry closure so its interrupts land in Core 1's NVIC bank
//!
//! Hardware pins and clocks are isolated in `cookbook-boards` (`cookbook_boards::multicore`).
//!
//! Priority Table (RP2350 dual Cortex-M33, per-core 2-bit NVIC P0..P3):
//! | Core   | Tier            | Priority | Owner                                  |
//! |--------|-----------------|----------|----------------------------------------|
//! | Core 0 | Hardware / Thread| P0 / P3 | `machine_task`, `core0_beat`, `led`    |
//! | Core 1 | InterruptExec   | P1       | `SWI_IRQ_1` -> `core1_fast_sampler`    |
//! | Core 1 | Thread executor | P3       | `core1_heartbeat`                      |

#![no_std]
#![no_main]

use ch15_multicore_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::multicore as bsp;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use defmt::info;
use defmt_rtt as _;
use embassy_executor::{Executor, InterruptExecutor, Spawner};
use embassy_futures::select::{select, Either};
use embassy_rp::interrupt::{self, InterruptExt};
use embassy_rp::multicore::{spawn_core1, Stack};
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Ticker, Timer};
use panic_probe as _;
use static_cell::StaticCell;

static CORE1_STACK: StaticCell<Stack<4096>> = StaticCell::new();
static CORE1_EXECUTOR: StaticCell<Executor> = StaticCell::new();
static EXECUTOR_C1_HIGH: InterruptExecutor = InterruptExecutor::new();

#[embassy_rp::interrupt]
// SAFETY: Hardware interrupt vector for SWI_IRQ_1; exclusively dispatches EXECUTOR_C1_HIGH.
unsafe fn SWI_IRQ_1() {
    // SAFETY: EXECUTOR_C1_HIGH is started on Core 1 for SWI_IRQ_1 and only polled from this ISR.
    unsafe { EXECUTOR_C1_HIGH.on_interrupt() }
}

#[derive(Clone, Copy)]
pub enum AppEvent {
    Machine(HsmEvent),
    Core1Sample(u32),
    ButtonPressed,
}

#[derive(Clone, Copy)]
pub enum Core1Cmd {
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
type CmdTx = Sender<'static, CriticalSectionRawMutex, Core1Cmd, 8>;
type CmdRx = Receiver<'static, CriticalSectionRawMutex, Core1Cmd, 8>;
type LedTx = Sender<'static, ThreadModeRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, ThreadModeRawMutex, LedCmd, 8>;

// Rule M4/M5: CriticalSectionRawMutex — cross-core + interrupt-executor channel (Core 1 SWI_IRQ_1 -> Core 0).
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, 32>> = StaticCell::new();
// Rule M4/M5: CriticalSectionRawMutex — cross-core command channel (Core 0 -> Core 1 SWI_IRQ_1).
static CORE1_CMD_CELL: StaticCell<Channel<CriticalSectionRawMutex, Core1Cmd, 8>> =
    StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — machine_task and led_worker share Core 0 thread-mode executor.
static LED_CELL: StaticCell<Channel<ThreadModeRawMutex, LedCmd, 8>> = StaticCell::new();
static CORE1_PAUSED: AtomicBool = AtomicBool::new(false);
static DROPPED_SAMPLES: AtomicU32 = AtomicU32::new(0);

/// Runs on Core 1's InterruptExecutor (`SWI_IRQ_1` @ P1).
#[embassy_executor::task]
async fn core1_fast_sampler(mut pin_send: bsp::ProbePin, cmds: CmdRx, events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_millis(10));
    let mut seq: u32 = 0;

    loop {
        while let Ok(cmd) = cmds.try_receive() {
            match cmd {
                Core1Cmd::SetPaused(p) => CORE1_PAUSED.store(p, Ordering::Relaxed),
            }
        }
        ticker.next().await;
        if CORE1_PAUSED.load(Ordering::Relaxed) {
            continue;
        }
        seq = seq.wrapping_add(1);
        pin_send.set_high();
        if events.try_send(AppEvent::Core1Sample(seq)).is_err() {
            DROPPED_SAMPLES.fetch_add(1, Ordering::Relaxed);
        }
        pin_send.set_low();
    }
}

/// Runs on Core 1's thread-mode executor.
#[embassy_executor::task]
async fn core1_heartbeat() {
    let mut ticker = Ticker::every(Duration::from_millis(700));
    let mut beat: u32 = 0;
    loop {
        ticker.next().await;
        beat = beat.wrapping_add(1);
        if !CORE1_PAUSED.load(Ordering::Relaxed) {
            info!("[core1] beat1={}", beat);
        }
    }
}

/// Runs on Core 0's thread-mode executor.
#[embassy_executor::task]
async fn core0_heartbeat() {
    let mut ticker = Ticker::every(Duration::from_millis(1000));
    let mut beat: u32 = 0;
    loop {
        ticker.next().await;
        beat = beat.wrapping_add(1);
        info!("[core0] beat0={}", beat);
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

fn dispatch_action(action: &str, core1_cmds: &CmdTx, led: &LedTx) {
    match action {
        "start_sampler" => {
            let _ = core1_cmds.try_send(Core1Cmd::SetPaused(false));
            let _ = led.try_send(LedCmd::SlowBeat);
        }
        "connect_network" => {
            let _ = core1_cmds.try_send(Core1Cmd::SetPaused(false));
            let _ = led.try_send(LedCmd::BlinkFast);
        }
        "shut_down_radios" => {
            let _ = core1_cmds.try_send(Core1Cmd::SetPaused(true));
            let _ = led.try_send(LedCmd::Off);
        }
        _ => {}
    }
}

#[embassy_executor::task]
async fn machine_task(mut pin_hop: bsp::ProbePin, events: EventRx, core1_cmds: CmdTx, led: LedTx) {
    let mut rt = HsmRuntime::new(0);
    let mut last_leaf = rt.snapshot().leaf_state;
    let mut sample_count: u32 = 0;
    let (init_acts, init_n) = rt.drain_actions();
    for &action in init_acts[..init_n].iter().flatten() {
        dispatch_action(action, &core1_cmds, &led);
    }

    loop {
        let ev = events.receive().await;
        pin_hop.set_high();

        let mut hsm_ev: Option<HsmEvent> = None;
        match ev {
            AppEvent::Core1Sample(seq) => {
                sample_count = sample_count.wrapping_add(1);
                if sample_count % 200 == 0 {
                    info!(
                        "[core0] 200 cross-core samples (seq={}, dropped={}) -> SampleReady",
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
                dispatch_action(action, &core1_cmds, &led);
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
    let (c0, c1) = bsp::init();
    info!("15-multicore pico2w ready");

    let events = EVENTS_CELL.init(Channel::new());
    let core1_cmds = CORE1_CMD_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());

    let c1_events = events.sender();
    let c1_cmds_rx = core1_cmds.receiver();
    let stack = CORE1_STACK.init(Stack::new());

    spawn_core1(c0.core1, stack, move || {
        // Per-core NVIC rule (Ch 15): enable SWI_IRQ_1 inside Core 1's closure.
        interrupt::SWI_IRQ_1.set_priority(interrupt::Priority::P1);
        let spawner_c1_fast = EXECUTOR_C1_HIGH.start(interrupt::SWI_IRQ_1);
        spawner_c1_fast.spawn(
            core1_fast_sampler(c1.pin_send, c1_cmds_rx, c1_events)
                .expect("spawn core1_fast_sampler"),
        );

        let executor1 = CORE1_EXECUTOR.init(Executor::new());
        executor1.run(|spawner1| {
            spawner1.spawn(core1_heartbeat().expect("spawn core1_heartbeat"));
        });
    });

    spawner.spawn(core0_heartbeat().expect("spawn core0_heartbeat"));
    spawner.spawn(button_task(c0.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(publisher_task(events.sender()).expect("spawn publisher_task"));
    spawner.spawn(
        machine_task(
            c0.pin_hop,
            events.receiver(),
            core1_cmds.sender(),
            leds.sender(),
        )
        .expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), c0.led).expect("spawn led_worker"));
}
