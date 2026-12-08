//! Chapter 19: Full Systems — The Architecture in Action — Pico 2 W.
//!
//! Integrates every chapter in one four-layer, dual-core system:
//! - Layer 4 Generated Supervisor HSM (`ch19_full_system_actors::machine::HsmRuntime`)
//! - Layer 4's sibling is the network machine of Chapter 12 (`ch12-network`,
//!   compiled in `ch19_full_system_actors::network`)
//! - Core 1 (`spawn_core1` + `SWI_IRQ_1 @ P1` `InterruptExecutor` + `core1_heartbeat`)
//!   feeding Core 0 over `Channel<CriticalSectionRawMutex, AppEvent, 32>` with hop-latency
//!   trace pins (`d3_fast` on Core 1, `d2_supervisor` on Core 0)
//! - CYW43439 WiFi + `embassy-net` DHCP + `rust-mqtt` v5 (`OfflineRing<12>`)
//! - Async `I2C` BME280, `ADC` battery monitor, native USB CDC-ACM CLI,
//!   hardware `Watchdog`, and `embassy-boot-rp` trial-boot commit (`mark_booted`) on `trial_ok`
//!
//! Hardware pins, clocks, IRQ bindings, CYW43439 WiFi, flash partitions, watchdog, and USB
//! CDC-ACM setup are isolated in `cookbook-boards` (`cookbook_boards::full`).

#![no_std]
#![no_main]

use ch19_full_system_actors::machine::{HsmEvent as SupEvent, HsmRuntime as SupRuntime};
use ch19_full_system_actors::network::{HsmEvent as NetEvent, HsmRuntime as NetRuntime};
use cookbook_boards::full as bsp;
use core::net::Ipv4Addr;
use core::num::NonZero;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, AtomicU8, Ordering};
use cyw43::{Control, JoinAuth, JoinOptions, NetDriver, PowerManagementMode, Runner as CywRunner};
use defmt::{debug, error, info, warn};
use defmt_rtt as _;
use embassy_executor::{Executor, InterruptExecutor, Spawner};
use embassy_futures::select::{select, select4, Either, Either4};
use embassy_net::dns::DnsQueryType;
use embassy_net::tcp::TcpSocket;
use embassy_net::{IpEndpoint, Runner as NetRunner, Stack};
use embassy_rp::interrupt::{self, InterruptExt};
use embassy_rp::multicore::{spawn_core1, Stack as Core1Stack};
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_sync::signal::Signal;
use embassy_time::{with_timeout, Duration, Instant, Ticker, Timer};
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx};
use embassy_usb::UsbDevice;
use panic_probe as _;
use rust_mqtt::buffer::BumpBuffer;
use rust_mqtt::client::event::Event as MqttEvent;
use rust_mqtt::client::options::{
    ConnectOptions, PublicationOptions, SubscriptionOptions, TopicReference,
};
use rust_mqtt::client::Client;
use rust_mqtt::config::KeepAlive;
use rust_mqtt::types::{MqttString, TopicFilter, TopicName};
use rust_mqtt::Bytes;
use static_cell::StaticCell;

const WIFI_SSID: &str = match option_env!("FLS_WIFI_SSID") {
    Some(v) => v,
    None => "fls-bench",
};
const WIFI_PASS: &str = match option_env!("FLS_WIFI_PASS") {
    Some(v) => v,
    None => "fls-bench-pass",
};
const BROKER_HOST: &str = match option_env!("FLS_BROKER_HOST") {
    Some(v) => v,
    None => "192.168.1.10",
};
const BROKER_PORT: u16 = 1883;
const CLIENT_ID: &str = "fls-pico2w-full";
const TELEMETRY_TOPIC: &str = "device/01/evt/telemetry";
const SETPOINT_TOPIC: &str = "device/01/cmd/setpoint";
const BME280_ADDR: u8 = 0x76;
const BME280_REG_ID: u8 = 0xD0;
const BME280_REG_TEMP_MSB: u8 = 0xFA;
const EMPTY_BATTERY_MV: u16 = 3400;
const TEMP_HOT_CENTI: i32 = 4000;

static CORE1_STACK: StaticCell<Core1Stack<4096>> = StaticCell::new();
static CORE1_EXECUTOR: StaticCell<Executor> = StaticCell::new();
static EXECUTOR_C1_HIGH: InterruptExecutor = InterruptExecutor::new();

#[embassy_rp::interrupt]
// SAFETY: Hardware interrupt vector for SWI_IRQ_1; exclusively dispatches EXECUTOR_C1_HIGH.
unsafe fn SWI_IRQ_1() {
    // SAFETY: SWI_IRQ_1 drives the static EXECUTOR_C1_HIGH interrupt executor started on Core 1.
    unsafe { EXECUTOR_C1_HIGH.on_interrupt() }
}

pub struct PinScope<'a>(&'a mut bsp::TracePin);

impl<'a> PinScope<'a> {
    #[inline(always)]
    pub fn new(pin: &'a mut bsp::TracePin) -> Self {
        pin.set_high();
        Self(pin)
    }
}

impl Drop for PinScope<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        self.0.set_low();
    }
}

#[derive(Clone, Copy)]
pub enum AppEvent {
    Core1FastTick(u32),
    SensorReady(i32),
    SensorFault,
    Sample(i32),
    NetworkStatus(bool),
    BatteryLow,
    ChargerAttached,
    ChargingChanged(bool),
    Machine(SupEvent),
    ButtonShort,
    Sabotage,
}

#[derive(Clone, Copy)]
enum SensorMode {
    SelfTest,
    Fast,
    Slow,
    Off,
}

#[derive(Clone, Copy)]
struct TelemetrySample {
    seq: u32,
    uptime_s: u32,
    temp_centi: i32,
    battery_mv: u16,
    setpoint_mc: i32,
}

struct OfflineRing<const N: usize> {
    buf: [Option<TelemetrySample>; N],
    head: usize,
    len: usize,
}

impl<const N: usize> OfflineRing<N> {
    const fn new() -> Self {
        Self {
            buf: [None; N],
            head: 0,
            len: 0,
        }
    }

    fn push(&mut self, sample: TelemetrySample) {
        if self.len == N {
            self.head = (self.head + 1) % N;
            self.len -= 1;
        }
        let tail = (self.head + self.len) % N;
        self.buf[tail] = Some(sample);
        self.len += 1;
    }

