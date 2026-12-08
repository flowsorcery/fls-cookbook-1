//! 17-profiling — Chapter 17: measuring the dispatch of the compiled
//! `ch16-ota-trialboot` chart on Nucleo-U545RE. A fast producer on the
//! interrupt executor posts an event every 10 ms, and a trace pin marks each
//! tier. The consumer drives the chart with a fixed script, one chart event a
//! second, and keeps the worst dispatch time, the queue's high-water mark and
//! the count of dropped events. The console's `starve` stalls the consumer by
//! 20 ms on each event, and `stats` prints the counters.
//!
//! Hardware pins, clocks, `TIM7` priority, and USB CDC-ACM setup are isolated in
//! `cookbook-boards` (`cookbook_boards::trace`).
//!
//! Priority Table (Cortex-M33, 4-bit NVIC P0..P15):
//! | Tier            | Priority | Owner                             |
//! |-----------------|----------|-----------------------------------|
//! | Hardware IRQs   | P2       | EXTI13, USB, time driver          |
//! | InterruptExec   | P5       | `TIM7` -> `fast_producer` (10 ms) |
//! | Thread executor | P15      | `machine_task`, `console`, `led`  |

#![no_std]
#![no_main]

use ch17_profiling_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::trace as bsp;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use defmt::{info, warn};
use defmt_rtt as _;
use embassy_executor::{InterruptExecutor, Spawner};
use embassy_futures::select::{select, Either};
use embassy_stm32::interrupt;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, ThreadModeRawMutex};
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Instant, Ticker, Timer};
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx};
use embassy_usb::UsbDevice;
use panic_probe as _;
use static_cell::StaticCell;

static EXECUTOR_HIGH: InterruptExecutor = InterruptExecutor::new();

#[cortex_m_rt::interrupt]
// SAFETY: Hardware interrupt vector for TIM7; exclusively dispatches EXECUTOR_HIGH.
unsafe fn TIM7() {
    // SAFETY: EXECUTOR_HIGH is started for TIM7 in main and only polled from this ISR.
    unsafe { EXECUTOR_HIGH.on_interrupt() }
}

/// RAII scope guard driving a logic-analyzer pin HIGH for the guard's lifetime (Recipe 17.1).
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
    FastTick(u32),
    Machine(HsmEvent),
    ToggleStarve,
    ResetCounters,
}

#[derive(defmt::Format, Clone, Copy)]
pub enum LedCmd {
    SlowBeat,
    BlinkFast,
}

const QUEUE_CAP: usize = 32;
type EventTx = Sender<'static, CriticalSectionRawMutex, AppEvent, QUEUE_CAP>;
type EventRx = Receiver<'static, CriticalSectionRawMutex, AppEvent, QUEUE_CAP>;
type LedTx = Sender<'static, ThreadModeRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, ThreadModeRawMutex, LedCmd, 8>;

// Rule M3/M5: CriticalSectionRawMutex — crossed by fast_producer_task on TIM7 @ P5 InterruptExecutor.
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, QUEUE_CAP>> =
    StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — machine_task and led_worker share the thread-mode executor.
static LED_CELL: StaticCell<Channel<ThreadModeRawMutex, LedCmd, 8>> = StaticCell::new();

static EVENTS_DROPPED: AtomicU32 = AtomicU32::new(0);
static QUEUE_HIGH_WATER: AtomicU32 = AtomicU32::new(0);
static WCET_US: AtomicU32 = AtomicU32::new(0);
static DISPATCH_COUNT: AtomicU32 = AtomicU32::new(0);
static STARVE_MODE: AtomicBool = AtomicBool::new(false);
static STATE_CODE: AtomicU8 = AtomicU8::new(0);

