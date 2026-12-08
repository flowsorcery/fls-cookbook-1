//! Chapter 13: TLS 1.3 and MQTTS — Nucleo-U545RE.
//!
//! Supports two transport profiles:
//! - Default (`not(feature = "wifi")`): composite USB CDC-ACM (Port 1 CLI including `time <unix>`,
//!   Port 2 `CdcStream`) wrapped in `embedded-tls` TLS 1.3 mTLS using STM32U5 hardware `RNG`,
//!   `CertVerifier`, P-256 `SigningKey`, and MFLN (`Bits12`), feeding `rust-mqtt` v5 over USB
//! - `--features wifi`: ST X-NUCLEO-67W61M1 (`ST67W611M1`) coprocessor over `SPI1` + `EXTI3`,
//!   synchronizing SNTP via `AT+CIPSNTPCFG` and opening an AT `"SSL"` socket on port 8883 via
//!   `at.socket_connect(0, BROKER_HOST, 8883, true, 30)` feeding `rust-mqtt` v5
//!
//! Hardware pins, clocks, USB CDC-ACM bridge + RNG, and W61 shield transport are isolated in
//! `cookbook-boards` (`cookbook_boards::wifi`).
//! User button B1 queues an immediate sample on short press or simulates `PublishTimeout`
//! when held >= 1.5 s.

#![no_std]
#![no_main]

use ch13_tls_mqtt_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::wifi as bsp;
use core::num::NonZero;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, Ordering};
use defmt::{info, warn};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::select::{select, select4, Either, Either4};
use embassy_stm32 as _;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Ticker, Timer};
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
#[cfg(feature = "wifi")]
use {embassy_usb as _, embedded_tls as _};

const CLIENT_ID: &str = "fls-device-01";
const TELEMETRY_TOPIC: &str = "device/01/evt/telemetry";
const SETPOINT_TOPIC: &str = "device/01/cmd/setpoint";
#[cfg(feature = "wifi")]
const BROKER_PORT: u16 = 8883;

#[cfg(not(feature = "wifi"))]
const BROKER_NAME: &str = match option_env!("FLS_BROKER_NAME") {
    Some(v) => v,
    None => "fls-broker.local",
};

#[cfg(feature = "wifi")]
const WIFI_SSID: &str = match option_env!("FLS_WIFI_SSID") {
    Some(v) => v,
    None => "fls-bench",
};
#[cfg(feature = "wifi")]
const WIFI_PASS: &str = match option_env!("FLS_WIFI_PASS") {
    Some(v) => v,
    None => "fls-bench-pass",
};
#[cfg(feature = "wifi")]
const BROKER_HOST: &str = match option_env!("FLS_BROKER_HOST") {
    Some(v) => v,
    None => "192.168.1.10",
};
#[cfg(feature = "wifi")]
const NTP_HOST: &str = match option_env!("FLS_NTP_HOST") {
    Some(v) => v,
    None => "pool.ntp.org",
};

/// Self-signed ECDSA P-256 bench CA certificate (`CN=fls-bench-ca`, DER).
#[cfg(not(feature = "wifi"))]
const BENCH_CA_DER: &[u8] = &[
    0x30, 0x82, 0x01, 0x82, 0x30, 0x82, 0x01, 0x29, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x14, 0x65,
    0x1c, 0x91, 0x13, 0x55, 0x1a, 0xc0, 0xe9, 0xe3, 0x8c, 0x67, 0x9b, 0x73, 0x0c, 0x68, 0x21, 0x7f,
    0xf0, 0x09, 0x7e, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02, 0x30,
    0x17, 0x31, 0x15, 0x30, 0x13, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x0c, 0x65, 0x73, 0x72, 0x2d,
    0x62, 0x65, 0x6e, 0x63, 0x68, 0x2d, 0x63, 0x61, 0x30, 0x1e, 0x17, 0x0d, 0x32, 0x36, 0x31, 0x31,
    0x31, 0x38, 0x32, 0x30, 0x33, 0x35, 0x32, 0x39, 0x5a, 0x17, 0x0d, 0x33, 0x36, 0x31, 0x31, 0x31,
    0x35, 0x32, 0x30, 0x33, 0x35, 0x32, 0x39, 0x5a, 0x30, 0x17, 0x31, 0x15, 0x30, 0x13, 0x06, 0x03,
    0x55, 0x04, 0x03, 0x0c, 0x0c, 0x65, 0x73, 0x72, 0x2d, 0x62, 0x65, 0x6e, 0x63, 0x68, 0x2d, 0x63,
    0x61, 0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
    0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04, 0x60, 0xe5, 0x50, 0x72,
    0x14, 0xb5, 0x2c, 0xbe, 0x48, 0xb6, 0x9d, 0x92, 0x0b, 0xf5, 0x0f, 0x0d, 0x80, 0xfa, 0x00, 0xca,
    0xd8, 0xcf, 0x7e, 0x98, 0x1b, 0xcc, 0xc8, 0x51, 0xac, 0xfd, 0x31, 0x01, 0x04, 0x3f, 0xa1, 0x90,
    0x7e, 0xd5, 0xa3, 0xc6, 0x2c, 0x2c, 0x2a, 0xab, 0xcd, 0x6d, 0xdc, 0xbe, 0x6d, 0x64, 0x07, 0x66,
    0x05, 0x70, 0xde, 0xdd, 0x26, 0x9a, 0xe7, 0x75, 0xbd, 0x04, 0xc3, 0x39, 0xa3, 0x53, 0x30, 0x51,
    0x30, 0x1d, 0x06, 0x03, 0x55, 0x1d, 0x0e, 0x04, 0x16, 0x04, 0x14, 0x58, 0x7a, 0xa1, 0x10, 0x0f,
    0x9f, 0xc7, 0xf1, 0xb2, 0x37, 0x5a, 0xe8, 0x33, 0x3c, 0x7e, 0x2e, 0xf9, 0x22, 0xdc, 0xca, 0x30,
    0x1f, 0x06, 0x03, 0x55, 0x1d, 0x23, 0x04, 0x18, 0x30, 0x16, 0x80, 0x14, 0x58, 0x7a, 0xa1, 0x10,
    0x0f, 0x9f, 0xc7, 0xf1, 0xb2, 0x37, 0x5a, 0xe8, 0x33, 0x3c, 0x7e, 0x2e, 0xf9, 0x22, 0xdc, 0xca,
    0x30, 0x0f, 0x06, 0x03, 0x55, 0x1d, 0x13, 0x01, 0x01, 0xff, 0x04, 0x05, 0x30, 0x03, 0x01, 0x01,
    0xff, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02, 0x03, 0x47, 0x00,
    0x30, 0x44, 0x02, 0x20, 0x75, 0x5a, 0x67, 0xa2, 0x7e, 0x9e, 0x9b, 0xcf, 0x02, 0x40, 0x48, 0xdb,
    0x5c, 0xf1, 0x19, 0xed, 0x84, 0xb1, 0x43, 0x1b, 0x88, 0x7b, 0xe8, 0xc9, 0xf0, 0x26, 0xb1, 0xcf,
    0x75, 0xe3, 0x0b, 0xd8, 0x02, 0x20, 0x05, 0x73, 0xa4, 0xbd, 0x49, 0xb7, 0x77, 0xc9, 0x37, 0x28,
    0x83, 0x28, 0x4c, 0x05, 0xa7, 0x08, 0x17, 0x72, 0xef, 0xf4, 0x8d, 0x67, 0x15, 0x55, 0xbb, 0x8d,
    0xcb, 0xa6, 0xaf, 0x71, 0x4e, 0xaf,
];

