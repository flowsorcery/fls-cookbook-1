//! Chapter 18: Describing Machines — The SMC DSL, Compiler, and Diagrams — Nucleo-U545RE.
//!
//! Demonstrates:
//! - Recipe 18.1 & 18.3: Driving the `smc-statig` compiled `calculator.smc` HSM
//!   (20 states, 42 transitions, guards `key == minus`, `eval_ok`, `eval_fail`) via
//!   `HsmRuntime`, `HsmEvent::from_name`, `set_guard`, and `STATES`/`EVENTS` metadata
//! - Combining the Recipes: USB CDC-ACM CLI accepts both DSL event names
//!   (`DIGIT_1_9`, `OPER`, `DIGIT_0`, `EQUALS`, `C`, `CE`, `POINT`, `OFF`) and
//!   infix calculator expressions (`12+34=`, `7/0=`), streaming `[tap]` state paths
//! - Hardware user button `B1`: short press steps a demo calculation sequence;
//!   long hold (>= 1.5 s) injects divide-by-zero (`eval_fail`) into `on.error`
//!
//! Hardware pins, clocks, and USB CDC-ACM setup are isolated in `cookbook-boards` (`cookbook_boards::usb`).

#![no_std]
#![no_main]

use ch18_smc_dsl_actors::machine::{HsmEvent, HsmRuntime, EVENTS, GUARDS, STATES};
use cookbook_boards::usb as bsp;
use core::sync::atomic::{AtomicI32, AtomicU32, AtomicU8, Ordering};
use defmt::{info, warn};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_stm32 as _;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Ticker, Timer};
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx};
use embassy_usb::UsbDevice;
use panic_probe as _;
use static_cell::StaticCell;

#[derive(Clone, Copy)]
pub enum AppEvent {
    Dsl(HsmEvent),
    SetGuard { idx: usize, val: bool },
    Digit { val: u8 },
    Operator(u8),
    EqualsKey,
    DemoStep,
    FaultScenario,
}

#[derive(defmt::Format, Clone, Copy)]
pub enum LedCmd {
    Off,
    Solid,
    SlowBeat,
    BlinkFast,
}

#[derive(Clone, Copy)]
pub struct TapEntry {
    pub event: &'static str,
    pub path: &'static str,
    pub step: u32,
}

type EventTx = Sender<'static, ThreadModeRawMutex, AppEvent, 32>;
type EventRx = Receiver<'static, ThreadModeRawMutex, AppEvent, 32>;
type LedTx = Sender<'static, ThreadModeRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, ThreadModeRawMutex, LedCmd, 8>;
type TapTx = Sender<'static, ThreadModeRawMutex, TapEntry, 16>;
type TapRx = Receiver<'static, ThreadModeRawMutex, TapEntry, 16>;

// Rule M2/M5: ThreadModeRawMutex — all tasks share the single thread-mode executor (no ISR/multicore access).
static EVENTS_CELL: StaticCell<Channel<ThreadModeRawMutex, AppEvent, 32>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to led_worker.
static LED_CELL: StaticCell<Channel<ThreadModeRawMutex, LedCmd, 8>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to console_task tap.
static TAP_CELL: StaticCell<Channel<ThreadModeRawMutex, TapEntry, 16>> = StaticCell::new();

static LAST_RESULT: AtomicI32 = AtomicI32::new(0);
static LAST_STEP_COUNT: AtomicU32 = AtomicU32::new(0);
static LAST_STATE_IDX: AtomicU8 = AtomicU8::new(2);

struct CalcAlu {
    acc: i32,
    rhs: i32,
    op: Option<u8>,
    entering_rhs: bool,
    negative: bool,
}

impl CalcAlu {
    const fn new() -> Self {
        Self {
            acc: 0,
            rhs: 0,
            op: None,
            entering_rhs: false,
            negative: false,
        }
    }

    fn reset(&mut self) {
        self.acc = 0;
        self.rhs = 0;
        self.op = None;
        self.entering_rhs = false;
        self.negative = false;
    }

    fn push_digit(&mut self, d: u8) {
        let sign = if self.negative { -1 } else { 1 };
        if self.entering_rhs {
            self.rhs = self.rhs.saturating_mul(10).saturating_add(d as i32 * sign);
        } else {
            self.acc = self.acc.saturating_mul(10).saturating_add(d as i32 * sign);
        }
    }