    fn peek(&self) -> Option<TelemetrySample> {
        if self.len == 0 {
            None
        } else {
            self.buf[self.head]
        }
    }

    fn pop(&mut self) -> Option<TelemetrySample> {
        if self.len == 0 {
            return None;
        }
        let out = self.buf[self.head].take();
        self.head = (self.head + 1) % N;
        self.len -= 1;
        out
    }
}

#[derive(defmt::Format, Clone, Copy, PartialEq, Eq)]
enum LedCmd {
    Off,
    Standby,
    SlowBeat,
    BlinkFast,
    Solid,
}

#[derive(Clone, Copy)]
pub struct TapEntry {
    pub event: &'static str,
    pub state: &'static str,
}

const QUEUE_CAP: usize = 32;
type EventTx = Sender<'static, CriticalSectionRawMutex, AppEvent, QUEUE_CAP>;
type EventRx = Receiver<'static, CriticalSectionRawMutex, AppEvent, QUEUE_CAP>;
type NetTx = Sender<'static, ThreadModeRawMutex, NetEvent, 16>;
type NetRx = Receiver<'static, ThreadModeRawMutex, NetEvent, 16>;
type LedTx = Sender<'static, ThreadModeRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, ThreadModeRawMutex, LedCmd, 8>;
type TapTx = Sender<'static, ThreadModeRawMutex, TapEntry, 8>;
type TapRx = Receiver<'static, ThreadModeRawMutex, TapEntry, 8>;

// Rule M4/M5: CriticalSectionRawMutex — crossed by core1_fast_sampler on Core 1 SWI_IRQ_1 @ P1 -> Core 0.
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, QUEUE_CAP>> =
    StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — all network producers and network_machine_task share Core 0 thread-mode.
static NET_EV_CELL: StaticCell<Channel<ThreadModeRawMutex, NetEvent, 16>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — supervisor_task and led_worker share Core 0 thread-mode executor.
static LED_CELL: StaticCell<Channel<ThreadModeRawMutex, LedCmd, 8>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — supervisor_task and console_task share Core 0 thread-mode executor.
static TAP_CELL: StaticCell<Channel<ThreadModeRawMutex, TapEntry, 8>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — supervisor_task and mqtt_task share Core 0 thread-mode executor.
static TELEM_CH: Channel<ThreadModeRawMutex, TelemetrySample, 12> = Channel::new();

// Rule M2/M5: ThreadModeRawMutex — supervisor_task/network_machine_task and wifi_task share Core 0 thread-mode.
static WIFI_CMD: Channel<ThreadModeRawMutex, bool, 4> = Channel::new();
// Rule M2/M5: ThreadModeRawMutex — supervisor_task/network_machine_task and mqtt_task share Core 0 thread-mode.
static MQTT_GO: Signal<ThreadModeRawMutex, bool> = Signal::new();
// Rule M2/M5: ThreadModeRawMutex — network_machine_task and backoff_task share Core 0 thread-mode.
static BACKOFF_ARM: Signal<ThreadModeRawMutex, u32> = Signal::new();
// Rule M2/M5: ThreadModeRawMutex — supervisor_task and sensor_task share Core 0 thread-mode.
static SENSOR_MODE: Signal<ThreadModeRawMutex, SensorMode> = Signal::new();

static NETWORK_READY: AtomicBool = AtomicBool::new(false);
static RADIO_ALLOWED: AtomicBool = AtomicBool::new(true);
static CHARGING: AtomicBool = AtomicBool::new(true);
static CORE1_PAUSED: AtomicBool = AtomicBool::new(true);
static WDT_REFUSE: AtomicBool = AtomicBool::new(false);
static TRIAL_COMMITTED: AtomicBool = AtomicBool::new(false);

static BATTERY_MV: AtomicU16 = AtomicU16::new(4150);
static LAST_TEMP_CENTI: AtomicI32 = AtomicI32::new(2240);
static SETPOINT_MC: AtomicI32 = AtomicI32::new(22_000);
static SAMPLE_SEQ: AtomicU32 = AtomicU32::new(1);
static DROPPED_EVENTS: AtomicU32 = AtomicU32::new(0);
static QUEUE_HIGH_WATER: AtomicU32 = AtomicU32::new(0);
static WCET_US: AtomicU32 = AtomicU32::new(0);
static SUP_STATE_CODE: AtomicU8 = AtomicU8::new(0);

fn post_event(events: &EventTx, ev: AppEvent) {
    if events.try_send(ev).is_err() {
        DROPPED_EVENTS.fetch_add(1, Ordering::Relaxed);
    }
}

fn send_wifi_cmd(on: bool) {
    while WIFI_CMD.try_send(on).is_err() {
        let _ = WIFI_CMD.try_receive();
    }
}

fn encode_sup_leaf(leaf: &str) -> u8 {
    match leaf {
        "bring_up" => 0,
        "failed" => 1,
        "sensing" => 2,
        "standby" => 3,
        "updating" => 4,
        "low_power" => 5,
        _ => 6,
    }
}

fn sup_leaf_name(code: u8) -> &'static [u8] {
    match code {
        0 => b"trial_boot.bring_up",
        1 => b"failed",
        2 => b"operational_mode.sensing",
        3 => b"operational_mode.standby",
        4 => b"operational_mode.updating",
        5 => b"low_power",
        _ => b"unknown",
    }
}

fn push_bytes(out: &mut [u8], pos: &mut usize, s: &[u8]) {
    let n = s.len().min(out.len().saturating_sub(*pos));
    out[*pos..*pos + n].copy_from_slice(&s[..n]);
    *pos += n;
}

fn push_u32(out: &mut [u8], pos: &mut usize, mut v: u32) {
    let mut digits = [0u8; 10];
    let mut d = 0usize;
    if v == 0 {
        digits[0] = b'0';
        d = 1;
    } else {
        while v > 0 {
            digits[d] = b'0' + (v % 10) as u8;
            v /= 10;
            d += 1;
        }
    }
    while d > 0 {
        d -= 1;
        push_bytes(out, pos, &[digits[d]]);
    }
}