/// Bench-only mTLS device certificate (`CN=fls-device-01`, signed by `BENCH_CA_DER`).
#[cfg(not(feature = "wifi"))]
const DEVICE_CERT_DER: &[u8] = &[
    0x30, 0x82, 0x01, 0x74, 0x30, 0x82, 0x01, 0x19, 0xa0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x14, 0x04,
    0xe5, 0xe4, 0x95, 0x69, 0x2d, 0x2c, 0x5a, 0xa8, 0x6b, 0x92, 0x28, 0xf2, 0x93, 0x01, 0x81, 0x56,
    0x25, 0x8a, 0x79, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02, 0x30,
    0x17, 0x31, 0x15, 0x30, 0x13, 0x06, 0x03, 0x55, 0x04, 0x03, 0x0c, 0x0c, 0x65, 0x73, 0x72, 0x2d,
    0x62, 0x65, 0x6e, 0x63, 0x68, 0x2d, 0x63, 0x61, 0x30, 0x1e, 0x17, 0x0d, 0x32, 0x36, 0x31, 0x31,
    0x31, 0x38, 0x32, 0x30, 0x33, 0x35, 0x32, 0x39, 0x5a, 0x17, 0x0d, 0x33, 0x36, 0x31, 0x31, 0x31,
    0x35, 0x32, 0x30, 0x33, 0x35, 0x32, 0x39, 0x5a, 0x30, 0x18, 0x31, 0x16, 0x30, 0x14, 0x06, 0x03,
    0x55, 0x04, 0x03, 0x0c, 0x0d, 0x65, 0x73, 0x72, 0x2d, 0x64, 0x65, 0x76, 0x69, 0x63, 0x65, 0x2d,
    0x30, 0x31, 0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06,
    0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00, 0x04, 0x40, 0x06, 0x41,
    0x78, 0x8e, 0x53, 0xd3, 0xd1, 0x97, 0x9d, 0xa6, 0xc5, 0x61, 0x91, 0x0a, 0xf3, 0x77, 0x3d, 0x9d,
    0x7d, 0x1d, 0x75, 0x9f, 0x1e, 0x1c, 0x5c, 0xd3, 0x83, 0x80, 0x2d, 0xe4, 0x79, 0x13, 0x50, 0x6d,
    0xb2, 0xcb, 0x33, 0x4a, 0xbf, 0xb1, 0x7f, 0xcb, 0x74, 0xf1, 0xd8, 0xa9, 0xe0, 0xf4, 0x22, 0xda,
    0x25, 0x0b, 0x85, 0x4c, 0xa3, 0x66, 0x85, 0x80, 0x26, 0xbf, 0x6b, 0xeb, 0xcd, 0xa3, 0x42, 0x30,
    0x40, 0x30, 0x1d, 0x06, 0x03, 0x55, 0x1d, 0x0e, 0x04, 0x16, 0x04, 0x14, 0xa2, 0x33, 0x08, 0xde,
    0xb9, 0x91, 0xc7, 0x30, 0x71, 0x8c, 0x17, 0x2b, 0x21, 0xf8, 0x5f, 0xb4, 0x45, 0x4e, 0xa9, 0x04,
    0x30, 0x1f, 0x06, 0x03, 0x55, 0x1d, 0x23, 0x04, 0x18, 0x30, 0x16, 0x80, 0x14, 0x58, 0x7a, 0xa1,
    0x10, 0x0f, 0x9f, 0xc7, 0xf1, 0xb2, 0x37, 0x5a, 0xe8, 0x33, 0x3c, 0x7e, 0x2e, 0xf9, 0x22, 0xdc,
    0xca, 0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02, 0x03, 0x49, 0x00,
    0x30, 0x46, 0x02, 0x21, 0x00, 0xf6, 0xf5, 0x8b, 0x5a, 0xfd, 0x29, 0x1d, 0x88, 0x25, 0xe4, 0x83,
    0xa3, 0x4b, 0x5b, 0x57, 0xf0, 0x03, 0x84, 0xc6, 0x5a, 0x1e, 0x65, 0xc7, 0x98, 0x0e, 0x86, 0x01,
    0xc6, 0x51, 0xb2, 0x91, 0x3d, 0x02, 0x21, 0x00, 0x83, 0xcb, 0xa0, 0xf5, 0xca, 0x9e, 0xec, 0xe5,
    0x03, 0x25, 0x58, 0x56, 0x4a, 0x43, 0x4c, 0xd0, 0x02, 0x84, 0x87, 0xc3, 0xb0, 0xb1, 0x27, 0xd3,
    0xe4, 0x28, 0xf1, 0x0e, 0xc9, 0x7e, 0xd6, 0xc2,
];