    fn eval(&mut self) -> bool {
        let res = match self.op {
            Some(b'+') => Some(self.acc.saturating_add(self.rhs)),
            Some(b'-') => Some(self.acc.saturating_sub(self.rhs)),
            Some(b'*') => Some(self.acc.saturating_mul(self.rhs)),
            Some(b'/') => {
                if self.rhs == 0 {
                    None
                } else {
                    Some(self.acc / self.rhs)
                }
            }
            _ => Some(self.acc),
        };
        if let Some(val) = res {
            self.acc = val;
            self.rhs = 0;
            self.op = None;
            self.entering_rhs = false;
            self.negative = false;
            true
        } else {
            false
        }
    }
}

#[embassy_executor::task]
async fn startup_tour_task(events: EventTx) {
    Timer::after_millis(700).await;
    info!("[tour] running calculator DSL startup check: 6 * 7 = 42");
    let _ = events.send(AppEvent::Digit { val: 6 }).await;
    let _ = events.send(AppEvent::Operator(b'*')).await;
    let _ = events.send(AppEvent::Digit { val: 7 }).await;
    let _ = events.send(AppEvent::EqualsKey).await;
    Timer::after_millis(400).await;
    let _ = events.send(AppEvent::Dsl(HsmEvent::C)).await;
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
                let _ = events.send(AppEvent::FaultScenario).await;
                button.wait_for_rising_edge().await;
            }
            Either::Second(_) => {
                let _ = events.send(AppEvent::DemoStep).await;
            }
        }
    }
}

fn state_index_of(path: &str) -> u8 {
    STATES.iter().position(|&s| s == path).unwrap_or(0) as u8
}

#[embassy_executor::task]
async fn machine_task(events: EventRx, led: LedTx, tap: TapTx) {
    let mut rt = HsmRuntime::new(0);
    let mut alu = CalcAlu::new();
    let mut demo_idx: usize = 0;

    let init = rt.snapshot();
    let mut last_path = init.state_path;
    let (init_acts, init_n) = rt.drain_actions();
    for &action in init_acts[..init_n].iter().flatten() {
        let _ = action;
    }
    LAST_STATE_IDX.store(state_index_of(last_path), Ordering::Relaxed);
    let _ = led.try_send(LedCmd::Solid);
    info!(
        "[calc] initial state={} ({} states, {} events)",
        last_path,
        STATES.len(),
        EVENTS.len()
    );

    const DEMO_SEQ: [HsmEvent; 6] = [
        HsmEvent::Digit19,
        HsmEvent::Oper,
        HsmEvent::Digit19,
        HsmEvent::Equals,
        HsmEvent::C,
        HsmEvent::Off,
    ];

    loop {
        let ev = events.receive().await;
        let step_ev = match ev {
            AppEvent::Dsl(m_ev) => {
                if matches!(m_ev, HsmEvent::C | HsmEvent::Off) {
                    alu.reset();
                }
                m_ev
            }
            AppEvent::SetGuard { idx, val } => {
                if let Some(name) = GUARDS.get(idx) {
                    let _ = rt.set_guard(name, val);
                    info!("[calc] guard '{}' = {}", *name, val);
                }
                continue;
            }
            AppEvent::Digit { val } => {
                alu.push_digit(val);
                if val == 0 {
                    HsmEvent::Digit0
                } else {
                    HsmEvent::Digit19
                }
            }
            AppEvent::Operator(op) => {
                let is_minus = op == b'-';
                let _ = rt.set_guard("key == minus", is_minus);
                if matches!(
                    last_path,
                    "on.operand2" | "on.operand2.int2" | "on.operand2.zero2" | "on.operand2.frac2"
                ) {
                    let ok = alu.eval();
                    let _ = rt.set_guard("eval_ok", ok);
                    let _ = rt.set_guard("eval_fail", !ok);
                }
                if !(is_minus && (last_path == "on.ready.begin" || last_path == "on.opEntered")) {
                    alu.op = Some(op);
                    alu.entering_rhs = true;
                    alu.negative = false;
                } else {
                    alu.negative = true;
                }
                HsmEvent::Oper
            }
            AppEvent::EqualsKey => {
                let ok = alu.eval();
                let _ = rt.set_guard("eval_ok", ok);
                let _ = rt.set_guard("eval_fail", !ok);
                HsmEvent::Equals
            }
            AppEvent::DemoStep => {
                if last_path == "Shutdown" || last_path == "on.error" {
                    alu.reset();
                    demo_idx = 0;
                    HsmEvent::C
                } else {
                    let next = DEMO_SEQ[demo_idx % DEMO_SEQ.len()];
                    demo_idx = demo_idx.wrapping_add(1);
                    if matches!(next, HsmEvent::Oper) {
                        let _ = rt.set_guard("key == minus", false);
                    } else if matches!(next, HsmEvent::Equals) {
                        let _ = rt.set_guard("eval_ok", true);
                        let _ = rt.set_guard("eval_fail", false);
                    }
                    next
                }
            }
            AppEvent::FaultScenario => {
                warn!("[calc] fault scenario: 1 / 0 = -> eval_fail");
                alu.reset();
                let _ = rt.step_and_collect(HsmEvent::C);
                let _ = rt.step_and_collect(HsmEvent::Digit19);
                let _ = rt.set_guard("key == minus", false);
                let _ = rt.step_and_collect(HsmEvent::Oper);
                let _ = rt.step_and_collect(HsmEvent::Digit0);
                let _ = rt.set_guard("eval_ok", false);
                let _ = rt.set_guard("eval_fail", true);
                HsmEvent::Equals
            }
        };

        let (snap, acts, n, _, _) = rt.step_and_collect(step_ev);
        for &action in acts[..n].iter().flatten() {
            let _ = action;
        }
        LAST_RESULT.store(alu.acc, Ordering::Relaxed);
        LAST_STEP_COUNT.store(snap.step_count, Ordering::Relaxed);
        LAST_STATE_IDX.store(state_index_of(snap.state_path), Ordering::Relaxed);

        let _ = tap.try_send(TapEntry {
            event: step_ev.as_str(),
            path: snap.state_path,
            step: snap.step_count,
        });

        if snap.state_path != last_path {
            info!(
                "[calc] {} --({})--> {} (acc={}, step={})",
                last_path,
                step_ev.as_str(),
                snap.state_path,
                alu.acc,
                snap.step_count
            );
            last_path = snap.state_path;

            let cmd = if last_path == "Shutdown" {
                LedCmd::Off
            } else if last_path == "on.error" {
                LedCmd::BlinkFast
            } else if last_path.starts_with("on.ready") {
                LedCmd::Solid
            } else {
                LedCmd::SlowBeat
            };
            let _ = led.try_send(cmd);
        }
    }
}

