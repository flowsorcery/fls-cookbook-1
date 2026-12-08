//! Chapter 10: USB Consoles and Command Lines — Nucleo-U545RE.
//!
//! Demonstrates:
//! - USB CDC-ACM virtual COM port over STM32U5 `USB` peripheral (HSI48)
//! - Zero-heap interactive command line (`help`, `status`, `start`, `step_ok`/`ok`, `timeout`, `abort`, `uptime`, `reboot`)
//! - CLI as an event producer (`try_send` — lossy by policy) + lock-free `AtomicU8` status
//! - Event tap streaming machine transitions alongside the console prompt
//!
//! Hardware pins, clocks, and USB CDC-ACM setup are isolated in `cookbook-boards` (`cookbook_boards::usb`).

#![no_std]
#![no_main]

use ch10_usb_console_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::usb as bsp;
use core::sync::atomic::{AtomicU8, Ordering};
use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_stm32 as _;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Instant, Ticker, Timer};
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx};
use embassy_usb::UsbDevice;
use panic_probe as _;
use static_cell::StaticCell;

#[derive(Clone, Copy)]
enum AppEvent {
    Machine(HsmEvent),
    ButtonPressed,
}

#[derive(defmt::Format, Clone, Copy)]
enum DriverCmd {
    SendAt,
    SendAte0,
    SendCpin,
}

#[derive(defmt::Format, Clone, Copy)]
enum LedCmd {
    Off,
    Solid,
    BlinkSlow,
    BlinkFast,
}

#[derive(Clone, Copy)]
struct TapEntry {
    event: &'static str,
    leaf: &'static str,
}

type EventTx = Sender<'static, ThreadModeRawMutex, AppEvent, 16>;
type EventRx = Receiver<'static, ThreadModeRawMutex, AppEvent, 16>;
type DriverCmdTx = Sender<'static, ThreadModeRawMutex, DriverCmd, 8>;
type DriverCmdRx = Receiver<'static, ThreadModeRawMutex, DriverCmd, 8>;
type LedTx = Sender<'static, ThreadModeRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, ThreadModeRawMutex, LedCmd, 8>;
type TapTx = Sender<'static, ThreadModeRawMutex, TapEntry, 8>;
type TapRx = Receiver<'static, ThreadModeRawMutex, TapEntry, 8>;

// Rule M2/M5: ThreadModeRawMutex — all tasks share the single thread-mode executor (no ISR/multicore access).
static EVENTS_CELL: StaticCell<Channel<ThreadModeRawMutex, AppEvent, 16>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to driver worker.
static DRIVER_CMD_CELL: StaticCell<Channel<ThreadModeRawMutex, DriverCmd, 8>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to LED worker.
static LED_CELL: StaticCell<Channel<ThreadModeRawMutex, LedCmd, 8>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to console tap.
static TAP_CELL: StaticCell<Channel<ThreadModeRawMutex, TapEntry, 8>> = StaticCell::new();
static CURRENT_STATE: AtomicU8 = AtomicU8::new(0);

fn encode_state(leaf: &str) -> u8 {
    match leaf {
        "Idle" => 0,
        "SyncAt" => 1,
        "DisableEcho" => 2,
        "CheckSim" => 3,
        "Backoff" => 4,
        "Ready" => 5,
        "Failed" => 6,
        _ => 7,
    }
}

fn state_name(code: u8) -> &'static [u8] {
    match code {
        0 => b"Idle",
        1 => b"initializing.SyncAt",
        2 => b"initializing.DisableEcho",
        3 => b"initializing.CheckSim",
        4 => b"initializing.Backoff",
        5 => b"Ready",
        6 => b"Failed",
        _ => b"Unknown",
    }
}

struct LineBuf {
    buf: [u8; 64],
    len: usize,
}

impl LineBuf {
    const fn new() -> Self {
        Self {
            buf: [0; 64],
            len: 0,
        }
    }

    fn push(&mut self, b: u8) {
        if (b == 0x08 || b == 0x7f) && self.len > 0 {
            self.len -= 1;
        } else if (0x20..0x7f).contains(&b) && self.len < self.buf.len() {
            self.buf[self.len] = b;
            self.len += 1;
        }
    }

    fn take(&mut self) -> &[u8] {
        let n = self.len;
        self.len = 0;
        &self.buf[..n]
    }
}

async fn write_bytes(tx: &mut CdcTx<'static, bsp::UsbDrv>, mut data: &[u8]) {
    while !data.is_empty() {
        let chunk_len = data.len().min(64);
        if tx.write_packet(&data[..chunk_len]).await.is_err() {
            return;
        }
        data = &data[chunk_len..];
    }
}

async fn write_u64(tx: &mut CdcTx<'static, bsp::UsbDrv>, mut val: u64) {
    let mut digits = [0u8; 20];
    let mut count = 0;
    loop {
        digits[count] = b'0' + (val % 10) as u8;
        count += 1;
        val /= 10;
        if val == 0 {
            break;
        }
    }
    let mut out = [0u8; 20];
    for i in 0..count {
        out[i] = digits[count - 1 - i];
    }
    write_bytes(tx, &out[..count]).await;
}

