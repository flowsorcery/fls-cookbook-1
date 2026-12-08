//! Chapter 14: Watchdogs and Priority Tiers — ESP32-S3.
//!
//! Demonstrates:
//! - Recipe 14.1: Hardware `TIMG0` MWDT (`Wdt<TIMG0>`, 8 s window) + `esp_hal::system::reset_reason()`
//!   & `.noinit` last-state forensics at boot, fed on Rule W1 forward progress (`machine_task`)
//! - Recipe 14.2: Fast 10 ms producer tier on `esp_rtos::embassy::InterruptExecutor<1>`
//!   (`FROM_CPU_INTR1` at `Priority::Priority2`)
//! - Recipe 14.3: Cross-tier `Channel<CriticalSectionRawMutex, AppEvent, 32>` with `try_send`
//! - Hold onboard BOOT button >= 1.5 s to latch `SABOTAGE` (stops feeding so MWDT resets board)
//!
//! Hardware pins, clocks, MWDT setup, `.noinit` forensics, and `InterruptExecutor<1>` live in
//! `cookbook-boards` (`cookbook_boards::wdt`).
//!
//! Priority Table (Xtensa LX7, usable Rust levels Priority1..Priority3):
//! | Tier             | Priority  | Owner                                        |
//! |------------------|-----------|----------------------------------------------|
//! | Hardware IRQs    | Priority3 | DMA, GPIO, TIMG1 time driver                 |
//! | InterruptExec    | Priority2 | `FROM_CPU_INTR1` -> `fast_sampler` (10 ms)   |
//! | Thread executor  | thread    | `machine_task`, `button`, `led`              |

#![no_std]
#![no_main]

use ch14_watchdogs_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::wdt as bsp;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use defmt::{error, info};
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Ticker, Timer};
use esp_backtrace as _;
use esp_hal as _;
use esp_println as _;
use esp_rtos as _;
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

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

fn record_state(leaf: &str) {
    bsp::record_state_code(encode_state(leaf));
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
type LedTx = Sender<'static, CriticalSectionRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, CriticalSectionRawMutex, LedCmd, 8>;

// Rule M3/M5: CriticalSectionRawMutex — crossed by fast_sampler on FROM_CPU_INTR1 @ Priority2.
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, 32>> = StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static PUBLISH_GO: Signal<CriticalSectionRawMutex, ()> = Signal::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static LED_CELL: StaticCell<Channel<CriticalSectionRawMutex, LedCmd, 8>> = StaticCell::new();
static SAMPLER_ACTIVE: AtomicBool = AtomicBool::new(false);
static SABOTAGE: AtomicBool = AtomicBool::new(false);
static DROPPED_SAMPLES: AtomicU32 = AtomicU32::new(0);

/// High-priority interrupt-executor producer (FROM_CPU_INTR1 @ Priority2).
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
    record_state(last_leaf);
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
                        wdt.feed();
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
                error!("[wdt] SABOTAGE active — withholding MWDT feed! Reset in <=8 s");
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
                record_state(last_leaf);
            }
            if progressed && !SABOTAGE.load(Ordering::Acquire) {
                wdt.feed();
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

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let io = bsp::init();
    info!(
        "14-watchdogs esp32s3 ready (reset cause: {}, last state: {})",
        io.reset_cause,
        state_name(io.prev_state_code)
    );

    let events = EVENTS_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());

    io.spawner_high
        .spawn(fast_sampler(events.sender()).expect("spawn fast_sampler"));

    spawner.spawn(button_task(io.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(publisher_task(events.sender()).expect("spawn publisher_task"));
    spawner
        .spawn(machine_task(events.receiver(), leds.sender(), io.wdt).expect("spawn machine_task"));
    spawner.spawn(led_worker(leds.receiver(), io.led).expect("spawn led_worker"));
}