#[embassy_executor::task]
async fn led_worker(cmds: LedRx, mut led: bsp::LedOutput) {
    let mut mode = LedCmd::Solid;
    let mut slow_ticker = Ticker::every(Duration::from_millis(600));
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
                Either::Second(next) => mode = next,
            },
            LedCmd::BlinkFast => match select(fast_ticker.next(), cmds.receive()).await {
                Either::First(_) => led.toggle(),
                Either::Second(next) => mode = next,
            },
        }
    }
}

#[embassy_executor::task]
async fn usb_task(mut dev: UsbDevice<'static, bsp::UsbDrv>) -> ! {
    dev.run().await
}

async fn write_bytes(tx: &mut CdcTx<'static, bsp::UsbDrv>, data: &[u8]) {
    for chunk in data.chunks(64) {
        if tx.write_packet(chunk).await.is_err() {
            return;
        }
    }
}

async fn write_i32(tx: &mut CdcTx<'static, bsp::UsbDrv>, val: i32) {
    let mut buf = [0u8; 16];
    let mut pos = 0usize;
    let mut mag = if val < 0 {
        buf[0] = b'-';
        pos = 1;
        val.unsigned_abs()
    } else {
        val as u32
    };
    let mut digits = [0u8; 12];
    let mut len = 0usize;
    if mag == 0 {
        digits[0] = b'0';
        len = 1;
    } else {
        while mag > 0 {
            digits[len] = b'0' + (mag % 10) as u8;
            mag /= 10;
            len += 1;
        }
    }
    while len > 0 {
        len -= 1;
        buf[pos] = digits[len];
        pos += 1;
    }
    write_bytes(tx, &buf[..pos]).await;
}