async fn handle_command(cmd: &[u8], events: &EventTx, tx: &mut CdcTx<'static, bsp::UsbDrv>) {
    let trimmed = trim_ascii(cmd);
    if trimmed.is_empty() {
        return;
    }
    if trimmed == b"help" {
        write_bytes(
            tx,
            b"commands: help | status | start | step_ok (ok) | timeout | abort | uptime | reboot\r\n",
        )
        .await;
    } else if trimmed == b"status" {
        let code = CURRENT_STATE.load(Ordering::Relaxed);
        write_bytes(tx, b"state: ").await;
        write_bytes(tx, state_name(code)).await;
        write_bytes(tx, b"\r\n").await;
    } else if trimmed == b"uptime" {
        write_bytes(tx, b"uptime: ").await;
        write_u64(tx, Instant::now().as_secs()).await;
        write_bytes(tx, b" s\r\n").await;
    } else if trimmed == b"reboot" {
        write_bytes(tx, b"rebooting...\r\n").await;
        Timer::after(Duration::from_millis(50)).await;
        bsp::system_reset();
    } else if let Some(ev) = core::str::from_utf8(trimmed)
        .ok()
        .map(|s| {
            if s.eq_ignore_ascii_case("ok") {
                "step_ok"
            } else {
                s
            }
        })
        .and_then(HsmEvent::from_name)
        .filter(|ev| !matches!(ev, HsmEvent::__After | HsmEvent::__Step))
    {
        if events.try_send(AppEvent::Machine(ev)).is_ok() {
            write_bytes(tx, b"sent ").await;
        } else {
            write_bytes(tx, b"queue full; dropped ").await;
        }
        write_bytes(tx, ev.as_str().as_bytes()).await;
        write_bytes(tx, b"\r\n").await;
    } else {
        write_bytes(tx, b"unknown command (try 'help')\r\n").await;
    }
}