fn post(events: &EventTx, ev: AppEvent) {
    if events.try_send(ev).is_err() {
        EVENTS_DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

fn encode_leaf(leaf: &str) -> u8 {
    match leaf {
        "bring_up" => 0,
        "failed" => 1,
        "running" => 2,
        "updating" => 3,
        _ => 4,
    }
}

fn state_name(code: u8) -> &'static [u8] {
    match code {
        0 => b"trial_boot.bring_up",
        1 => b"failed",
        2 => b"running",
        3 => b"updating",
        _ => b"Unknown",
    }
}

/// Fast tier running on TIM7 @ P5; pulses D1 while active (Recipe 17.1).
#[embassy_executor::task]
async fn fast_producer_task(mut d1: bsp::TracePin, events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_millis(10));
    let mut seq: u32 = 0;

    loop {
        ticker.next().await;
        let _d1 = PinScope::new(&mut d1);
        seq = seq.wrapping_add(1);
        post(&events, AppEvent::FastTick(seq));
    }
}

/// Button producer mirroring raw switch bounce on D0 before settling (Recipe 17.1 mini-exercise).
#[embassy_executor::task]
async fn button_task(mut button: bsp::ButtonInput, mut d0: bsp::TracePin, events: EventTx) {
    loop {
        button.wait_for_any_edge().await;
        d0.toggle();
        loop {
            let quiet = Timer::after(Duration::from_millis(20));
            match select(quiet, button.wait_for_any_edge()).await {
                Either::First(_) => break,
                Either::Second(_) => {
                    d0.toggle();
                }
            }
        }
        if button.is_low() {
            post(&events, AppEvent::ToggleStarve);
        }
    }
}

#[embassy_executor::task]
async fn machine_task(events: EventRx, led: LedTx, mut d2: bsp::TracePin, mut d3: bsp::TracePin) {
    let mut rt = HsmRuntime::new(0);
    // The bench default: a charger is attached, so `ota_begin` is taken.
    rt.set_guard("charger_attached", true)
        .expect("charger_attached guard");
    let mut last_leaf = rt.snapshot().leaf_state;
    // This crate measures the dispatch and has no hardware to command, so the
    // chart's actions are dropped.
    let (init_acts, init_n) = rt.drain_actions();
    for &action in init_acts[..init_n].iter().flatten() {
        let _ = action;
    }
    STATE_CODE.store(encode_leaf(last_leaf), Ordering::Relaxed);
    let mut fast_ticks: u32 = 0;
    let mut report_ticker = Ticker::every(Duration::from_secs(5));
    let _ = led.try_send(LedCmd::SlowBeat);

    loop {
        match select(events.receive(), report_ticker.next()).await {
            Either::First(ev) => {
                let depth = events.len() as u32 + 1;
                QUEUE_HIGH_WATER.fetch_max(depth, Ordering::Relaxed);

                let _d2 = PinScope::new(&mut d2);
                let t0 = Instant::now();

                if STARVE_MODE.load(Ordering::Relaxed) {
                    // Deliberate 20 ms handler stall (Recipe 17.2 `starved/` demo).
                    while t0.elapsed() < Duration::from_millis(20) {}
                }

                let hsm_ev = match ev {
                    // A fixed script, one chart event a second and whatever
                    // the state: the chart takes what it uses and ignores the
                    // rest, and every dispatch is measured the same way.
                    AppEvent::FastTick(_) => {
                        fast_ticks = fast_ticks.wrapping_add(1);
                        if fast_ticks % 100 == 0 {
                            Some(match (fast_ticks / 100) % 5 {
                                1 => HsmEvent::TrialOk,
                                2 => HsmEvent::OtaBegin,
                                3 => HsmEvent::OtaAbort,
                                4 => HsmEvent::OtaBegin,
                                _ => HsmEvent::OtaDone,
                            })
                        } else {
                            None
                        }
                    }
                    AppEvent::Machine(m) => Some(m),
                    AppEvent::ToggleStarve => {
                        let next = !STARVE_MODE.load(Ordering::Relaxed);
                        STARVE_MODE.store(next, Ordering::Relaxed);
                        warn!("[prof] starve_mode = {}", next);
                        let _ = led.try_send(if next {
                            LedCmd::BlinkFast
                        } else {
                            LedCmd::SlowBeat
                        });
                        None
                    }
                    AppEvent::ResetCounters => {
                        EVENTS_DROPPED.store(0, Ordering::Relaxed);
                        QUEUE_HIGH_WATER.store(0, Ordering::Relaxed);
                        WCET_US.store(0, Ordering::Relaxed);
                        DISPATCH_COUNT.store(0, Ordering::Relaxed);
                        None
                    }
                };

                if let Some(step_ev) = hsm_ev {
                    let (snap, acts, n, _, _) = rt.step_and_collect(step_ev);
                    for &action in acts[..n].iter().flatten() {
                        let _ = action;
                    }
                    if snap.leaf_state != last_leaf {
                        info!("[machine] {} -> {}", last_leaf, snap.leaf_state);
                        last_leaf = snap.leaf_state;
                        STATE_CODE.store(encode_leaf(last_leaf), Ordering::Relaxed);
                    }
                }

                let elapsed_us = t0.elapsed().as_micros() as u32;
                WCET_US.fetch_max(elapsed_us, Ordering::Relaxed);
                DISPATCH_COUNT.fetch_add(1, Ordering::Relaxed);
            }
            Either::Second(()) => {
                let _d3 = PinScope::new(&mut d3);
                let dropped = EVENTS_DROPPED.swap(0, Ordering::Relaxed);
                let hwm = QUEUE_HIGH_WATER.swap(0, Ordering::Relaxed);
                let wcet = WCET_US.swap(0, Ordering::Relaxed);
                let dispatches = DISPATCH_COUNT.swap(0, Ordering::Relaxed);
                info!(
                    "[stats] state={} dispatches={} wcet_us={} high_water={}/{} dropped={} starve={}",
                    last_leaf,
                    dispatches,
                    wcet,
                    hwm,
                    QUEUE_CAP,
                    dropped,
                    STARVE_MODE.load(Ordering::Relaxed)
                );
            }
        }
    }
}

