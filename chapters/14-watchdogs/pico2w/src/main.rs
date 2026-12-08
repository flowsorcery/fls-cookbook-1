//! Chapter 14: Watchdogs and Priority Tiers — Pico 2 W.
//!
//! Demonstrates:
//! - Recipe 14.1: Hardware RP2350 `Watchdog` (8 s window, well under 16.7 s ceiling) +
//!   `reset_reason()` & `scratch0` last-state forensics at boot, fed on Rule W1 forward progress
//! - Recipe 14.2: Fast 10 ms producer tier on `InterruptExecutor` (`SWI_IRQ_0` at `P1`)
//! - Recipe 14.3: Cross-tier `Channel<CriticalSectionRawMutex, AppEvent, 32>` with `try_send`
//! - Hold user button >= 1.5 s to latch `SABOTAGE` (stops feeding so WATCHDOG resets board)
//!
//! Hardware pins, clocks, watchdog setup, and `SWI_IRQ_0` priority are isolated in
//! `cookbook-boards` (`cookbook_boards::wdt`).
//!
//! Priority Table (RP2350 Cortex-M33, 2-bit NVIC P0..P3):
//! | Tier             | Priority | Owner                              |
//! |------------------|----------|------------------------------------|
//! | Hardware IRQs    | P0       | DMA, PIO, GPIO                     |
//! | InterruptExec    | P1       | `SWI_IRQ_0` -> `fast_sampler`      |
//! | Thread executor  | P3       | `machine_task`, `button`, `led`    |

#![no_std]
#![no_main]

use ch14_watchdogs_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::wdt as bsp;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use defmt::{error, info};
use defmt_rtt as _;
use embassy_executor::{InterruptExecutor, Spawner};
use embassy_futures::select::{select, Either};
use embassy_rp::interrupt;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Ticker, Timer};
use panic_probe as _;
use static_cell::StaticCell;

static EXECUTOR_HIGH: InterruptExecutor = InterruptExecutor::new();

#[embassy_rp::interrupt]
// SAFETY: Hardware interrupt vector for SWI_IRQ_0; exclusively dispatches EXECUTOR_HIGH.
unsafe fn SWI_IRQ_0() {
    // SAFETY: EXECUTOR_HIGH is started for SWI_IRQ_0 in main and only polled from this ISR.
    unsafe { EXECUTOR_HIGH.on_interrupt() }
}

fn encode_state(leaf: &str) -> u32 {
    match leaf {
        "Sensing" => 1,
        "Publishing" => 2,
        "LowPower" => 3,
        _ => 0,
    }
}

fn state_name(code: u32) -> &'static str {
    match code {
        1 => "Sensing",
        2 => "Publishing",
        3 => "LowPower",
        _ => "none",
    }
}

#[derive(Clone, Copy)]
pub enum AppEvent {
    Machine(HsmEvent),
    FastSample(u32),
    ButtonShort,
    SabotageTriggered,
}

#[derive(defmt::Format, Clone, Copy)]
pub enum LedCmd {
    Off,
    Solid,
    SlowBeat,
    BlinkFast,
}

type EventTx = Sender<'static, CriticalSectionRawMutex, AppEvent, 32>;
type EventRx = Receiver<'static, CriticalSectionRawMutex, AppEvent, 32>;
type LedTx = Sender<'static, ThreadModeRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, ThreadModeRawMutex, LedCmd, 8>;

// Rule M3/M5: CriticalSectionRawMutex — crossed by fast_sampler on SWI_IRQ_0 @ P1 InterruptExecutor.
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, 32>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — machine_task and publisher_task share the thread-mode executor.
static PUBLISH_GO: Signal<ThreadModeRawMutex, ()> = Signal::new();
// Rule M2/M5: ThreadModeRawMutex — machine_task and led_worker share the thread-mode executor.
static LED_CELL: StaticCell<Channel<ThreadModeRawMutex, LedCmd, 8>> = StaticCell::new();
static SAMPLER_ACTIVE: AtomicBool = AtomicBool::new(false);
static SABOTAGE: AtomicBool = AtomicBool::new(false);
static DROPPED_SAMPLES: AtomicU32 = AtomicU32::new(0);

/// High-priority interrupt-executor producer (runs on SWI_IRQ_0 @ P1).
/// Never awaits a channel send (`try_send` only — Rule M6).
#[embassy_executor::task]
async fn fast_sampler(events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_millis(10));
    let mut seq: u32 = 0;

    loop {
        ticker.next().await;
        if !SAMPLER_ACTIVE.load(Ordering::Acquire) {
            continue;
        }
        seq = seq.wrapping_add(1);
        if events.try_send(AppEvent::FastSample(seq)).is_err() {
            DROPPED_SAMPLES.fetch_add(1, Ordering::Relaxed);
        }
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
        if button.is_high() {
            continue;
        }
        match select(
            Timer::after(Duration::from_millis(1500)),
            button.wait_for_rising_edge(),
        )
        .await
        {
            Either::First(_) => {
                events.send(AppEvent::SabotageTriggered).await;
                button.wait_for_rising_edge().await;
            }
            Either::Second(_) => {
                events.send(AppEvent::ButtonShort).await;
            }
        }
    }
}