/// Bench-only SEC1 ECDSA P-256 private key paired with `DEVICE_CERT_DER`.
#[cfg(not(feature = "wifi"))]
const DEVICE_KEY_DER: &[u8] = &[
    0x30, 0x77, 0x02, 0x01, 0x01, 0x04, 0x20, 0x98, 0x81, 0xed, 0x35, 0x97, 0x82, 0xe5, 0x6e, 0x40,
    0x24, 0x6b, 0x60, 0xaf, 0x43, 0xa4, 0xc9, 0x63, 0xb8, 0x07, 0x54, 0xa5, 0x53, 0x27, 0x26, 0x03,
    0xfe, 0xd6, 0x1b, 0xb2, 0x7f, 0xc7, 0x62, 0xa0, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d,
    0x03, 0x01, 0x07, 0xa1, 0x44, 0x03, 0x42, 0x00, 0x04, 0x40, 0x06, 0x41, 0x78, 0x8e, 0x53, 0xd3,
    0xd1, 0x97, 0x9d, 0xa6, 0xc5, 0x61, 0x91, 0x0a, 0xf3, 0x77, 0x3d, 0x9d, 0x7d, 0x1d, 0x75, 0x9f,
    0x1e, 0x1c, 0x5c, 0xd3, 0x83, 0x80, 0x2d, 0xe4, 0x79, 0x13, 0x50, 0x6d, 0xb2, 0xcb, 0x33, 0x4a,
    0xbf, 0xb1, 0x7f, 0xcb, 0x74, 0xf1, 0xd8, 0xa9, 0xe0, 0xf4, 0x22, 0xda, 0x25, 0x0b, 0x85, 0x4c,
    0xa3, 0x66, 0x85, 0x80, 0x26, 0xbf, 0x6b, 0xeb, 0xcd,
];

#[derive(Clone, Copy)]
struct TelemetrySample {
    seq: u32,
    uptime_s: u32,
    setpoint_mc: i32,
}

struct OfflineRing<const N: usize> {
    buf: [Option<TelemetrySample>; N],
    head: usize,
    len: usize,
    dropped: u32,
}

impl<const N: usize> OfflineRing<N> {
    const fn new() -> Self {
        Self {
            buf: [None; N],
            head: 0,
            len: 0,
            dropped: 0,
        }
    }