#[embassy_executor::task]
async fn led_worker(cmds: LedRx, mut led: bsp::LedOutput) {
    let mut mode = LedCmd::SlowBeat;
    let mut slow_ticker = Ticker::every(Duration::from_millis(800));
    let mut fast_ticker = Ticker::every(Duration::from_millis(120));

    loop {
        match mode {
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

/// Recipe 17.3: pass buffer slices by reference (`&[u8]`) across `.await` rather than by value.
async fn write_ref(tx: &mut CdcTx<'static, bsp::UsbDrv>, data: &[u8]) {
    for chunk in data.chunks(64) {
        if tx.write_packet(chunk).await.is_err() {
            return;
        }
    }
}

fn push_u32(out: &mut [u8], pos: &mut usize, mut val: u32) {
    let mut digits = [0u8; 10];
    let mut len = 0usize;
    if val == 0 {
        digits[0] = b'0';
        len = 1;
    } else {
        while val > 0 {
            digits[len] = b'0' + (val % 10) as u8;
            val /= 10;
            len += 1;
        }
    }
    while len > 0 {
        len -= 1;
        if *pos < out.len() {
            out[*pos] = digits[len];
            *pos += 1;
        }
    }
}

fn push_str(out: &mut [u8], pos: &mut usize, s: &[u8]) {
    let n = s.len().min(out.len().saturating_sub(*pos));
    out[*pos..*pos + n].copy_from_slice(&s[..n]);
    *pos += n;
}

#[embassy_executor::task]
async fn console_task(
    mut tx: CdcTx<'static, bsp::UsbDrv>,
    mut rx: CdcRx<'static, bsp::UsbDrv>,
    events: EventTx,
) {
    let mut pkt = [0u8; 64];
    let mut stats_buf = [0u8; 128];
    loop {
        tx.wait_connection().await;
        write_ref(
            &mut tx,
            b"\r\nCh17 Profiling Console (help | stats | starve | normal | reset)\r\nprof> ",
        )
        .await;
        let mut line = [0u8; 64];
        let mut len = 0usize;

        'session: loop {
            match rx.read_packet(&mut pkt).await {
                Ok(n) => {
                    for &b in &pkt[..n] {
                        match b {
                            b'\r' | b'\n' => {
                                write_ref(&mut tx, b"\r\n").await;
                                let cmd = core::str::from_utf8(&line[..len]).unwrap_or("").trim();
                                match cmd {
                                    "help" => {
                                        write_ref(
                                            &mut tx,
                                            b"cmds: stats | starve | normal | reset\r\n",
                                        )
                                        .await;
                                    }
                                    "stats" => {
                                        let mut p = 0usize;
                                        push_str(&mut stats_buf, &mut p, b"state=");
                                        push_str(
                                            &mut stats_buf,
                                            &mut p,
                                            state_name(STATE_CODE.load(Ordering::Relaxed)),
                                        );
                                        push_str(&mut stats_buf, &mut p, b" wcet_us=");
                                        push_u32(
                                            &mut stats_buf,
                                            &mut p,
                                            WCET_US.load(Ordering::Relaxed),
                                        );
                                        push_str(&mut stats_buf, &mut p, b" hwm=");
                                        push_u32(
                                            &mut stats_buf,
                                            &mut p,
                                            QUEUE_HIGH_WATER.load(Ordering::Relaxed),
                                        );
                                        push_str(&mut stats_buf, &mut p, b" dropped=");
                                        push_u32(
                                            &mut stats_buf,
                                            &mut p,
                                            EVENTS_DROPPED.load(Ordering::Relaxed),
                                        );
                                        push_str(&mut stats_buf, &mut p, b"\r\n");
                                        write_ref(&mut tx, &stats_buf[..p]).await;
                                    }
                                    "starve" => {
                                        STARVE_MODE.store(true, Ordering::Relaxed);
                                        write_ref(
                                            &mut tx,
                                            b"starve_mode=true (20ms stall active)\r\n",
                                        )
                                        .await;
                                    }
                                    "normal" => {
                                        STARVE_MODE.store(false, Ordering::Relaxed);
                                        write_ref(&mut tx, b"starve_mode=false\r\n").await;
                                    }
                                    "reset" => {
                                        post(&events, AppEvent::ResetCounters);
                                        write_ref(&mut tx, b"counters cleared\r\n").await;
                                    }
                                    "" => {}
                                    _ => write_ref(&mut tx, b"unknown cmd (try 'help')\r\n").await,
                                }
                                len = 0;
                                write_ref(&mut tx, b"prof> ").await;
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
                Err(_) => break 'session,
            }
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let io = bsp::init();
    info!("17-profiling nucleo_u545 ready (D0=isr D1=fast D2=machine D3=telemetry)");

    let events = EVENTS_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());

    let spawner_high = EXECUTOR_HIGH.start(interrupt::TIM7);
    spawner_high.spawn(
        fast_producer_task(io.trace.d1_fast, events.sender()).expect("spawn fast_producer_task"),
    );

    spawner.spawn(
        button_task(io.button, io.trace.d0_isr, events.sender()).expect("spawn button_task"),
    );
    spawner.spawn(
        machine_task(
            events.receiver(),
            leds.sender(),
            io.trace.d2_machine,
            io.trace.d3_telemetry,
        )
        .expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), io.led).expect("spawn led_worker"));
    spawner.spawn(usb_task(io.usb_dev).expect("spawn usb_task"));
    spawner.spawn(console_task(io.cdc_tx, io.cdc_rx, events.sender()).expect("spawn console_task"));
}