fn format_telemetry(s: &TelemetrySample, out: &mut [u8; 128]) -> usize {
    let mut pos = 0usize;
    let tc = s.temp_centi.max(0) as u32;
    let sp = s.setpoint_mc.max(0) as u32;
    push_bytes(out, &mut pos, b"{\"seq\":");
    push_u32(out, &mut pos, s.seq);
    push_bytes(out, &mut pos, b",\"uptime_s\":");
    push_u32(out, &mut pos, s.uptime_s);
    push_bytes(out, &mut pos, b",\"temp_c\":");
    push_u32(out, &mut pos, tc / 100);
    push_bytes(out, &mut pos, b".");
    push_u32(out, &mut pos, (tc % 100) / 10);
    push_bytes(out, &mut pos, b",\"batt_mv\":");
    push_u32(out, &mut pos, s.battery_mv as u32);
    push_bytes(out, &mut pos, b",\"setpoint_c\":");
    push_u32(out, &mut pos, sp / 1000);
    push_bytes(out, &mut pos, b".");
    push_u32(out, &mut pos, (sp % 1000) / 100);
    push_bytes(out, &mut pos, b"}");
    pos
}

fn parse_setpoint_mc(raw: &[u8]) -> Option<i32> {
    let s = core::str::from_utf8(raw).ok()?.trim();
    if let Some((whole, frac)) = s.split_once('.') {
        let w: i32 = whole.parse().ok()?;
        let frac_digit: i32 = frac
            .as_bytes()
            .first()
            .copied()
            .unwrap_or(b'0')
            .checked_sub(b'0')? as i32;
        if !(0..=9).contains(&frac_digit) {
            return None;
        }
        let mc = w.checked_mul(1000)?.checked_add(frac_digit * 100)?;
        (5_000..=80_000).contains(&mc).then_some(mc)
    } else {
        let val: i32 = s.parse().ok()?;
        let mc = if val >= 1000 {
            val
        } else {
            val.checked_mul(1000)?
        };
        (5_000..=80_000).contains(&mc).then_some(mc)
    }
}

#[embassy_executor::task]
async fn cyw43_task(runner: CywRunner<'static, cyw43::SpiBus<bsp::LedOutput, bsp::CywSpi>>) -> ! {
    runner.run().await
}

#[embassy_executor::task]
async fn net_task(mut runner: NetRunner<'static, NetDriver<'static>>) -> ! {
    runner.run().await
}

/// Core 1 InterruptExecutor (`SWI_IRQ_1 @ P1`) 10 ms fast sampler.
#[embassy_executor::task]
async fn core1_fast_sampler(mut d3: bsp::TracePin, events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_millis(10));
    let mut seq: u32 = 0;

    loop {
        ticker.next().await;
        if CORE1_PAUSED.load(Ordering::Acquire) {
            continue;
        }
        let _d3 = PinScope::new(&mut d3);
        seq = seq.wrapping_add(1);
        post_event(&events, AppEvent::Core1FastTick(seq));
    }
}

/// Core 1 thread-mode heartbeat.
#[embassy_executor::task]
async fn core1_heartbeat() {
    let mut ticker = Ticker::every(Duration::from_millis(700));
    let mut beat: u32 = 0;
    loop {
        ticker.next().await;
        beat = beat.wrapping_add(1);
        if !CORE1_PAUSED.load(Ordering::Acquire) {
            debug!("[core1] beat={}", beat);
        }
    }
}

#[embassy_executor::task]
async fn sensor_task(mut i2c: bsp::SensorI2c, events: EventTx) {
    let mut hw_present = false;
    let mut mode = SensorMode::Off;
    let mut fast_ticker = Ticker::every(Duration::from_secs(2));
    let mut slow_ticker = Ticker::every(Duration::from_secs(10));

    loop {
        match mode {
            SensorMode::SelfTest => {
                Timer::after_millis(300).await;
                let mut id = [0u8; 1];
                hw_present = matches!(
                    with_timeout(
                        Duration::from_millis(300),
                        i2c.write_read_async(BME280_ADDR, [BME280_REG_ID], &mut id),
                    )
                    .await,
                    Ok(Ok(())) if id[0] == 0x60
                );
                info!("[sensor] BME280 self-test hw_present={}", hw_present);
                post_event(&events, AppEvent::SensorReady(2240));
                mode = SENSOR_MODE.wait().await;
            }
            SensorMode::Off => {
                mode = SENSOR_MODE.wait().await;
            }
            SensorMode::Fast | SensorMode::Slow => {
                let tick = async {
                    if matches!(mode, SensorMode::Fast) {
                        fast_ticker.next().await
                    } else {
                        slow_ticker.next().await
                    }
                };
                match select(SENSOR_MODE.wait(), tick).await {
                    Either::First(next) => mode = next,
                    Either::Second(()) => {
                        let mut raw = [0u8; 3];
                        let temp_centi = if hw_present {
                            match with_timeout(
                                Duration::from_millis(250),
                                i2c.write_read_async(BME280_ADDR, [BME280_REG_TEMP_MSB], &mut raw),
                            )
                            .await
                            {
                                Ok(Ok(())) => {
                                    let adc = ((raw[0] as i32) << 12)
                                        | ((raw[1] as i32) << 4)
                                        | ((raw[2] as i32) >> 4);
                                    2000 + (adc & 0x1FF)
                                }
                                _ => {
                                    post_event(&events, AppEvent::SensorFault);
                                    continue;
                                }
                            }
                        } else {
                            2240
                        };
                        LAST_TEMP_CENTI.store(temp_centi, Ordering::Relaxed);
                        post_event(&events, AppEvent::Sample(temp_centi));
                    }
                }
            }
        }
    }
}

#[embassy_executor::task]
async fn battery_task(mut battery: bsp::BatteryAdc, events: EventTx) {
    let mut strikes: u8 = 0;
    loop {
        Timer::after(Duration::from_secs(5)).await;
        let mv = battery.read_mv().await;
        BATTERY_MV.store(mv, Ordering::Relaxed);
        if (500..EMPTY_BATTERY_MV).contains(&mv) {
            strikes = strikes.saturating_add(1);
            if strikes >= 3 {
                strikes = 0;
                post_event(&events, AppEvent::BatteryLow);
            }
        } else {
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
                post_event(&events, AppEvent::Sabotage);
                button.wait_for_rising_edge().await;
            }
            Either::Second(_) => {
                post_event(&events, AppEvent::ButtonShort);
            }
        }
    }
}