    fn push(&mut self, sample: TelemetrySample) {
        if self.len == N {
            self.head = (self.head + 1) % N;
            self.len -= 1;
            self.dropped = self.dropped.saturating_add(1);
        }
        let tail = (self.head + self.len) % N;
        self.buf[tail] = Some(sample);
        self.len += 1;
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

fn format_telemetry(sample: &TelemetrySample, out: &mut [u8; 96]) -> usize {
    let mut pos = 0;
    let whole = (sample.setpoint_mc.max(0) as u32) / 1000;
    let tenths = ((sample.setpoint_mc.max(0) as u32) % 1000) / 100;
    push_bytes(out, &mut pos, b"{\"seq\":");
    push_u32(out, &mut pos, sample.seq);
    push_bytes(out, &mut pos, b",\"uptime_s\":");
    push_u32(out, &mut pos, sample.uptime_s);
    push_bytes(out, &mut pos, b",\"setpoint_c\":");
    push_u32(out, &mut pos, whole);
    push_bytes(out, &mut pos, b".");
    push_u32(out, &mut pos, tenths);
    push_bytes(out, &mut pos, b",\"tls\":true}");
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

fn backoff_ms(attempt: u32) -> u32 {
    2_000u32 << attempt.min(4)
}

#[derive(Clone, Copy)]
enum LedMode {
    Offline,
    Connecting,
    Online,
    Fault,
}

// Rule M2/M5: ThreadModeRawMutex — all tasks share the single thread-mode executor (no ISR/multicore access).
static EVENTS: Channel<ThreadModeRawMutex, HsmEvent, 16> = Channel::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor sample queue from producers to transport tasks.
static TELEM_CH: Channel<ThreadModeRawMutex, TelemetrySample, 12> = Channel::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor control signal from machine_task to w61_tls_task.
static WIFI_GO: Signal<ThreadModeRawMutex, bool> = Signal::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor control signal from machine_task to transport tasks.
static MQTT_GO: Signal<ThreadModeRawMutex, bool> = Signal::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor timer arm signal from machine_task to backoff_task.
static BACKOFF_ARM: Signal<ThreadModeRawMutex, u32> = Signal::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor fault-injection signal to transport tasks.
static SIMULATE_TIMEOUT: Signal<ThreadModeRawMutex, ()> = Signal::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor mode signal from machine_task to led_task.
static LED_MODE: Signal<ThreadModeRawMutex, LedMode> = Signal::new();
static SETPOINT_MC: AtomicI32 = AtomicI32::new(22_000);
static SAMPLE_SEQ: AtomicU32 = AtomicU32::new(1);
static MACHINE_STATE: AtomicU8 = AtomicU8::new(0);
static LINK_ONLINE: AtomicBool = AtomicBool::new(false);

async fn publish_sample<'c, 'b, T>(
    client: &mut Client<'c, 'b, T, BumpBuffer<'b>, 1, 1, 1, 0, 1, 0, 0>,
    sample: &TelemetrySample,
) -> Result<(), ()>
where
    T: embedded_io_async::Read + embedded_io_async::Write,
{
    let mut payload = [0u8; 96];
    let n = format_telemetry(sample, &mut payload);
    let tn = TopicName::new_unchecked(MqttString::try_from(TELEMETRY_TOPIC).map_err(|_| ())?);
    let opts = PublicationOptions::new(TopicReference::Name(tn));
    client
        .publish(&opts, Bytes::from(&payload[..n]))
        .await
        .map(|_| ())
        .map_err(|e| {
            warn!("mqtt publish err: {:?}", e);
        })
}

async fn drive_mqtt_transport<T>(
    transport: T,
    ring: &mut OfflineRing<12>,
    tx: &Sender<'static, ThreadModeRawMutex, HsmEvent, 16>,
) -> bool
where
    T: embedded_io_async::Read + embedded_io_async::Write,
{
    let mut bump_storage = [0u8; 1024];
    let mut bump = BumpBuffer::new(&mut bump_storage);
    let mut client = Client::<'_, '_, _, _, 1, 1, 1, 0, 1, 0, 0>::new(&mut bump);

    let keep_alive = KeepAlive::Seconds(NonZero::new(30).expect("non-zero keepalive"));
    let conn_opts = ConnectOptions::new().clean_start().keep_alive(keep_alive);
    let cid = MqttString::try_from(CLIENT_ID).ok();
    if let Err(e) = client.connect(transport, &conn_opts, cid).await {
        warn!("mqtt connect failed: {:?}", e);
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
        warn!("mqtt subscribe failed");
        return false;
    }
    match client.poll().await {
        Ok(MqttEvent::Suback(_)) => {}
        other => {
            warn!("expected suback, got {:?}", other);
            return false;
        }
    }

    tx.send(HsmEvent::MqttUp).await;
    info!("tls+mqtt connected, draining {} buffered samples", ring.len);

    while let Some(buffered) = ring.pop() {
        if publish_sample(&mut client, &buffered).await.is_err() {
            ring.push(buffered);
            tx.send(HsmEvent::PublishTimeout).await;
            return true;
        }
    }

    let mut keepalive = Ticker::every(Duration::from_secs(20));
    loop {
        let sel = select4(
            client.poll_header(),
            TELEM_CH.receive(),
            keepalive.next(),
            select(MQTT_GO.wait(), SIMULATE_TIMEOUT.wait()),
        )
        .await;

        match sel {
            Either4::First(Ok(hdr)) => match client.poll_body(hdr).await {
                Ok(MqttEvent::Publish(p)) => {
                    if p.topic.name().map(|t| t.as_ref().as_ref()) == Some(SETPOINT_TOPIC) {
                        if let Some(mc) = parse_setpoint_mc(p.message.as_bytes()) {
                            SETPOINT_MC.store(mc, Ordering::Relaxed);
                            info!("setpoint updated to {} mC", mc);
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    warn!("mqtt rx error: {:?}", e);
                    tx.send(HsmEvent::MqttDown).await;
                    return true;
                }
            },
            Either4::First(Err(_)) => {
                warn!("mqtt header read failed");
                tx.send(HsmEvent::MqttDown).await;
                return true;
            }
            Either4::Second(sample) => {
                if publish_sample(&mut client, &sample).await.is_err() {
                    ring.push(sample);
                    tx.send(HsmEvent::PublishTimeout).await;
                    return true;
                }
            }
            Either4::Third(()) => {
                if client.ping().await.is_err() {
                    tx.send(HsmEvent::PublishTimeout).await;
                    return true;
                }
            }
            Either4::Fourth(Either::Second(())) => {
                tx.send(HsmEvent::PublishTimeout).await;
                return true;
            }
            Either4::Fourth(Either::First(false)) => {
                let _ = client.disconnect(&Default::default()).await;
                return true;
            }
            Either4::Fourth(Either::First(true)) => {}
        }
    }
}

fn dispatch_action(action: &str, ev: Option<HsmEvent>, attempts: &mut u32, rt: &mut HsmRuntime) {
    match action {
        "wifi_reconnect" => {
            MACHINE_STATE.store(0, Ordering::Relaxed);
            *attempts = 0;
            rt.set_slot("attempts", 0).expect("attempts slot");
            MQTT_GO.signal(false);
            WIFI_GO.signal(true);
            LED_MODE.signal(LedMode::Offline);
        }
        "connect_mqtt" => {
            MACHINE_STATE.store(1, Ordering::Relaxed);
            if matches!(ev, Some(HsmEvent::PublishTimeout)) {
                info!(
                    "retry budget exhausted (attempts={}), reconnecting MQTTS",
                    *attempts
                );
                *attempts = 0;
                rt.set_slot("attempts", 0).expect("attempts slot");
            }
            MQTT_GO.signal(true);
            LED_MODE.signal(LedMode::Connecting);
        }
        "mqtt_online" => {
            MACHINE_STATE.store(2, Ordering::Relaxed);
            *attempts = 0;
            rt.set_slot("attempts", 0).expect("attempts slot");
            LED_MODE.signal(LedMode::Online);
        }
        "arm_backoff" => {
            MACHINE_STATE.store(3, Ordering::Relaxed);
            let wait_ms = backoff_ms(*attempts);
            *attempts = attempts.saturating_add(1);
            rt.set_slot("attempts", *attempts as i32)
                .expect("attempts slot");
            MQTT_GO.signal(false);
            BACKOFF_ARM.signal(wait_ms);
            LED_MODE.signal(LedMode::Fault);
        }
        _ => {}
    }
}

#[embassy_executor::task]
async fn machine_task(rx: Receiver<'static, ThreadModeRawMutex, HsmEvent, 16>) {
    let mut rt = HsmRuntime::new(0);
    let mut attempts: u32 = 0;

    let init_snap = rt.snapshot();
    info!("ch13 machine init state={}", init_snap.leaf_state);
    let (init_acts, n) = rt.drain_actions();
    for &action in init_acts[..n].iter().flatten() {
        dispatch_action(action, None, &mut attempts, &mut rt);
    }

    loop {
        let ev = rx.receive().await;
        if matches!(ev, HsmEvent::PublishTimeout) {
            rt.set_slot("attempts", attempts as i32)
                .expect("attempts slot");
        }

        let (snap, acts, n, _, _) = rt.step_and_collect(ev);
        info!(
            "state={} action={} attempts={}",
            snap.state_path,
            acts[..n].first().copied().flatten().unwrap_or("none"),
            attempts
        );

        for &action in acts[..n].iter().flatten() {
            dispatch_action(action, Some(ev), &mut attempts, &mut rt);
        }
    }
}

#[embassy_executor::task]
async fn backoff_task(tx: Sender<'static, ThreadModeRawMutex, HsmEvent, 16>) {
    loop {
        let wait_ms = BACKOFF_ARM.wait().await;
        info!("backoff timer armed for {} ms", wait_ms);
        Timer::after_millis(wait_ms as u64).await;
        tx.send(HsmEvent::TimerElapsed).await;
    }
}

#[embassy_executor::task]
async fn sampler_task() {
    let mut ticker = Ticker::every(Duration::from_secs(2));
    loop {
        ticker.next().await;
        let seq = SAMPLE_SEQ.fetch_add(1, Ordering::Relaxed);
        let sample = TelemetrySample {
            seq,
            uptime_s: Instant::now().as_secs() as u32,
            setpoint_mc: SETPOINT_MC.load(Ordering::Relaxed),
        };
        let _ = TELEM_CH.try_send(sample);
    }
}

#[embassy_executor::task]
async fn button_task(mut btn: bsp::ButtonInput) {
    loop {
        btn.wait_for_falling_edge().await;
        Timer::after_millis(25).await;
        if btn.is_high() {
            continue;
        }
        let pressed_at = Instant::now();
        btn.wait_for_rising_edge().await;
        if pressed_at.elapsed() >= Duration::from_millis(1500) {
            warn!("button hold -> simulated PublishTimeout");
            SIMULATE_TIMEOUT.signal(());
        } else {
            let seq = SAMPLE_SEQ.fetch_add(1, Ordering::Relaxed);
            let sample = TelemetrySample {
                seq,
                uptime_s: Instant::now().as_secs() as u32,
                setpoint_mc: SETPOINT_MC.load(Ordering::Relaxed),
            };
            let _ = TELEM_CH.try_send(sample);
        }
    }
}

#[embassy_executor::task]
async fn led_task(mut led: bsp::LedOutput) {
    let mut mode = LedMode::Offline;
    loop {
        let period_ms = match mode {
            LedMode::Offline => 900,
            LedMode::Connecting => 250,
            LedMode::Online => 2000,
            LedMode::Fault => 120,
        };
        if let Either::First(next) = select(LED_MODE.wait(), Timer::after_millis(period_ms)).await {
            mode = next;
        } else {
            match mode {
                LedMode::Online => {
                    led.set_high();
                    Timer::after_millis(40).await;
                    led.set_low();
                }
                _ => led.toggle(),
            }
        }
    }
}

#[cfg(not(feature = "wifi"))]
mod usb_tls_bridge {
    use super::*;
    use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx};
    use embassy_usb::driver::EndpointError;
    use embassy_usb::UsbDevice;
    use embedded_tls::pki::CertVerifier;
    use embedded_tls::{
        Aes128GcmSha256, Certificate, CryptoProvider, CryptoRngCore, MaxFragmentLength,
        SignatureScheme, TlsClock, TlsConfig, TlsConnection, TlsContext, TlsError, TlsVerifier,
        TLS_RECORD_OVERHEAD,
    };
    use p256::ecdsa::{DerSignature, SigningKey};
    use p256::SecretKey;

    static CLOCK_VALID: AtomicBool = AtomicBool::new(false);
    static EPOCH_BASE_SECS: AtomicU32 = AtomicU32::new(0);
    static SYNC_UPTIME_SECS: AtomicU32 = AtomicU32::new(0);

    struct WallClock;

    impl TlsClock for WallClock {
        fn now() -> Option<u64> {
            if !CLOCK_VALID.load(Ordering::Relaxed) {
                return None;
            }
            let base = EPOCH_BASE_SECS.load(Ordering::Relaxed) as u64;
            let synced_at = SYNC_UPTIME_SECS.load(Ordering::Relaxed) as u64;
            let elapsed = Instant::now().as_secs().saturating_sub(synced_at);
            Some(base + elapsed)
        }
    }

    struct StmRng<'a>(&'a mut bsp::HardwareRng);

    impl rand_core::RngCore for StmRng<'_> {
        fn next_u32(&mut self) -> u32 {
            self.0.next_u32()
        }

        fn next_u64(&mut self) -> u64 {
            ((self.0.next_u32() as u64) << 32) | (self.0.next_u32() as u64)
        }

        fn fill_bytes(&mut self, dest: &mut [u8]) {
            self.0.fill_bytes(dest);
        }

        fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
            self.0.fill_bytes(dest);
            Ok(())
        }
    }

    impl rand_core::CryptoRng for StmRng<'_> {}

    struct BenchTlsProvider<'a> {
        rng: StmRng<'a>,
        verifier: CertVerifier<'static, Aes128GcmSha256, WallClock, 4096>,
    }