fn trim_ascii(mut s: &[u8]) -> &[u8] {
    while let Some(&first) = s.first() {
        if first == b' ' || first == b'\t' || first == b'\r' || first == b'\n' {
            s = &s[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = s.last() {
        if last == b' ' || last == b'\t' || last == b'\r' || last == b'\n' {
            s = &s[..s.len() - 1];
        } else {
            break;
        }
    }
    s
}

#[embassy_executor::task]
async fn usb_run_task(mut dev: UsbDevice<'static, bsp::UsbDrv>) {
    dev.run().await;
}

#[embassy_executor::task]
async fn console_task(
    mut cdc_tx: CdcTx<'static, bsp::UsbDrv>,
    mut cdc_rx: CdcRx<'static, bsp::UsbDrv>,
    events: EventTx,
    tap: TapRx,
) {
    let mut rx_buf = [0u8; 64];
    loop {
        cdc_rx.wait_connection().await;
        write_bytes(
            &mut cdc_tx,
            b"\r\nEmbedded Rust Cookbook Ch10 Console\r\nsensor> ",
        )
        .await;
        let mut line = LineBuf::new();

        loop {
            match select(cdc_rx.read_packet(&mut rx_buf), tap.receive()).await {
                Either::First(Ok(n)) => {
                    for &b in &rx_buf[..n] {
                        if b == b'\r' || b == b'\n' {
                            write_bytes(&mut cdc_tx, b"\r\n").await;
                            let mut copy = [0u8; 64];
                            let cmd = line.take();
                            let len = cmd.len();
                            copy[..len].copy_from_slice(cmd);
                            handle_command(&copy[..len], &events, &mut cdc_tx).await;
                            write_bytes(&mut cdc_tx, b"sensor> ").await;
                        } else if b == 0x08 || b == 0x7f {
                            line.push(b);
                            write_bytes(&mut cdc_tx, b"\x08 \x08").await;
                        } else {
                            line.push(b);
                            write_bytes(&mut cdc_tx, &[b]).await;
                        }
                    }
                }
                Either::First(Err(_)) => break,
                Either::Second(entry) => {
                    write_bytes(&mut cdc_tx, b"\r\n[tap] ").await;
                    write_bytes(&mut cdc_tx, entry.event.as_bytes()).await;
                    write_bytes(&mut cdc_tx, b" -> ").await;
                    write_bytes(&mut cdc_tx, entry.leaf.as_bytes()).await;
                    write_bytes(&mut cdc_tx, b"\r\nsensor> ").await;
                }
            }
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
        if button.is_low() {
            events.send(AppEvent::ButtonPressed).await;
        }
    }
}

/// The end of the chart's own wait, its one-second backoff. A wait is
/// measured from the moment the chart enters the state that has it.
struct Wait {
    path: &'static str,
    deadline: Option<Instant>,
}

impl Wait {
    fn new() -> Self {
        Self {
            path: "",
            deadline: None,
        }
    }

    /// Call after every step.
    fn follow(&mut self, path: &'static str, delay_us: Option<u64>) {
        if path != self.path {
            self.path = path;
            self.deadline = delay_us.map(|us| Instant::now() + Duration::from_micros(us));
        }
    }

    /// A producer's event, or `None` when the wait ends.
    async fn next(&mut self, events: &EventRx) -> Option<AppEvent> {
        let deadline = self.deadline;
        match deadline {
            Some(at) => match select(events.receive(), Timer::at(at)).await {
                Either::First(event) => Some(event),
                Either::Second(()) => {
                    self.deadline = None;
                    None
                }
            },
            None => Some(events.receive().await),
        }
    }
}

fn dispatch_action(action: &str, driver_cmd: &DriverCmdTx) {
    match action {
        "send_at" => {
            let _ = driver_cmd.try_send(DriverCmd::SendAt);
        }
        "send_ate0" => {
            let _ = driver_cmd.try_send(DriverCmd::SendAte0);
        }
        "send_cpin" => {
            let _ = driver_cmd.try_send(DriverCmd::SendCpin);
        }
        _ => {}
    }
}

fn apply_led(leaf: &str, led: &LedTx) {
    let cmd = match leaf {
        "Idle" => LedCmd::Off,
        "Ready" => LedCmd::Solid,
        "Failed" => LedCmd::BlinkSlow,
        _ => LedCmd::BlinkFast,
    };
    let _ = led.try_send(cmd);
}

#[embassy_executor::task]
async fn driver_task(cmds: DriverCmdRx) {
    loop {
        match cmds.receive().await {
            DriverCmd::SendAt => {
                info!("[driver] send_at (awaiting console step_ok/timeout)");
            }
            DriverCmd::SendAte0 => {
                info!("[driver] send_ate0 (awaiting console step_ok/timeout)");
            }
            DriverCmd::SendCpin => {
                info!("[driver] send_cpin (awaiting console step_ok/timeout)");
            }
        }
    }
}

#[embassy_executor::task]
async fn machine_task(events: EventRx, driver_cmd: DriverCmdTx, led: LedTx, tap: TapTx) {
    let mut rt = HsmRuntime::new(0);
    let mut attempts: i32 = 0;
    let mut wait = Wait::new();
    let initial = rt.snapshot();
    let mut last_leaf = initial.leaf_state;
    CURRENT_STATE.store(encode_state(last_leaf), Ordering::Relaxed);
    apply_led(last_leaf, &led);
    let (init_acts, n) = rt.drain_actions();
    for &action in init_acts[..n].iter().flatten() {
        dispatch_action(action, &driver_cmd);
    }
    wait.follow(initial.state_path, initial.active_delay_us);

    loop {
        let ev = match wait.next(&events).await {
            None => HsmEvent::__After,
            Some(AppEvent::Machine(ev)) => ev,
            Some(AppEvent::ButtonPressed) => HsmEvent::ButtonPressed,
        };

        let (snap, acts, n, _, _) = rt.step_and_collect(ev);
        wait.follow(snap.state_path, snap.active_delay_us);
        let _ = tap.try_send(TapEntry {
            event: ev.as_str(),
            leaf: snap.leaf_state,
        });

        if snap.leaf_state != last_leaf {
            info!("[machine] {} -> {}", last_leaf, snap.leaf_state);
            last_leaf = snap.leaf_state;
            CURRENT_STATE.store(encode_state(last_leaf), Ordering::Relaxed);
            apply_led(last_leaf, &led);
        }

        for &action in acts[..n].iter().flatten() {
            match action {
                "reset_attempts" => attempts = 0,
                "send_at" => attempts += 1,
                _ => {}
            }
            dispatch_action(action, &driver_cmd);
        }
        rt.set_slot("attempts", attempts).expect("attempts slot");
    }
}

#[embassy_executor::task]
async fn led_worker(cmds: LedRx, mut led: bsp::LedOutput) {
    let mut mode = LedCmd::Off;
    let mut slow_ticker = Ticker::every(Duration::from_millis(600));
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
            LedCmd::BlinkSlow => match select(slow_ticker.next(), cmds.receive()).await {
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
    info!("10-usb-console nucleo_u545 ready");

    let events = EVENTS_CELL.init(Channel::new());
    let driver_cmd = DRIVER_CMD_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());
    let tap = TAP_CELL.init(Channel::new());

    spawner.spawn(usb_run_task(io.usb_dev).expect("spawn usb_run_task"));
    spawner.spawn(
        console_task(io.cdc_tx, io.cdc_rx, events.sender(), tap.receiver())
            .expect("spawn console_task"),
    );
    spawner.spawn(button_task(io.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(driver_task(driver_cmd.receiver()).expect("spawn driver_task"));
    spawner.spawn(
        machine_task(
            events.receiver(),
            driver_cmd.sender(),
            leds.sender(),
            tap.sender(),
        )
        .expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), io.led).expect("spawn led_worker"));
}