/// Layers 3 and 4 of the network machine: the compiled `ch12-network` chart
/// Chapter 12 runs, stepped once per event. Its actions drive the radio, the
/// broker session and the backoff, and they alone change the retry budget.
#[embassy_executor::task]
async fn network_machine_task(net_rx: NetRx, sup_events: EventTx) {
    let mut rt = NetRuntime::new(0);
    let mut attempts: u32 = 0;
    let (init_acts, n) = rt.drain_actions();
    dispatch_network_action(&init_acts[..n], &mut attempts, &mut rt, &sup_events);

    loop {
        let ev = net_rx.receive().await;
        let (snap, acts, n, _, _) = rt.step_and_collect(ev);
        dispatch_network_action(&acts[..n], &mut attempts, &mut rt, &sup_events);
        info!("[net-hsm] {} -> {}", ev.as_str(), snap.leaf_state);
    }
}

/// The seam of the network machine: each action becomes a command to a worker
/// and a status for the supervisor. The backoff waits as in Chapter 12, and
/// the chart's actions say when the budget starts over.
fn dispatch_network_action(
    acts: &[Option<&'static str>],
    attempts: &mut u32,
    rt: &mut NetRuntime,
    sup_events: &EventTx,
) {
    for &action in acts.iter().flatten() {
        match action {
            "wifi_reconnect" => {
                *attempts = 0;
                NETWORK_READY.store(false, Ordering::Release);
                MQTT_GO.signal(false);
                if RADIO_ALLOWED.load(Ordering::Acquire) {
                    send_wifi_cmd(true);
                }
                post_event(sup_events, AppEvent::NetworkStatus(false));
            }
            "connect_mqtt" => {
                NETWORK_READY.store(false, Ordering::Release);
                MQTT_GO.signal(true);
                post_event(sup_events, AppEvent::NetworkStatus(false));
            }
            "mqtt_online" => {
                *attempts = 0;
                NETWORK_READY.store(true, Ordering::Release);
                post_event(sup_events, AppEvent::NetworkStatus(true));
            }
            "arm_backoff" => {
                BACKOFF_ARM.signal(2_000u32 << (*attempts).min(4));
                *attempts = attempts.saturating_add(1);
                NETWORK_READY.store(false, Ordering::Release);
                MQTT_GO.signal(false);
                post_event(sup_events, AppEvent::NetworkStatus(false));
            }
            _ => {}
        }
    }
    rt.set_slot("attempts", *attempts as i32)
        .expect("attempts slot");
}

#[embassy_executor::task]
async fn backoff_task(net_tx: NetTx) {
    loop {
        let ms = BACKOFF_ARM.wait().await;
        Timer::after_millis(ms as u64).await;
        let _ = net_tx.try_send(NetEvent::TimerElapsed);
    }
}

#[embassy_executor::task]
async fn wifi_task(mut control: Control<'static>, stack: Stack<'static>, net_tx: NetTx) {
    control.init(cyw43_setup::CLM).await;
    control
        .set_power_management(PowerManagementMode::PowerSave)
        .await;

    loop {
        while !WIFI_CMD.receive().await {}
        let mut opts = JoinOptions::new(WIFI_PASS.as_bytes());
        opts.auth = JoinAuth::Wpa2;
        info!("[wifi] joining ssid={}", WIFI_SSID);

        let mut aborted = false;
        loop {
            match select(control.join(WIFI_SSID, opts.clone()), WIFI_CMD.receive()).await {
                Either::First(Ok(())) => break,
                Either::First(Err(_)) => {
                    match select(Timer::after_secs(3), WIFI_CMD.receive()).await {
                        Either::First(()) => {}
                        Either::Second(false) => {
                            aborted = true;
                            break;
                        }
                        Either::Second(true) => {}
                    }
                }
                Either::Second(false) => {
                    aborted = true;
                    break;
                }
                Either::Second(true) => {}
            }
        }
        if aborted {
            control.leave().await;
            let _ = net_tx.try_send(NetEvent::WifiDown);
            continue;
        }

        let mut config_aborted = false;
        loop {
            match select(stack.wait_config_up(), WIFI_CMD.receive()).await {
                Either::First(()) => break,
                Either::Second(false) => {
                    config_aborted = true;
                    break;
                }
                Either::Second(true) => {}
            }
        }
        if config_aborted {
            control.leave().await;
            let _ = net_tx.try_send(NetEvent::WifiDown);
            continue;
        }
        let _ = net_tx.try_send(NetEvent::WifiUp);

        loop {
            match select(Timer::after_secs(2), WIFI_CMD.receive()).await {
                Either::First(()) => {
                    if !stack.is_link_up() {
                        let _ = net_tx.try_send(NetEvent::WifiDown);
                        break;
                    }
                }
                Either::Second(false) => {
                    info!("[wifi] leaving AP for low_power/teardown");
                    control.leave().await;
                    let _ = net_tx.try_send(NetEvent::WifiDown);
                    break;
                }
                Either::Second(true) => {}
            }
        }
    }
}

async fn publish_sample<'c, 'b, T>(
    client: &mut Client<'c, 'b, T, BumpBuffer<'b>, 1, 1, 1, 0, 1, 0, 0>,
    sample: &TelemetrySample,
) -> Result<(), ()>
where
    T: embedded_io_async::Read + embedded_io_async::Write,
{
    let mut payload = [0u8; 128];
    let n = format_telemetry(sample, &mut payload);
    let tn = TopicName::new_unchecked(MqttString::try_from(TELEMETRY_TOPIC).map_err(|_| ())?);
    let opts = PublicationOptions::new(TopicReference::Name(tn));
    client
        .publish(&opts, Bytes::from(&payload[..n]))
        .await
        .map(|_| ())
        .map_err(|_| ())
}

async fn resolve_broker(stack: Stack<'static>) -> Option<IpEndpoint> {
    if let Ok(ip) = BROKER_HOST.parse::<Ipv4Addr>() {
        return Some(IpEndpoint::new(ip.into(), BROKER_PORT));
    }
    stack
        .dns_query(BROKER_HOST, DnsQueryType::A)
        .await
        .ok()
        .and_then(|addrs| addrs.first().map(|ip| IpEndpoint::new(*ip, BROKER_PORT)))
}

async fn run_mqtt_session(
    stack: Stack<'static>,
    ring: &mut OfflineRing<12>,
    net_tx: &NetTx,
) -> bool {
    let Some(endpoint) = resolve_broker(stack).await else {
        return false;
    };
    let mut rx_buf = [0u8; 1024];
    let mut tx_buf = [0u8; 1024];
    let mut sock = TcpSocket::new(stack, &mut rx_buf, &mut tx_buf);
    sock.set_timeout(Some(Duration::from_secs(15)));
    if sock.connect(endpoint).await.is_err() {
        return false;
    }

    let mut bump_storage = [0u8; 1024];
    let mut bump = BumpBuffer::new(&mut bump_storage);
    let mut client = Client::<'_, '_, _, _, 1, 1, 1, 0, 1, 0, 0>::new(&mut bump);

    let keep_alive = KeepAlive::Seconds(NonZero::new(30).expect("non-zero keepalive"));
    let conn_opts = ConnectOptions::new().clean_start().keep_alive(keep_alive);
    let cid = MqttString::try_from(CLIENT_ID).ok();
    if client.connect(sock, &conn_opts, cid).await.is_err() {
        return false;
    }

    let tf = TopicFilter::new_unchecked(
        MqttString::try_from(SETPOINT_TOPIC).expect("valid setpoint topic"),
    );
    if client
        .subscribe(tf, &SubscriptionOptions::new())
        .await
        .is_err()
    {
        return false;
    }
    if !matches!(client.poll().await, Ok(MqttEvent::Suback(_))) {
        return false;
    }

    let _ = net_tx.try_send(NetEvent::MqttUp);
    while let Some(buffered) = ring.pop() {
        if publish_sample(&mut client, &buffered).await.is_err() {
            ring.push(buffered);
            let _ = net_tx.try_send(NetEvent::PublishTimeout);
            return true;
        }
    }

    let mut keepalive = Ticker::every(Duration::from_secs(20));
    loop {
        match select4(
            client.poll_header(),
            TELEM_CH.receive(),
            keepalive.next(),
            MQTT_GO.wait(),
        )
        .await
        {
            Either4::First(Ok(hdr)) => match client.poll_body(hdr).await {
                Ok(MqttEvent::Publish(p)) => {
                    if p.topic.name().map(|t| t.as_ref().as_ref()) == Some(SETPOINT_TOPIC) {
                        if let Some(mc) = parse_setpoint_mc(p.message.as_bytes()) {
                            SETPOINT_MC.store(mc, Ordering::Relaxed);
                            info!("[mqtt] setpoint updated: {} mC", mc);
                        }
                    }
                }
                Ok(_) => {}
                Err(_) => {
                    let _ = net_tx.try_send(NetEvent::MqttDown);
                    return true;
                }
            },
            Either4::First(Err(_)) => {
                let _ = net_tx.try_send(NetEvent::MqttDown);
                return true;
            }
            Either4::Second(sample) => {
                if publish_sample(&mut client, &sample).await.is_err() {
                    ring.push(sample);
                    let _ = net_tx.try_send(NetEvent::PublishTimeout);
                    return true;
                }
            }
            Either4::Third(()) => {
                if client.ping().await.is_err() {
                    let _ = net_tx.try_send(NetEvent::PublishTimeout);
                    return true;
                }
            }
            Either4::Fourth(false) => {
                let _ = client.disconnect(&Default::default()).await;
                return true;
            }
            Either4::Fourth(true) => {}
        }
    }
}

#[embassy_executor::task]
async fn mqtt_task(stack: Stack<'static>, net_tx: NetTx) {
    let mut ring = OfflineRing::<12>::new();
    let mut active = false;

    loop {
        if !active {
            match select(MQTT_GO.wait(), TELEM_CH.receive()).await {
                Either::First(go) => active = go,
                Either::Second(sample) => ring.push(sample),
            }
            continue;
        }
        if !stack.is_link_up() || stack.config_v4().is_none() {
            active = false;
            Timer::after_millis(200).await;
            continue;
        }
        let established = run_mqtt_session(stack, &mut ring, &net_tx).await;
        if !established {
            let _ = net_tx.try_send(NetEvent::MqttDown);
            active = false;
            Timer::after_secs(2).await;
        } else {
            active = false;
        }
    }
}

fn current_sample() -> TelemetrySample {
    TelemetrySample {
        seq: SAMPLE_SEQ.fetch_add(1, Ordering::Relaxed),
        uptime_s: Instant::now().as_secs() as u32,
        temp_centi: LAST_TEMP_CENTI.load(Ordering::Relaxed),
        battery_mv: BATTERY_MV.load(Ordering::Relaxed),
        setpoint_mc: SETPOINT_MC.load(Ordering::Relaxed),
    }
}

fn dispatch_action(
    action: &str,
    led: &LedTx,
    net_tx: &NetTx,
    updater: &mut bsp::OtaUpdater,
    offline_ring: &mut OfflineRing<12>,
) {
    match action {
        "run_self_test" => {
            CORE1_PAUSED.store(true, Ordering::Release);
            SENSOR_MODE.signal(SensorMode::SelfTest);
            RADIO_ALLOWED.store(true, Ordering::Release);
            send_wifi_cmd(true);
            let _ = led.try_send(LedCmd::BlinkFast);
        }
        "mark_booted" => {
            if !TRIAL_COMMITTED.swap(true, Ordering::AcqRel) {
                if matches!(updater.get_state(), Ok(bsp::BootState::Swap)) {
                    CORE1_PAUSED.store(true, Ordering::Release);
                    let res = updater.mark_booted();
                    match res {
                        Ok(()) => info!("[ota] mark_booted committed swap -> Boot"),
                        Err(e) => error!("[ota] mark_booted failed: {:?}", e),
                    }
                } else {
                    info!("[ota] mark_booted: trial_ok (no pending swap)");
                }
            }
        }
        "refuse_wdt" => {
            WDT_REFUSE.store(true, Ordering::Release);
            CORE1_PAUSED.store(true, Ordering::Release);
            SENSOR_MODE.signal(SensorMode::Off);
            RADIO_ALLOWED.store(false, Ordering::Release);
            NETWORK_READY.store(false, Ordering::Release);
            send_wifi_cmd(false);
            MQTT_GO.signal(false);
            let _ = net_tx.try_send(NetEvent::WifiDown);
            let _ = led.try_send(LedCmd::Solid);
            error!("[sup] refuse_wdt -> withholding mark_booted and WDT feed; rollback on reset");
        }
        "alert_overtemp" => {
            warn!(
                "[sup] alert_overtemp: temp={} centi-C",
                LAST_TEMP_CENTI.load(Ordering::Relaxed)
            );
            let _ = led.try_send(LedCmd::BlinkFast);
            let sample = current_sample();
            if NETWORK_READY.load(Ordering::Acquire) {
                if TELEM_CH.try_send(sample).is_err() {
                    offline_ring.push(sample);
                }
            } else {
                offline_ring.push(sample);
            }
        }
        "publish" => {
            let _ = led.try_send(LedCmd::SlowBeat);
            while let Some(buffered) = offline_ring.peek() {
                if TELEM_CH.try_send(buffered).is_err() {
                    break;
                }
                let _ = offline_ring.pop();
            }
            let sample = current_sample();
            if TELEM_CH.try_send(sample).is_err() {
                offline_ring.push(sample);
            }
        }
        "ring_push" => {
            let _ = led.try_send(LedCmd::SlowBeat);
            offline_ring.push(current_sample());
            debug!("[sup] ring_push (buffered={})", offline_ring.len);
        }
        "cadence_slow" => {
            CORE1_PAUSED.store(true, Ordering::Release);
            SENSOR_MODE.signal(SensorMode::Slow);
            let _ = led.try_send(LedCmd::Standby);
        }
        "cadence_fast" => {
            CORE1_PAUSED.store(false, Ordering::Release);
            SENSOR_MODE.signal(SensorMode::Fast);
            if !RADIO_ALLOWED.swap(true, Ordering::AcqRel) {
                send_wifi_cmd(true);
            }
            let _ = led.try_send(LedCmd::SlowBeat);
        }
        "begin_staging" => {
            TRIAL_COMMITTED.store(false, Ordering::Release);
            CORE1_PAUSED.store(true, Ordering::Release);
            SENSOR_MODE.signal(SensorMode::Off);
            if !RADIO_ALLOWED.swap(true, Ordering::AcqRel) {
                send_wifi_cmd(true);
            }
            let _ = led.try_send(LedCmd::BlinkFast);
            info!("[ota] begin_staging: DFU staging active (awaiting ota_done)");
        }
        "ordered_teardown" => {
            CORE1_PAUSED.store(true, Ordering::Release);
            SENSOR_MODE.signal(SensorMode::Off);
            RADIO_ALLOWED.store(false, Ordering::Release);
            NETWORK_READY.store(false, Ordering::Release);
            send_wifi_cmd(false);
            MQTT_GO.signal(false);
            let _ = net_tx.try_send(NetEvent::WifiDown);
            let _ = led.try_send(LedCmd::Off);
        }
        _ => {}
    }
}

#[embassy_executor::task]
async fn supervisor_task(
    events: EventRx,
    led: LedTx,
    tap: TapTx,
    net_tx: NetTx,
    mut d2: bsp::TracePin,
    mut updater: bsp::OtaUpdater,
    mut wdt: bsp::WatchdogHandle,
) {
    let mut rt = SupRuntime::new(0);
    // HsmContext::new initializes guards to [true, true, false] for
    // ["charging", "temp_hot", "network_ready"]; explicitly baseline them.
    let _ = rt.set_guard("temp_hot", false);
    let _ = rt.set_guard("network_ready", NETWORK_READY.load(Ordering::Acquire));
    let _ = rt.set_guard("charging", CHARGING.load(Ordering::Acquire));

    let mut offline_ring = OfflineRing::<12>::new();
    let mut last_leaf = rt.snapshot().leaf_state;
    let init_code = encode_sup_leaf(last_leaf);
    SUP_STATE_CODE.store(init_code, Ordering::Relaxed);
    wdt.set_scratch(0, init_code as u32);
    let (init_acts, init_n) = rt.drain_actions();
    for &action in init_acts[..init_n].iter().flatten() {
        dispatch_action(action, &led, &net_tx, &mut updater, &mut offline_ring);
    }
    let mut fast_ticks: u32 = 0;
    let mut idle_deadline = Instant::now() + Duration::from_secs(2);

    loop {
        let ev = if matches!(last_leaf, "standby" | "low_power" | "updating") {
            match select(events.receive(), Timer::at(idle_deadline)).await {
                Either::First(ev) => ev,
                Either::Second(()) => {
                    // Rule W1: standby (cadence_slow), low_power (ordered_teardown), and
                    // updating (begin_staging awaiting ota_done) intentionally pause sensors and
                    // fast sampling, producing no transitions within the 8 s WDT window; this
                    // explicit keepalive feeds WDT unless WDT_REFUSE is set on sabotage.
                    if !WDT_REFUSE.load(Ordering::Acquire) {
                        wdt.feed(bsp::WDT_WINDOW);
                    }
                    idle_deadline = Instant::now() + Duration::from_secs(2);
                    continue;
                }
            }
        } else {
            events.receive().await
        };
        let depth = events.len() as u32 + 1;
        QUEUE_HIGH_WATER.fetch_max(depth, Ordering::Relaxed);

        let _d2 = PinScope::new(&mut d2);
        let t0 = Instant::now();

        let sup_ev = match ev {
            AppEvent::Core1FastTick(_) => {
                fast_ticks = fast_ticks.wrapping_add(1);
                if fast_ticks.is_multiple_of(200) && last_leaf == "sensing" {
                    let tc = LAST_TEMP_CENTI.load(Ordering::Relaxed);
                    let _ = rt.set_guard("temp_hot", tc > TEMP_HOT_CENTI);
                    let _ = rt.set_guard("network_ready", NETWORK_READY.load(Ordering::Acquire));
                    Some(SupEvent::SampleReady)
                } else {
                    None
                }
            }
            AppEvent::SensorReady(tc) => {
                LAST_TEMP_CENTI.store(tc, Ordering::Relaxed);
                let _ = rt.set_guard("temp_hot", tc > TEMP_HOT_CENTI);
                if last_leaf == "bring_up" {
                    Some(SupEvent::TrialOk)
                } else {
                    None
                }
            }
            AppEvent::SensorFault => {
                if last_leaf == "bring_up" {
                    Some(SupEvent::BootFail)
                } else {
                    None
                }
            }
            AppEvent::Sample(tc) => {
                LAST_TEMP_CENTI.store(tc, Ordering::Relaxed);
                let _ = rt.set_guard("temp_hot", tc > TEMP_HOT_CENTI);
                let _ = rt.set_guard("network_ready", NETWORK_READY.load(Ordering::Acquire));
                if last_leaf == "sensing" {
                    Some(SupEvent::SampleReady)
                } else {
                    None
                }
            }
            AppEvent::NetworkStatus(up) => {
                NETWORK_READY.store(up, Ordering::Release);
                let _ = rt.set_guard("network_ready", up);
                None
            }
            AppEvent::BatteryLow => Some(SupEvent::BatteryLow),
            AppEvent::ChargerAttached => {
                CHARGING.store(true, Ordering::Release);
                let _ = rt.set_guard("charging", true);
                Some(SupEvent::ChargerAttached)
            }
            AppEvent::ChargingChanged(on) => {
                CHARGING.store(on, Ordering::Release);
                let _ = rt.set_guard("charging", on);
                info!("[sup] charging={}", on);
                None
            }
            AppEvent::Machine(m_ev) => Some(m_ev),
            AppEvent::ButtonShort => Some(SupEvent::ButtonShort),
            AppEvent::Sabotage => {
                if last_leaf == "bring_up" {
                    Some(SupEvent::BootFail)
                } else {
                    WDT_REFUSE.store(true, Ordering::Release);
                    let _ = led.try_send(LedCmd::Solid);
                    error!("[sup] SABOTAGE latched -> WATCHDOG reset in <= 8s");
                    None
                }
            }
        };

        if let Some(m_ev) = sup_ev {
            let (snap, acts, n, _, _) = rt.step_and_collect(m_ev);
            let _ = tap.try_send(TapEntry {
                event: m_ev.as_str(),
                state: snap.state_path,
            });

            let progressed = snap.leaf_state != last_leaf || n > 0;
            if snap.leaf_state != last_leaf {
                info!(
                    "[sup] {} -> {} (path={})",
                    last_leaf, snap.leaf_state, snap.state_path
                );
                last_leaf = snap.leaf_state;
                let code = encode_sup_leaf(last_leaf);
                SUP_STATE_CODE.store(code, Ordering::Relaxed);
                wdt.set_scratch(0, code as u32);
            }

            for &action in acts[..n].iter().flatten() {
                dispatch_action(action, &led, &net_tx, &mut updater, &mut offline_ring);
                if matches!(action, "ordered_teardown" | "refuse_wdt") {
                    let _ = rt.set_guard("network_ready", false);
                }
            }

            // Rule W1: Feed WDT only on forward progress (state change or emitted action)
            // outside trial_boot/failed, and never after refuse_wdt or Sabotage.
            if progressed
                && !matches!(last_leaf, "bring_up" | "failed")
                && !WDT_REFUSE.load(Ordering::Acquire)
            {
                wdt.feed(bsp::WDT_WINDOW);
                idle_deadline = Instant::now() + Duration::from_secs(2);
            }
        }

        let us = t0.elapsed().as_micros() as u32;
        WCET_US.fetch_max(us, Ordering::Relaxed);
    }
}

#[embassy_executor::task]
async fn led_worker(cmds: LedRx, mut led: bsp::LedOutput) {
    let mut mode = LedCmd::BlinkFast;
    let mut standby_ticker = Ticker::every(Duration::from_millis(2500));
    let mut slow_ticker = Ticker::every(Duration::from_millis(1000));
    let mut fast_ticker = Ticker::every(Duration::from_millis(150));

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
            LedCmd::Standby => match select(standby_ticker.next(), cmds.receive()).await {
                Either::First(_) => led.toggle(),
                Either::Second(next) if next != mode => mode = next,
                Either::Second(_) => {}
            },
            LedCmd::SlowBeat => match select(slow_ticker.next(), cmds.receive()).await {
                Either::First(_) => led.toggle(),
                Either::Second(next) if next != mode => mode = next,
                Either::Second(_) => {}
            },
            LedCmd::BlinkFast => match select(fast_ticker.next(), cmds.receive()).await {
                Either::First(_) => led.toggle(),
                Either::Second(next) if next != mode => mode = next,
                Either::Second(_) => {}
            },
        }
    }
}