    impl<'a> BenchTlsProvider<'a> {
        fn new(rng: &'a mut bsp::HardwareRng) -> Self {
            Self {
                rng: StmRng(rng),
                verifier: CertVerifier::new(Certificate::X509(BENCH_CA_DER)),
            }
        }
    }

    impl CryptoProvider for BenchTlsProvider<'_> {
        type CipherSuite = Aes128GcmSha256;
        type Signature = DerSignature;

        fn rng(&mut self) -> impl CryptoRngCore {
            &mut self.rng
        }

        fn verifier(&mut self) -> Result<&mut impl TlsVerifier<Self::CipherSuite>, TlsError> {
            Ok(&mut self.verifier)
        }

        fn signer(
            &mut self,
        ) -> Result<(impl signature::SignerMut<Self::Signature>, SignatureScheme), TlsError>
        {
            let key = SecretKey::from_sec1_der(DEVICE_KEY_DER)
                .map_err(|_| TlsError::InvalidPrivateKey)?;
            Ok((
                SigningKey::from(&key),
                SignatureScheme::EcdsaSecp256r1Sha256,
            ))
        }

        fn client_cert(&mut self) -> Option<Certificate<impl AsRef<[u8]>>> {
            Some(Certificate::X509(DEVICE_CERT_DER))
        }
    }

    struct CdcStream<'a> {
        tx: &'a mut CdcTx<'static, bsp::UsbDrv>,
        rx: &'a mut CdcRx<'static, bsp::UsbDrv>,
        disabled: &'a mut bool,
        buf: [u8; 64],
        pos: usize,
        len: usize,
    }

    impl<'a> CdcStream<'a> {
        fn new(
            tx: &'a mut CdcTx<'static, bsp::UsbDrv>,
            rx: &'a mut CdcRx<'static, bsp::UsbDrv>,
            disabled: &'a mut bool,
        ) -> Self {
            Self {
                tx,
                rx,
                disabled,
                buf: [0; 64],
                pos: 0,
                len: 0,
            }
        }
    }

    impl embedded_io_async::ErrorType for CdcStream<'_> {
        type Error = embedded_io_async::ErrorKind;
    }

    impl embedded_io_async::Read for CdcStream<'_> {
        async fn read(&mut self, out: &mut [u8]) -> Result<usize, Self::Error> {
            if out.is_empty() {
                return Ok(0);
            }
            while self.pos >= self.len {
                match self.rx.read_packet(&mut self.buf).await {
                    Ok(0) => continue,
                    Ok(n) => {
                        self.pos = 0;
                        self.len = n;
                    }
                    Err(EndpointError::Disabled) => {
                        *self.disabled = true;
                        return Ok(0);
                    }
                    Err(_) => return Err(embedded_io_async::ErrorKind::Other),
                }
            }
            let n = out.len().min(self.len - self.pos);
            out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    impl embedded_io_async::Write for CdcStream<'_> {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
            if buf.is_empty() {
                return Ok(0);
            }
            let chunk = &buf[..buf.len().min(64)];
            self.tx.write_packet(chunk).await.map_err(|e| {
                if matches!(e, EndpointError::Disabled) {
                    *self.disabled = true;
                }
                embedded_io_async::ErrorKind::Other
            })?;
            if chunk.len() == 64 {
                self.tx.write_packet(&[]).await.map_err(|e| {
                    if matches!(e, EndpointError::Disabled) {
                        *self.disabled = true;
                    }
                    embedded_io_async::ErrorKind::Other
                })?;
            }
            Ok(chunk.len())
        }

        async fn flush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    #[embassy_executor::task]
    pub async fn usb_task(mut dev: UsbDevice<'static, bsp::UsbDrv>) -> ! {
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
    pub async fn cli_task(
        mut tx: CdcTx<'static, bsp::UsbDrv>,
        mut rx: CdcRx<'static, bsp::UsbDrv>,
        ev_tx: Sender<'static, ThreadModeRawMutex, HsmEvent, 16>,
    ) {
        loop {
            tx.wait_connection().await;
            write_cli(
                &mut tx,
                b"\r\nch13-tls-mqtt CDC console ready (`help`, `status`, `time <unix>`, `link up`, `link down`, `pub`, `timeout`, `set <mc>`)\r\n> ",
            )
            .await;
            let mut line = [0u8; 64];
            let mut len = 0usize;
            let mut pkt = [0u8; 64];

            'session: loop {
                match rx.read_packet(&mut pkt).await {
                    Ok(n) => {
                        for &b in &pkt[..n] {
                            match b {
                                b'\r' | b'\n' => {
                                    write_cli(&mut tx, b"\r\n").await;
                                    let cmd =
                                        core::str::from_utf8(&line[..len]).unwrap_or("").trim();
                                    match cmd {
                                        "help" => {
                                            write_cli(
                                                &mut tx,
                                                b"cmds: status, time <unix>, link up, link down, pub, timeout, set <mc>\r\n",
                                            )
                                            .await;
                                        }
                                        "status" => {
                                            let st = match MACHINE_STATE.load(Ordering::Relaxed) {
                                                0 => "Disconnected",
                                                1 => "MqttConnecting",
                                                2 => "MqttConnected",
                                                _ => "Backoff",
                                            };
                                            write_cli(&mut tx, b"state=").await;
                                            write_cli(&mut tx, st.as_bytes()).await;
                                            write_cli(&mut tx, b"\r\n").await;
                                        }
                                        "link up" => {
                                            LINK_ONLINE.store(true, Ordering::Relaxed);
                                            let _ = ev_tx.try_send(HsmEvent::WifiUp);
                                        }
                                        "link down" => {
                                            LINK_ONLINE.store(false, Ordering::Relaxed);
                                            let _ = ev_tx.try_send(HsmEvent::WifiDown);
                                        }
                                        "pub" => {
                                            let seq = SAMPLE_SEQ.fetch_add(1, Ordering::Relaxed);
                                            let _ = TELEM_CH.try_send(TelemetrySample {
                                                seq,
                                                uptime_s: Instant::now().as_secs() as u32,
                                                setpoint_mc: SETPOINT_MC.load(Ordering::Relaxed),
                                            });
                                        }
                                        "timeout" => {
                                            SIMULATE_TIMEOUT.signal(());
                                        }
                                        other => {
                                            if let Some(arg) = other.strip_prefix("time ") {
                                                if let Ok(unix) = arg.trim().parse::<u32>() {
                                                    EPOCH_BASE_SECS.store(unix, Ordering::Relaxed);
                                                    SYNC_UPTIME_SECS.store(
                                                        Instant::now().as_secs() as u32,
                                                        Ordering::Relaxed,
                                                    );
                                                    CLOCK_VALID.store(true, Ordering::Relaxed);
                                                    write_cli(&mut tx, b"clock synced\r\n").await;
                                                } else {
                                                    write_cli(&mut tx, b"invalid epoch\r\n").await;
                                                }
                                            } else if let Some(arg) = other.strip_prefix("set ") {
                                                if let Some(mc) = parse_setpoint_mc(arg.as_bytes())
                                                {
                                                    SETPOINT_MC.store(mc, Ordering::Relaxed);
                                                    write_cli(&mut tx, b"ok\r\n").await;
                                                } else {
                                                    write_cli(&mut tx, b"invalid setpoint\r\n")
                                                        .await;
                                                }
                                            }
                                        }
                                    }
                                    len = 0;
                                    write_cli(&mut tx, b"> ").await;
                                }
                                0x08 | 0x7f => {
                                    len = len.saturating_sub(1);
                                }
                                c if c.is_ascii() && len < line.len() => {
                                    line[len] = c;
                                    len += 1;
                                }
                                _ => {}
                            }
                        }
                    }
                    Err(EndpointError::Disabled) => break 'session,
                    Err(_) => break 'session,
                }
            }
        }
    }

    #[embassy_executor::task]
    pub async fn tls_mqtt_bridge_task(
        mut net_tx: CdcTx<'static, bsp::UsbDrv>,
        mut net_rx: CdcRx<'static, bsp::UsbDrv>,
        mut rng: bsp::HardwareRng,
        tx: Sender<'static, ThreadModeRawMutex, HsmEvent, 16>,
    ) {
        let mut ring = OfflineRing::<12>::new();
        let mut active = false;

        loop {
            while !LINK_ONLINE.load(Ordering::Relaxed) {
                active = false;
                match select(net_tx.wait_connection(), TELEM_CH.receive()).await {
                    Either::First(()) => {
                        LINK_ONLINE.store(true, Ordering::Relaxed);
                        tx.send(HsmEvent::WifiUp).await;
                    }
                    Either::Second(sample) => ring.push(sample),
                }
            }

            if !active {
                match select(MQTT_GO.wait(), TELEM_CH.receive()).await {
                    Either::First(go) => active = go,
                    Either::Second(sample) => ring.push(sample),
                }
                continue;
            }

            if !CLOCK_VALID.load(Ordering::Relaxed) {
                // Time before trust: `embedded-tls` skips the validity window when
                // the clock answers `None`; the console's `time <unix>` sets it.
                warn!("clock not set; TLS session refused until `time <unix>`");
                active = false;
                tx.send(HsmEvent::MqttDown).await;
                continue;
            }

            let mut usb_disabled = false;
            let established = {
                let stream = CdcStream::new(&mut net_tx, &mut net_rx, &mut usb_disabled);
                let mut rec_rx = [0u8; 4096 + TLS_RECORD_OVERHEAD];
                let mut rec_tx = [0u8; 4096 + TLS_RECORD_OVERHEAD];
                let tls_cfg = TlsConfig::new()
                    .with_server_name(BROKER_NAME)
                    .with_max_fragment_length(MaxFragmentLength::Bits12);
                let mut tls =
                    TlsConnection::<'_, _, Aes128GcmSha256>::new(stream, &mut rec_rx, &mut rec_tx);
                if let Err(e) = tls
                    .open(TlsContext::new(&tls_cfg, BenchTlsProvider::new(&mut rng)))
                    .await
                {
                    warn!("usb tls handshake failed: {:?}", e);
                    false
                } else {
                    drive_mqtt_transport(tls, &mut ring, &tx).await
                }
            };
            active = false;
            if usb_disabled {
                LINK_ONLINE.store(false, Ordering::Relaxed);
                tx.send(HsmEvent::WifiDown).await;
            } else if !established {
                // Rule E2: USB link stays up; report MqttDown so NetworkHsm owns backoff.
                tx.send(HsmEvent::MqttDown).await;
            }
        }
    }
}

