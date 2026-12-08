//! Chapter 11: ADC, Batteries, and Power Awareness — ESP32-S3.
//!
//! Demonstrates:
//! - Recipe 11.1: Calibrated ADC read (11 dB attenuation, curve-fit mV calibration,
//!   2:1 divider) with 4-sample averaging and 3-strike debounce before posting `BatteryLow`
//! - Recipe 11.2: Low power as a state (`ch11_power_actors` `LowPower` + `operational_mode` superstate)
//!   with ordered teardown (radio -> sensor rail -> cadence -> BSP light-sleep quiesce)
//! - Lock-free `BATTERY_MV: AtomicU16` status register updated by the battery producer
//!
//! Hardware pins, clocks, ADC setup, and sleep hooks are isolated in `cookbook-boards` (`cookbook_boards::power`).

#![no_std]
#![no_main]

use ch11_power_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::power as bsp;
use core::sync::atomic::{AtomicU16, Ordering};
use defmt::{debug, info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Ticker, Timer};
use esp_backtrace as _;
use esp_hal as _;
use esp_println as _;
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

const EMPTY_MV: u16 = 3400;
const CADENCE_ACTIVE: Duration = Duration::from_secs(2);
const CADENCE_LOW_POWER: Duration = Duration::from_secs(300);

#[derive(Clone, Copy)]
pub enum AppEvent {
    Machine(HsmEvent),
    ButtonShort,
}

#[derive(defmt::Format, Clone, Copy)]
pub enum SamplerCmd {
    SetPower(bool),
    SetCadence(Duration),
}

#[derive(defmt::Format, Clone, Copy)]
pub enum PublishCmd {
    Publish,
    Shutdown,
}

#[derive(defmt::Format, Clone, Copy)]
pub enum LedCmd {
    Off,
    SlowBeat,
    BlinkFast,
}

type EventTx = Sender<'static, CriticalSectionRawMutex, AppEvent, 16>;
type EventRx = Receiver<'static, CriticalSectionRawMutex, AppEvent, 16>;
type SamplerTx = Sender<'static, CriticalSectionRawMutex, SamplerCmd, 8>;
type SamplerRx = Receiver<'static, CriticalSectionRawMutex, SamplerCmd, 8>;
type PublishTx = Sender<'static, CriticalSectionRawMutex, PublishCmd, 8>;
type PublishRx = Receiver<'static, CriticalSectionRawMutex, PublishCmd, 8>;
type LedTx = Sender<'static, CriticalSectionRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, CriticalSectionRawMutex, LedCmd, 8>;

// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, 16>> = StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static SAMPLER_CELL: StaticCell<Channel<CriticalSectionRawMutex, SamplerCmd, 8>> =
    StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static PUBLISH_CELL: StaticCell<Channel<CriticalSectionRawMutex, PublishCmd, 8>> =
    StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static LED_CELL: StaticCell<Channel<CriticalSectionRawMutex, LedCmd, 8>> = StaticCell::new();
static BATTERY_MV: AtomicU16 = AtomicU16::new(4200);

#[embassy_executor::task]
async fn battery_task(mut battery: bsp::BatteryAdc, events: EventTx) {
    let mut strikes: u8 = 0;

    loop {
        Timer::after(Duration::from_secs(5)).await;
        let mv = battery.read_mv();
        BATTERY_MV.store(mv, Ordering::Relaxed);

        if mv < EMPTY_MV {
            strikes = strikes.saturating_add(1);
            debug!("[battery] {} mV (strike {}/3)", mv, strikes);
            if strikes >= 3 {
                warn!(
                    "[battery] {} mV confirmed low (3 strikes) -> BatteryLow",
                    mv
                );
                let _ = events.try_send(AppEvent::Machine(HsmEvent::BatteryLow));
                strikes = 0;
                Timer::after(Duration::from_secs(30)).await;
            }
        } else {
            if strikes > 0 {
                debug!("[battery] {} mV recovered; clearing strikes", mv);
            }
            strikes = 0;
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
                warn!("[button] long hold -> BatteryLow");
                events.send(AppEvent::Machine(HsmEvent::BatteryLow)).await;
                button.wait_for_rising_edge().await;
            }
            Either::Second(_) => {
                events.send(AppEvent::ButtonShort).await;
            }
        }
    }
}