#[embassy_executor::task]
async fn publisher_task(events: EventTx) {
    loop {
        PUBLISH_GO.wait().await;
        Timer::after(Duration::from_millis(400)).await;
        events.send(AppEvent::Machine(HsmEvent::Published)).await;
    }
}

fn dispatch_action(action: &str, led: &LedTx) {
    match action {
        "start_sampler" => {
            SAMPLER_ACTIVE.store(true, Ordering::Release);
            if !SABOTAGE.load(Ordering::Acquire) {
                let _ = led.try_send(LedCmd::SlowBeat);
            }
        }
        "connect_network" => {
            PUBLISH_GO.signal(());
            if !SABOTAGE.load(Ordering::Acquire) {
                let _ = led.try_send(LedCmd::BlinkFast);
            }
        }
        "shut_down_radios" => {
            SAMPLER_ACTIVE.store(false, Ordering::Release);
            if !SABOTAGE.load(Ordering::Acquire) {
                let _ = led.try_send(LedCmd::Off);
            }
        }
        _ => {}
    }
}

#[embassy_executor::task]
async fn machine_task(events: EventRx, led: LedTx, mut wdt: bsp::WatchdogHandle) {
    let mut rt = HsmRuntime::new(0);
    let mut last_leaf = rt.snapshot().leaf_state;
    let mut fast_count: u32 = 0;
    wdt.set_scratch(0, encode_state(last_leaf));
    let (init_acts, init_n) = rt.drain_actions();
    for &action in init_acts[..init_n].iter().flatten() {
        dispatch_action(action, &led);
    }

    loop {
        let ev = if last_leaf == "LowPower" {
            match select(events.receive(), Timer::after(Duration::from_secs(4))).await {
                Either::First(ev) => ev,
                Either::Second(()) => {
                    // Rule W1 hardware accommodation: STM32U545 IWDG cannot be paused once
                    // unleashed, so LowPower uses a dedicated sleep-keepalive arm while
                    // Sensing is intentionally paused.
                    if !SABOTAGE.load(Ordering::Acquire) {
                        wdt.feed(bsp::WDT_WINDOW);
                    }
                    continue;
                }
            }
        } else {
            events.receive().await
        };
        let mut hsm_ev: Option<HsmEvent> = None;

        match ev {
            AppEvent::FastSample(seq) => {
                fast_count = fast_count.wrapping_add(1);
                if fast_count % 200 == 0 {
                    info!(
                        "[fast-tier] 200 samples (seq={}, dropped={}) -> SampleReady",
                        seq,
                        DROPPED_SAMPLES.load(Ordering::Relaxed)
                    );
                    hsm_ev = Some(HsmEvent::SampleReady);
                }
            }
            AppEvent::Machine(m_ev) => {
                hsm_ev = Some(m_ev);
            }
            // The producer reports the press; the chart gives it its meaning
            // in each state.
            AppEvent::ButtonShort => hsm_ev = Some(HsmEvent::ButtonShort),
            AppEvent::SabotageTriggered => {
                SABOTAGE.store(true, Ordering::Release);
                error!("[wdt] SABOTAGE active — withholding watchdog feed! Reset in <=8 s");
                let _ = led.try_send(LedCmd::Solid);
            }
        }

        if let Some(step_ev) = hsm_ev {
            let (snap, acts, n, _, _) = rt.step_and_collect(step_ev);
            for &action in acts[..n].iter().flatten() {
                dispatch_action(action, &led);
            }
            let progressed = snap.leaf_state != last_leaf || n > 0;
            if snap.leaf_state != last_leaf {
                info!("[machine] {} -> {}", last_leaf, snap.leaf_state);
                last_leaf = snap.leaf_state;
                wdt.set_scratch(0, encode_state(last_leaf));
            }
            if progressed && !SABOTAGE.load(Ordering::Acquire) {
                wdt.feed(bsp::WDT_WINDOW);
            }
        }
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
            LedCmd::Solid => {
                led.set_high();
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
    let io = bsp::init();
    info!(
        "14-watchdogs pico2w ready (reset cause: {}, last state: {})",
        io.reset_cause,
        state_name(io.prev_state_code)
    );

    let events = EVENTS_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());

    let spawner_high = EXECUTOR_HIGH.start(interrupt::SWI_IRQ_0);
    spawner_high.spawn(fast_sampler(events.sender()).expect("spawn fast_sampler"));

    spawner.spawn(button_task(io.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(publisher_task(events.sender()).expect("spawn publisher_task"));
    spawner
        .spawn(machine_task(events.receiver(), leds.sender(), io.wdt).expect("spawn machine_task"));
    spawner.spawn(led_worker(leds.receiver(), io.led).expect("spawn led_worker"));
}