#[cfg(feature = "wifi")]
mod w61_tls_bridge {
    use super::*;
    use w61::at::{AtError, AtLink, Event as W61Event, T_NET, T_SYS};

    extern crate alloc;

    struct W61Socket<'a> {
        at: &'a mut AtLink<bsp::W61Spi>,
        id: u8,
        pending: u32,
        closed: bool,
    }

    impl<'a> W61Socket<'a> {
        fn new(at: &'a mut AtLink<bsp::W61Spi>, id: u8) -> Self {
            Self {
                at,
                id,
                pending: 0,
                closed: false,
            }
        }
    }

    impl embedded_io_async::ErrorType for W61Socket<'_> {
        type Error = embedded_io_async::ErrorKind;
    }

    impl embedded_io_async::Read for W61Socket<'_> {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
            if buf.is_empty() || self.closed {
                return Ok(0);
            }
            loop {
                loop {
                    match self.at.poll_event() {
                        Some(W61Event::DataAvailable { link, len }) if link == self.id => {
                            self.pending = len;
                            break;
                        }
                        Some(W61Event::SocketClosed { link }) if link == self.id => {
                            self.closed = true;
                            return Ok(0);
                        }
                        Some(_) => {}
                        None => break,
                    }
                }
                if self.pending == 0 {
                    if let Err(AtError::Module) = self.at.poll_idle().await {
                        return Err(embedded_io_async::ErrorKind::Other);
                    }
                    loop {
                        match self.at.poll_event() {
                            Some(W61Event::DataAvailable { link, len }) if link == self.id => {
                                self.pending = len;
                                break;
                            }
                            Some(W61Event::SocketClosed { link }) if link == self.id => {
                                self.closed = true;
                                return Ok(0);
                            }
                            Some(_) => {}
                            None => break,
                        }
                    }
                }
                if self.pending > 0 {
                    let n = self
                        .at
                        .socket_recv(self.id, buf)
                        .await
                        .map_err(|_| embedded_io_async::ErrorKind::Other)?;
                    if n > 0 {
                        self.pending = self.pending.saturating_sub(n as u32);
                        return Ok(n);
                    }
                    self.pending = 0;
                }
                if self.closed {
                    return Ok(0);
                }
                Timer::after_millis(15).await;
            }
        }
    }

    impl embedded_io_async::Write for W61Socket<'_> {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, Self::Error> {
            if buf.is_empty() {
                return Ok(0);
            }
            let chunk = &buf[..buf.len().min(2048)];
            self.at
                .socket_send(self.id, chunk)
                .await
                .map_err(|_| embedded_io_async::ErrorKind::Other)?;
            Ok(chunk.len())
        }

        async fn flush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    async fn w61_wifi_up(at: &mut AtLink<bsp::W61Spi>) -> bool {
        matches!(
            at.command("AT+CWSTATE?\r\n", T_SYS).await,
            Ok(resp) if resp.windows(10).any(|w| w == b"+CWSTATE:2")
        )
    }

    #[embassy_executor::task]
    pub async fn w61_tls_task(
        mut spi: bsp::W61Spi,
        tx: Sender<'static, ThreadModeRawMutex, HsmEvent, 16>,
    ) {
        let mut ring = OfflineRing::<12>::new();
        let mut active = false;
        spi.reset_pulse().await;
        let mut at = AtLink::new(spi);

        loop {
            while !LINK_ONLINE.load(Ordering::Relaxed) {
                active = false;
                let start = match select(WIFI_GO.wait(), TELEM_CH.receive()).await {
                    Either::First(go) => go,
                    Either::Second(sample) => {
                        ring.push(sample);
                        false
                    }
                };
                if !start {
                    continue;
                }
                if !at.sync(10).await || at.reset().await.is_err() {
                    warn!("w61 sync/reset failed, retrying");
                    Timer::after_secs(2).await;
                    continue;
                }
                if let Err(e) = at.join(WIFI_SSID, WIFI_PASS).await {
                    warn!("w61 join failed {:?}, retrying", defmt::Debug2Format(&e));
                    Timer::after_secs(3).await;
                    continue;
                }
                if at.net_init().await.is_err() {
                    warn!("w61 net_init failed");
                    Timer::after_secs(2).await;
                    continue;
                }
                let ntp_cmd = alloc::format!("AT+CIPSNTPCFG=1,0,\"{NTP_HOST}\"\r\n");
                let _ = at.command(&ntp_cmd, T_NET).await;
                let _ = at.command("AT+CIPSNTPTIME?\r\n", T_SYS).await;
                LINK_ONLINE.store(true, Ordering::Relaxed);
                tx.send(HsmEvent::WifiUp).await;
            }

            if !active {
                match select(MQTT_GO.wait(), TELEM_CH.receive()).await {
                    Either::First(go) => active = go,
                    Either::Second(sample) => ring.push(sample),
                }
                continue;
            }

            if at
                .socket_connect(0, BROKER_HOST, BROKER_PORT, true, 30)
                .await
                .is_err()
            {
                warn!("w61 ssl connect failed");
                active = false;
                if w61_wifi_up(&mut at).await {
                    // Rule E2: WiFi link stays up; report MqttDown so NetworkHsm owns backoff.
                    tx.send(HsmEvent::MqttDown).await;
                } else {
                    LINK_ONLINE.store(false, Ordering::Relaxed);
                    tx.send(HsmEvent::WifiDown).await;
                }
                continue;
            }

            let sock = W61Socket::new(&mut at, 0);
            let established = drive_mqtt_transport(sock, &mut ring, &tx).await;
            let _ = at.socket_close(0).await;
            active = false;
            if !established {
                if w61_wifi_up(&mut at).await {
                    tx.send(HsmEvent::MqttDown).await;
                } else {
                    LINK_ONLINE.store(false, Ordering::Relaxed);
                    tx.send(HsmEvent::WifiDown).await;
                }
            }
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let hw = bsp::init();
    let ev_tx = EVENTS.sender();

    spawner.spawn(machine_task(EVENTS.receiver()).expect("spawn machine_task"));
    spawner.spawn(backoff_task(ev_tx).expect("spawn backoff_task"));
    spawner.spawn(sampler_task().expect("spawn sampler_task"));
    spawner.spawn(button_task(hw.button).expect("spawn button_task"));
    spawner.spawn(led_task(hw.led).expect("spawn led_task"));

    #[cfg(not(feature = "wifi"))]
    {
        spawner.spawn(usb_tls_bridge::usb_task(hw.usb_dev).expect("spawn usb_task"));
        spawner
            .spawn(usb_tls_bridge::cli_task(hw.cli_tx, hw.cli_rx, ev_tx).expect("spawn cli_task"));
        spawner.spawn(
            usb_tls_bridge::tls_mqtt_bridge_task(hw.net_tx, hw.net_rx, hw.rng, ev_tx)
                .expect("spawn tls_mqtt_bridge_task"),
        );
    }

    #[cfg(feature = "wifi")]
    {
        spawner.spawn(w61_tls_bridge::w61_tls_task(hw.w61, ev_tx).expect("spawn w61_tls_task"));
    }
}