#[embassy_executor::task]
async fn sampler_task(cmds: SamplerRx, events: EventTx) {
    let mut powered = true;
    let mut cadence = CADENCE_ACTIVE;

    loop {
        if !powered {
            match cmds.receive().await {
                SamplerCmd::SetPower(on) => {
                    powered = on;
                    info!("[sampler] sensor rail power={}", on);
                }
                SamplerCmd::SetCadence(d) => cadence = d,
            }
            continue;
        }

        match select(Timer::after(cadence), cmds.receive()).await {
            Either::First(_) => {
                let mv = BATTERY_MV.load(Ordering::Relaxed);
                info!("[sampler] sample ready (battery={} mV)", mv);
                let _ = events.try_send(AppEvent::Machine(HsmEvent::SampleReady));
            }
            Either::Second(cmd) => match cmd {
                SamplerCmd::SetPower(on) => {
                    powered = on;
                    info!("[sampler] sensor rail power={}", on);
                }
                SamplerCmd::SetCadence(d) => {
                    cadence = d;
                    info!("[sampler] cadence set to {} s", d.as_secs());
                }
            },
        }
    }
}

#[embassy_executor::task]
async fn publisher_task(cmds: PublishRx, events: EventTx) {
    loop {
        match cmds.receive().await {
            PublishCmd::Publish => {
                let mv = BATTERY_MV.load(Ordering::Relaxed);
                info!(
                    "[radio] connecting and publishing telemetry (battery={} mV)",
                    mv
                );
                Timer::after(Duration::from_millis(250)).await;
                let _ = events.try_send(AppEvent::Machine(HsmEvent::Published));
            }
            PublishCmd::Shutdown => {
                info!("[radio] radio powered down");
            }
        }
    }
}

fn apply_action(action: &str, sampler: &SamplerTx, publisher: &PublishTx, led: &LedTx) {
    match action {
        "start_sampler" => {
            bsp::wake_from_sleep();
            let _ = sampler.try_send(SamplerCmd::SetPower(true));
            let _ = sampler.try_send(SamplerCmd::SetCadence(CADENCE_ACTIVE));
            let _ = led.try_send(LedCmd::SlowBeat);
        }
        "connect_network" => {
            let _ = led.try_send(LedCmd::BlinkFast);
            let _ = publisher.try_send(PublishCmd::Publish);
        }
        "shut_down_radios" => {
            let _ = publisher.try_send(PublishCmd::Shutdown);
            let _ = sampler.try_send(SamplerCmd::SetPower(false));
            let _ = sampler.try_send(SamplerCmd::SetCadence(CADENCE_LOW_POWER));
            let _ = led.try_send(LedCmd::Off);
            bsp::quiesce_for_sleep();
        }
        _ => {}
    }
}

#[embassy_executor::task]
async fn machine_task(events: EventRx, sampler: SamplerTx, publisher: PublishTx, led: LedTx) {
    let mut rt = HsmRuntime::new(0);
    let initial = rt.snapshot();
    let mut last_leaf = initial.leaf_state;
    let (init_acts, n) = rt.drain_actions();
    for &action in init_acts[..n].iter().flatten() {
        apply_action(action, &sampler, &publisher, &led);
    }

    loop {
        let hsm_ev = match events.receive().await {
            AppEvent::Machine(ev) => ev,
            // The producer reports the press; the chart gives it its meaning
            // in each state. The log line only shows the state.
            AppEvent::ButtonShort => {
                info!(
                    "[button] press in {} (battery={} mV; hold >=1.5s to test BatteryLow)",
                    last_leaf,
                    BATTERY_MV.load(Ordering::Relaxed)
                );
                HsmEvent::ButtonShort
            }
        };

        let (snap, acts, n, _, _) = rt.step_and_collect(hsm_ev);
        if snap.leaf_state != last_leaf {
            info!("[machine] {} -> {}", last_leaf, snap.leaf_state);
            last_leaf = snap.leaf_state;
        }
        for &action in acts[..n].iter().flatten() {
            apply_action(action, &sampler, &publisher, &led);
        }
    }
}

#[embassy_executor::task]
async fn led_worker(cmds: LedRx, mut led: bsp::LedOutput) {
    let mut mode = LedCmd::SlowBeat;
    let mut slow_ticker = Ticker::every(Duration::from_millis(1000));
    let mut fast_ticker = Ticker::every(Duration::from_millis(150));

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
    let io = bsp::init();
    info!("11-power esp32s3 ready");

    let events = EVENTS_CELL.init(Channel::new());
    let sampler = SAMPLER_CELL.init(Channel::new());
    let publisher = PUBLISH_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());

    spawner.spawn(battery_task(io.battery, events.sender()).expect("spawn battery_task"));
    spawner.spawn(button_task(io.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(sampler_task(sampler.receiver(), events.sender()).expect("spawn sampler_task"));
    spawner.spawn(
        publisher_task(publisher.receiver(), events.sender()).expect("spawn publisher_task"),
    );
    spawner.spawn(
        machine_task(
            events.receiver(),
            sampler.sender(),
            publisher.sender(),
            leds.sender(),
        )
        .expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), io.led).expect("spawn led_worker"));
}