#[embassy_executor::task]
async fn usb_task(mut dev: UsbDevice<'static, bsp::UsbDrv>) -> ! {
    dev.run().await
}

async fn write_cli(tx: &mut CdcTx<'static, bsp::UsbDrv>, msg: &[u8]) {
    for chunk in msg.chunks(64) {
        if tx.write_packet(chunk).await.is_err() {
            return;
        }
    }
}

#[embassy_executor::task]
async fn console_task(
    mut tx: CdcTx<'static, bsp::UsbDrv>,
    mut rx: CdcRx<'static, bsp::UsbDrv>,
    events: EventTx,
    tap: TapRx,
) {
    let mut pkt = [0u8; 64];
    loop {
        tx.wait_connection().await;
        write_cli(
            &mut tx,
            b"\r\nCh19 Full System CLI (help | status | stats | button | low_power | charger | uncharge | ota_begin | ota_done | boot_fail | hot | cool | sabotage | reboot)\r\nsys> ",
        )
        .await;
        let mut line = [0u8; 64];
        let mut len = 0usize;

        'session: loop {
            match select(rx.read_packet(&mut pkt), tap.receive()).await {
                Either::First(Ok(n)) => {
                    for &b in &pkt[..n] {
                        match b {
                            b'\r' | b'\n' => {
                                write_cli(&mut tx, b"\r\n").await;
                                let cmd = core::str::from_utf8(&line[..len]).unwrap_or("").trim();
                                match cmd {
                                    "help" => {
                                        write_cli(&mut tx, b"cmds: status | stats | button | low_power | charger | uncharge | ota_begin | ota_done | boot_fail | hot | cool | sabotage | reboot\r\n").await;
                                    }
                                    "status" => {
                                        let st =
                                            sup_leaf_name(SUP_STATE_CODE.load(Ordering::Relaxed));
                                        write_cli(&mut tx, b"state=").await;
                                        write_cli(&mut tx, st).await;
                                        write_cli(
                                            &mut tx,
                                            if NETWORK_READY.load(Ordering::Relaxed) {
                                                b" net=up"
                                            } else {
                                                b" net=down"
                                            },
                                        )
                                        .await;
                                        write_cli(
                                            &mut tx,
                                            if CHARGING.load(Ordering::Relaxed) {
                                                b" charging=1\r\n"
                                            } else {
                                                b" charging=0\r\n"
                                            },
                                        )
                                        .await;
                                    }
                                    "stats" => {
                                        let mut msg = [0u8; 96];
                                        let mut pos = 0usize;
                                        push_bytes(&mut msg, &mut pos, b"wcet_us=");
                                        push_u32(
                                            &mut msg,
                                            &mut pos,
                                            WCET_US.load(Ordering::Relaxed),
                                        );
                                        push_bytes(&mut msg, &mut pos, b" hwm=");
                                        push_u32(
                                            &mut msg,
                                            &mut pos,
                                            QUEUE_HIGH_WATER.load(Ordering::Relaxed),
                                        );
                                        push_bytes(&mut msg, &mut pos, b" drop=");
                                        push_u32(
                                            &mut msg,
                                            &mut pos,
                                            DROPPED_EVENTS.load(Ordering::Relaxed),
                                        );
                                        push_bytes(&mut msg, &mut pos, b" batt_mv=");
                                        push_u32(
                                            &mut msg,
                                            &mut pos,
                                            BATTERY_MV.load(Ordering::Relaxed) as u32,
                                        );
                                        push_bytes(&mut msg, &mut pos, b"\r\n");
                                        write_cli(&mut tx, &msg[..pos]).await;
                                    }
                                    "button" => post_event(&events, AppEvent::ButtonShort),
                                    "low_power" => post_event(&events, AppEvent::BatteryLow),
                                    "charger" => post_event(&events, AppEvent::ChargerAttached),
                                    "uncharge" => {
                                        post_event(&events, AppEvent::ChargingChanged(false))
                                    }
                                    "ota_begin" => {
                                        post_event(&events, AppEvent::Machine(SupEvent::OtaBegin))
                                    }
                                    "ota_done" => {
                                        post_event(&events, AppEvent::Machine(SupEvent::OtaDone))
                                    }
                                    "boot_fail" => {
                                        post_event(&events, AppEvent::Machine(SupEvent::BootFail))
                                    }
                                    "hot" => post_event(&events, AppEvent::Sample(4500)),
                                    "cool" => post_event(&events, AppEvent::Sample(2240)),
                                    "sabotage" => post_event(&events, AppEvent::Sabotage),
                                    "reboot" => {
                                        write_cli(&mut tx, b"rebooting...\r\n").await;
                                        Timer::after_millis(50).await;
                                        bsp::system_reset();
                                    }
                                    "" => {}
                                    _ => write_cli(&mut tx, b"unknown cmd\r\n").await,
                                }
                                len = 0;
                                write_cli(&mut tx, b"sys> ").await;
                            }
                            0x08 | 0x7f => len = len.saturating_sub(1),
                            c if c.is_ascii() && len < line.len() => {
                                line[len] = c;
                                len += 1;
                            }
                            _ => {}
                        }
                    }
                }
                Either::First(Err(_)) => break 'session,
                Either::Second(entry) => {
                    write_cli(&mut tx, b"\r\n[tap] ").await;
                    write_cli(&mut tx, entry.event.as_bytes()).await;
                    write_cli(&mut tx, b" -> ").await;
                    write_cli(&mut tx, entry.state.as_bytes()).await;
                    write_cli(&mut tx, b"\r\nsys> ").await;
                }
            }
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let (c0, c1) = bsp::init().await;
    info!("19-full-system pico2w ready (reset: {})", c0.reset_cause);

    let events = EVENTS_CELL.init(Channel::new());
    let net_ev = NET_EV_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());
    let tap = TAP_CELL.init(Channel::new());

    let c1_events = events.sender();
    let stack = CORE1_STACK.init(Core1Stack::new());
    spawn_core1(c0.core1, stack, move || {
        interrupt::SWI_IRQ_1.set_priority(interrupt::Priority::P1);
        let spawner_c1_fast = EXECUTOR_C1_HIGH.start(interrupt::SWI_IRQ_1);
        spawner_c1_fast
            .spawn(core1_fast_sampler(c1.d3_fast, c1_events).expect("spawn core1_fast_sampler"));

        let exec1 = CORE1_EXECUTOR.init(Executor::new());
        exec1.run(|spawner1| {
            spawner1.spawn(core1_heartbeat().expect("spawn core1_heartbeat"));
        });
    });

    spawner.spawn(cyw43_task(c0.cyw_runner).expect("spawn cyw43_task"));
    spawner.spawn(net_task(c0.net_runner).expect("spawn net_task"));
    spawner.spawn(wifi_task(c0.control, c0.stack, net_ev.sender()).expect("spawn wifi_task"));
    spawner.spawn(mqtt_task(c0.stack, net_ev.sender()).expect("spawn mqtt_task"));
    spawner.spawn(sensor_task(c0.i2c, events.sender()).expect("spawn sensor_task"));
    spawner.spawn(battery_task(c0.battery, events.sender()).expect("spawn battery_task"));
    spawner.spawn(button_task(c0.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(
        network_machine_task(net_ev.receiver(), events.sender())
            .expect("spawn network_machine_task"),
    );
    spawner.spawn(backoff_task(net_ev.sender()).expect("spawn backoff_task"));
    spawner.spawn(
        supervisor_task(
            events.receiver(),
            leds.sender(),
            tap.sender(),
            net_ev.sender(),
            c0.d2_supervisor,
            c0.updater,
            c0.wdt,
        )
        .expect("spawn supervisor_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), c0.led).expect("spawn led_worker"));
    spawner.spawn(usb_task(c0.usb_dev).expect("spawn usb_task"));
    spawner.spawn(
        console_task(c0.cdc_tx, c0.cdc_rx, events.sender(), tap.receiver())
            .expect("spawn console_task"),
    );
}
