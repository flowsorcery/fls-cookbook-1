//! Chapter 15: Two Cores — Multicore Embassy — ESP32-S3.
//!
//! Demonstrates:
//! - Recipe 15.1: Waking the APP core (Core 1) via `esp_rtos::start_second_core`
//!   with two heartbeats of unlike periods (`1000 ms` on PRO/Core 0, `700 ms` on APP/Core 1)
//! - Recipe 15.2: Cross-core `Channel<CriticalSectionRawMutex, AppEvent, 32>` +
//!   hop-latency probe pins (`pin_send` owned by APP core, `pin_hop` owned by PRO core)
//! - Recipe 15.3: Per-CPU interrupt partitioning — `InterruptExecutor<2>` (`FROM_CPU_INTR2`
//!   at `Priority::Priority2`) started *inside* the APP core closure
//!
//! Hardware pins and clocks are isolated in `cookbook-boards` (`cookbook_boards::multicore`).
//!
//! Priority Table (ESP32-S3 dual Xtensa LX7, per-CPU Priority1..Priority3):
//! | Core       | Tier            | Priority  | Owner                                    |
//! |------------|-----------------|-----------|------------------------------------------|
//! | PRO (Core0)| Hardware / Thread| P3 / thr | `machine_task`, `core0_beat`, `led`      |
//! | APP (Core1)| InterruptExec   | Priority2 | `FROM_CPU_INTR2` -> `core1_fast_sampler` |
//! | APP (Core1)| Thread executor | thread    | `core1_heartbeat`                        |

#![no_std]
#![no_main]

use ch15_multicore_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::multicore as bsp;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use defmt::info;
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Ticker, Timer};
use esp_backtrace as _;
use esp_hal as _;
use esp_hal::interrupt::Priority;
use esp_hal::system::Stack;
use esp_println as _;
use esp_rtos::embassy::{Executor as AppExecutor, InterruptExecutor};
use static_cell::{ConstStaticCell, StaticCell};

esp_bootloader_esp_idf::esp_app_desc!();

static APP_CORE_STACK: ConstStaticCell<Stack<8192>> = ConstStaticCell::new(Stack::new());
static APP_CORE_EXECUTOR: StaticCell<AppExecutor> = StaticCell::new();
static EXECUTOR_C1_HIGH: StaticCell<InterruptExecutor<2>> = StaticCell::new();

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
type LedTx = Sender<'static, CriticalSectionRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, CriticalSectionRawMutex, LedCmd, 8>;

// Rule M4/M5: CriticalSectionRawMutex — cross-core + interrupt-executor channel (APP core FROM_CPU_INTR2 -> PRO core).
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, 32>> = StaticCell::new();
// Rule M4/M5: CriticalSectionRawMutex — cross-core command channel (PRO core -> APP core FROM_CPU_INTR2).
static CORE1_CMD_CELL: StaticCell<Channel<CriticalSectionRawMutex, Core1Cmd, 8>> =
    StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static LED_CELL: StaticCell<Channel<CriticalSectionRawMutex, LedCmd, 8>> = StaticCell::new();
static CORE1_PAUSED: AtomicBool = AtomicBool::new(false);
static DROPPED_SAMPLES: AtomicU32 = AtomicU32::new(0);

/// Runs on APP core's InterruptExecutor (`FROM_CPU_INTR2` @ Priority2).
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

/// Runs on APP core's thread-mode executor.
#[embassy_executor::task]
async fn core1_heartbeat() {
    let mut ticker = Ticker::every(Duration::from_millis(700));
    let mut beat: u32 = 0;
    loop {
        ticker.next().await;
        beat = beat.wrapping_add(1);
        if !CORE1_PAUSED.load(Ordering::Relaxed) {
            info!("[app-core1] beat1={}", beat);
        }
    }
}

/// Runs on PRO core's thread-mode executor.
#[embassy_executor::task]
async fn core0_heartbeat() {
    let mut ticker = Ticker::every(Duration::from_millis(1000));
    let mut beat: u32 = 0;
    loop {
        ticker.next().await;
        beat = beat.wrapping_add(1);
        info!("[pro-core0] beat0={}", beat);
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
                        "[pro-core0] 200 cross-core samples (seq={}, dropped={}) -> SampleReady",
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

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let (c0, c1) = bsp::init();
    info!("15-multicore esp32s3 ready");

    let events = EVENTS_CELL.init(Channel::new());
    let core1_cmds = CORE1_CMD_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());

    let c1_events = events.sender();
    let c1_cmds_rx = core1_cmds.receiver();

    esp_rtos::start_second_core(c0.cpu_ctrl, c0.intr1, APP_CORE_STACK.take(), move || {
        let exec_high = EXECUTOR_C1_HIGH.init(InterruptExecutor::new(c1.intr2));
        let spawner_c1_fast = exec_high.start(Priority::Priority2);
        spawner_c1_fast.spawn(
            core1_fast_sampler(c1.pin_send, c1_cmds_rx, c1_events)
                .expect("spawn core1_fast_sampler"),
        );

        let exec_c1 = APP_CORE_EXECUTOR.init(AppExecutor::new());
        exec_c1.run(|spawner1| {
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