async fn dispatch_cli_command(cmd: &str, events: &EventTx, tx: &mut CdcTx<'static, bsp::UsbDrv>) {
    if cmd == "help" {
        write_bytes(
            tx,
            b"cmds: status | states | events | guard <eval_ok|eval_fail> <0|1> | fault | <DSL event> | <expr e.g. 12+34=>\r\n",
        )
        .await;
    } else if cmd == "status" {
        let idx = LAST_STATE_IDX.load(Ordering::Relaxed) as usize;
        let path = STATES.get(idx).copied().unwrap_or("unknown");
        write_bytes(tx, b"state=").await;
        write_bytes(tx, path.as_bytes()).await;
        write_bytes(tx, b" acc=").await;
        write_i32(tx, LAST_RESULT.load(Ordering::Relaxed)).await;
        write_bytes(tx, b" steps=").await;
        write_i32(tx, LAST_STEP_COUNT.load(Ordering::Relaxed) as i32).await;
        write_bytes(tx, b"\r\n").await;
    } else if cmd == "states" {
        for &s in STATES {
            write_bytes(tx, b"  ").await;
            write_bytes(tx, s.as_bytes()).await;
            write_bytes(tx, b"\r\n").await;
        }
    } else if cmd == "events" {
        for &e in EVENTS {
            write_bytes(tx, b"  ").await;
            write_bytes(tx, e.as_bytes()).await;
            write_bytes(tx, b"\r\n").await;
        }
    } else if cmd == "fault" {
        let _ = events.try_send(AppEvent::FaultScenario);
    } else if let Some(rest) = cmd.strip_prefix("guard ") {
        if let Some((name, val_s)) = rest.split_once(' ') {
            let val = val_s == "1" || val_s.eq_ignore_ascii_case("true");
            if let Some(idx) = GUARDS
                .iter()
                .position(|g| g.eq_ignore_ascii_case(name.trim()))
            {
                let _ = events.try_send(AppEvent::SetGuard { idx, val });
                write_bytes(tx, b"guard queued\r\n").await;
            } else {
                write_bytes(tx, b"unknown guard\r\n").await;
            }
        }
    } else if let Some(ev) = HsmEvent::from_name(cmd) {
        let _ = events.try_send(AppEvent::Dsl(ev));
    } else if !cmd.is_empty() {
        for &b in cmd.as_bytes() {
            match b {
                b'0' => {
                    let _ = events.send(AppEvent::Digit { val: 0 }).await;
                }
                b'1'..=b'9' => {
                    let _ = events.send(AppEvent::Digit { val: b - b'0' }).await;
                }
                b'.' => {
                    let _ = events.send(AppEvent::Dsl(HsmEvent::Point)).await;
                }
                b'+' | b'-' | b'*' | b'/' => {
                    let _ = events.send(AppEvent::Operator(b)).await;
                }
                b'=' => {
                    let _ = events.send(AppEvent::EqualsKey).await;
                }
                b'c' | b'C' => {
                    let _ = events.send(AppEvent::Dsl(HsmEvent::C)).await;
                }
                _ => {}
            }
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
        write_bytes(
            &mut tx,
            b"\r\nCh18 SMC DSL Calculator (help | status | states | events | 12+34=)\r\ncalc> ",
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
                                write_bytes(&mut tx, b"\r\n").await;
                                let cmd = core::str::from_utf8(&line[..len]).unwrap_or("").trim();
                                dispatch_cli_command(cmd, &events, &mut tx).await;
                                len = 0;
                                write_bytes(&mut tx, b"calc> ").await;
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
                    write_bytes(&mut tx, b"\r\n[tap #").await;
                    write_i32(&mut tx, entry.step as i32).await;
                    write_bytes(&mut tx, b"] ").await;
                    write_bytes(&mut tx, entry.event.as_bytes()).await;
                    write_bytes(&mut tx, b" -> ").await;
                    write_bytes(&mut tx, entry.path.as_bytes()).await;
                    write_bytes(&mut tx, b"\r\ncalc> ").await;
                }
            }
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let io = bsp::init();
    info!(
        "18-smc-dsl nucleo_u545 ready (calculator.smc: {} states)",
        STATES.len()
    );

    let events = EVENTS_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());
    let tap = TAP_CELL.init(Channel::new());

    spawner.spawn(startup_tour_task(events.sender()).expect("spawn startup_tour_task"));
    spawner.spawn(button_task(io.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(
        machine_task(events.receiver(), leds.sender(), tap.sender()).expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), io.led).expect("spawn led_worker"));
    spawner.spawn(usb_task(io.usb_dev).expect("spawn usb_task"));
    spawner.spawn(
        console_task(io.cdc_tx, io.cdc_rx, events.sender(), tap.receiver())
            .expect("spawn console_task"),
    );
}
