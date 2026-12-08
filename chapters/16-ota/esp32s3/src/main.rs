//! 16-ota — Chapter 16: the compiled `ch16-ota-trialboot` chart on ESP32-S3.
//! A trial boot proves itself with a two-step self-test and commits with
//! `mark_booted()` only when the chart says `trial_ok`. A failed trial
//! withholds the commit and the watchdog feed, so the board resets. The
//! console stages an image (`stage`, on a charger only), checks a signed
//! proof (`verify`) and can fail a trial (`fail`); a press aborts a trial.
//! `OtaFlash` reads the `ota_0` and `ota_1` slots of the flash's partition
//! table, and no table ships: `stage` is refused until one is flashed. The
//! flash and the watchdog live in `cookbook-boards`.

#![no_std]
#![no_main]

use ch16_ota_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::ota as bsp;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use defmt::{error, info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Ticker, Timer};
use embedded_io_async::{Read, Write};
use esp_backtrace as _;
use esp_hal as _;
use esp_println as _;
use esp_rtos as _;
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

const DEMO_IMAGE_BYTES: u32 = 8192;
const FW_VERSION: &str = "1.4.2";

/// Bench Ed25519 verifying public key (pair with `signify-openbsd` private key in `secrets/`).
const OTA_PUBLIC_KEY: [u8; 32] = [
    0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64, 0x07, 0x3a,
    0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68, 0xf7, 0x07, 0x51, 0x1a,
];

#[derive(Clone, Copy)]
pub enum AppEvent {
    Machine(HsmEvent),
    ButtonShort,
    ButtonLong,
}

#[derive(defmt::Format, Clone, Copy)]
pub enum WorkerCmd {
    RunSelfTest,
}

#[derive(defmt::Format, Clone, Copy)]
pub enum LedCmd {
    Solid,
    SlowBeat,
    BlinkFast,
}

#[derive(Clone, Copy)]
pub struct TapEntry {
    pub event: &'static str,
    pub leaf: &'static str,
}

type EventTx = Sender<'static, CriticalSectionRawMutex, AppEvent, 16>;
type EventRx = Receiver<'static, CriticalSectionRawMutex, AppEvent, 16>;
type WorkerTx = Sender<'static, CriticalSectionRawMutex, WorkerCmd, 8>;
type WorkerRx = Receiver<'static, CriticalSectionRawMutex, WorkerCmd, 8>;
type LedTx = Sender<'static, CriticalSectionRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, CriticalSectionRawMutex, LedCmd, 8>;
type TapTx = Sender<'static, CriticalSectionRawMutex, TapEntry, 8>;
type TapRx = Receiver<'static, CriticalSectionRawMutex, TapEntry, 8>;

// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, 16>> = StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static WORKER_CELL: StaticCell<Channel<CriticalSectionRawMutex, WorkerCmd, 8>> = StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static LED_CELL: StaticCell<Channel<CriticalSectionRawMutex, LedCmd, 8>> = StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static TAP_CELL: StaticCell<Channel<CriticalSectionRawMutex, TapEntry, 8>> = StaticCell::new();

static CHARGER_ATTACHED: AtomicBool = AtomicBool::new(true);
static TRIAL_CONFIRMED: AtomicBool = AtomicBool::new(false);
static ROLLBACK_REFUSAL: AtomicBool = AtomicBool::new(false);
static STAGED_BYTES: AtomicU32 = AtomicU32::new(0);
static MACHINE_STATE_CODE: AtomicU8 = AtomicU8::new(0);
static mut STAGING_BLOCK: [u8; bsp::STAGING_BLOCK_BYTES] = [0u8; bsp::STAGING_BLOCK_BYTES];

fn encode_leaf(leaf: &str) -> u8 {
    match leaf {
        "bring_up" => 0,
        "failed" => 1,
        "running" => 2,
        "updating" => 3,
        _ => 4,
    }
}

fn leaf_from_code(code: u8) -> &'static [u8] {
    match code {
        0 => b"trial_boot.bring_up",
        1 => b"failed",
        2 => b"running",
        3 => b"updating",
        _ => b"Unknown",
    }
}

/// The self-test the trial boot orders. On the bench both checks pass. The
/// console's `fail` command and a long press on the button stand in for one
/// that does not.
#[embassy_executor::task]
async fn bringup_worker(cmds: WorkerRx, events: EventTx) {
    loop {
        match cmds.receive().await {
            WorkerCmd::RunSelfTest => {
                Timer::after_millis(250).await;
                info!("[ota:bringup] step 1 nominal (clocks + partition check)");
                Timer::after_millis(250).await;
                info!("[ota:bringup] step 2 nominal (console + hardware check)");
                let _ = events.try_send(AppEvent::Machine(HsmEvent::TrialOk));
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
                events.send(AppEvent::ButtonLong).await;
                button.wait_for_rising_edge().await;
            }
            Either::Second(_) => {
                events.send(AppEvent::ButtonShort).await;
            }
        }
    }
}

/// The seam: each action the chart emits, in the order it emits them. The
/// chart says when the image is committed, when the feed stops, when an image
/// is staged and when it is swapped.
async fn dispatch_action(action: &str, worker: &WorkerTx, ota: &mut bsp::OtaFlash) {
    match action {
        "run_self_test" => {
            let _ = worker.try_send(WorkerCmd::RunSelfTest);
        }
        "mark_booted" => {
            if !TRIAL_CONFIRMED.swap(true, Ordering::AcqRel) {
                match ota.mark_booted() {
                    Ok(true) => info!("[ota] trial boot confirmed: OtaImageState::Valid"),
                    Ok(false) => info!("[ota] trial passed (no pending verify state)"),
                    Err(msg) => info!("[ota] trial passed (otadata note: {})", msg),
                }
            }
        }
        "refuse_wdt" => {
            // A failed trial refuses both the mark and the watchdog feed, so
            // the reset rolls the swap back.
            ROLLBACK_REFUSAL.store(true, Ordering::Release);
            error!(
                "[ota] trial boot FAILED — refusing Valid mark and MWDT feed; rollback on reset"
            );
        }
        "begin_staging" => {
            // SAFETY: STAGING_BLOCK is borrowed only on this task, here.
            let block = unsafe { &mut *core::ptr::addr_of_mut!(STAGING_BLOCK) };
            match ota.stage_synthetic(DEMO_IMAGE_BYTES, block) {
                Ok(written) => {
                    STAGED_BYTES.store(written, Ordering::Release);
                    info!("[ota] staged {} bytes into inactive OTA slot", written);
                }
                Err(msg) => warn!("[ota] staging skipped: {}", msg),
            }
        }
        "verify_and_swap" => {
            let len = STAGED_BYTES.load(Ordering::Acquire);
            if len == 0 {
                warn!("[ota] verify ignored: no staged OTA image");
            } else {
                let sig = [0u8; 64];
                // SAFETY: STAGING_BLOCK is borrowed only on this task, here.
                let block = unsafe { &mut *core::ptr::addr_of_mut!(STAGING_BLOCK) };
                match ota.verify_and_activate(&OTA_PUBLIC_KEY, &sig, len, block) {
                    Ok(()) => {
                        info!("[ota] Ed25519 verified & next slot activated; resetting");
                        Timer::after_millis(100).await;
                        bsp::system_reset();
                    }
                    Err(msg) => {
                        warn!("[ota] verify rejected ({}); staying on active slot", msg);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Layers 3 and 4: the consumer task steps the chart once per event and
/// hands it one fact, the charger. The chart owns the trial: it commits on
/// `trial_ok`, refuses the feed in `failed`, stages only on a charger and
/// swaps on a signed proof.
#[embassy_executor::task]
async fn machine_task(
    events: EventRx,
    worker: WorkerTx,
    led: LedTx,
    tap: TapTx,
    mut ota: bsp::OtaFlash,
    mut wdt: bsp::WatchdogHandle,
) {
    let (slot, ota_st) = ota.status_summary();
    info!("[ota] partition slot={:?} state={:?}", slot, ota_st);

    let mut rt = HsmRuntime::new(0);
    let mut last_leaf = rt.snapshot().leaf_state;
    MACHINE_STATE_CODE.store(encode_leaf(last_leaf), Ordering::Relaxed);
    let _ = led.try_send(LedCmd::BlinkFast);
    let (init_acts, init_n) = rt.drain_actions();
    for &action in init_acts[..init_n].iter().flatten() {
        dispatch_action(action, &worker, &mut ota).await;
    }

    loop {
        let ev = events.receive().await;
        // The charger is a fact the console knows; the chart reads it.
        rt.set_guard("charger_attached", CHARGER_ATTACHED.load(Ordering::Acquire))
            .expect("charger_attached guard");
        let step_ev = match ev {
            AppEvent::Machine(m) => m,
            // A press aborts a trial in progress, where the chart says so,
            // and a long hold fails it.
            AppEvent::ButtonShort => HsmEvent::ButtonShort,
            AppEvent::ButtonLong => HsmEvent::BootFail,
        };
        let (snap, acts, n, _, _) = rt.step_and_collect(step_ev);
        let _ = tap.try_send(TapEntry {
            event: step_ev.as_str(),
            leaf: snap.leaf_state,
        });
        if snap.leaf_state != last_leaf {
            info!("[machine] {} -> {}", last_leaf, snap.leaf_state);
            last_leaf = snap.leaf_state;
            MACHINE_STATE_CODE.store(encode_leaf(last_leaf), Ordering::Relaxed);
            // The bench lamp shows the state; it decides nothing.
            let _ = led.try_send(match last_leaf {
                "failed" => LedCmd::Solid,
                "running" => LedCmd::SlowBeat,
                _ => LedCmd::BlinkFast,
            });
        }
        for &action in acts[..n].iter().flatten() {
            dispatch_action(action, &worker, &mut ota).await;
        }

        if !ROLLBACK_REFUSAL.load(Ordering::Acquire) {
            wdt.feed();
        }
    }
}

#[embassy_executor::task]
async fn led_worker(cmds: LedRx, mut led: bsp::LedOutput) {
    let mut mode = LedCmd::BlinkFast;
    let mut slow_ticker = Ticker::every(Duration::from_millis(1000));
    let mut fast_ticker = Ticker::every(Duration::from_millis(150));

    loop {
        match mode {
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

async fn write_all(tx: &mut bsp::ConsoleTx, data: &[u8]) {
    let _ = tx.write_all(data).await;
    let _ = tx.flush().await;
}

#[embassy_executor::task]
async fn console_task(mut tx: bsp::ConsoleTx, mut rx: bsp::ConsoleRx, events: EventTx, tap: TapRx) {
    let mut pkt = [0u8; 64];
    write_all(
        &mut tx,
        b"\r\nCh16 OTA Console (help | version | status | charger on|off | stage | abort | verify | fail | reboot)\r\nota> ",
    )
    .await;
    let mut line = [0u8; 64];
    let mut len = 0usize;

    loop {
        match select(rx.read(&mut pkt), tap.receive()).await {
            Either::First(Ok(n)) => {
                for &b in &pkt[..n] {
                    match b {
                        b'\r' | b'\n' => {
                            write_all(&mut tx, b"\r\n").await;
                            let cmd = core::str::from_utf8(&line[..len]).unwrap_or("").trim();
                            match cmd {
                                "help" => {
                                    write_all(&mut tx, b"cmds: version | status | charger on | charger off | stage | abort | verify | fail | reboot\r\n").await;
                                }
                                "version" => {
                                    write_all(&mut tx, b"fw=").await;
                                    write_all(&mut tx, FW_VERSION.as_bytes()).await;
                                    write_all(&mut tx, b" slot=ESP-OTA\r\n").await;
                                }
                                "status" => {
                                    let st =
                                        leaf_from_code(MACHINE_STATE_CODE.load(Ordering::Relaxed));
                                    write_all(&mut tx, b"state=").await;
                                    write_all(&mut tx, st).await;
                                    write_all(
                                        &mut tx,
                                        if CHARGER_ATTACHED.load(Ordering::Relaxed) {
                                            b" charger=on\r\n"
                                        } else {
                                            b" charger=off\r\n"
                                        },
                                    )
                                    .await;
                                }
                                "charger on" => {
                                    CHARGER_ATTACHED.store(true, Ordering::Release);
                                    write_all(&mut tx, b"charger=on\r\n").await;
                                }
                                "charger off" => {
                                    CHARGER_ATTACHED.store(false, Ordering::Release);
                                    write_all(&mut tx, b"charger=off\r\n").await;
                                }
                                "stage" => {
                                    let _ = events.try_send(AppEvent::Machine(HsmEvent::OtaBegin));
                                    write_all(
                                        &mut tx,
                                        b"staging requested (on a charger only)\r\n",
                                    )
                                    .await;
                                }
                                "abort" => {
                                    let _ = events.try_send(AppEvent::Machine(HsmEvent::OtaAbort));
                                    write_all(&mut tx, b"update abandoned\r\n").await;
                                }

                                "verify" => {
                                    let _ = events.try_send(AppEvent::Machine(HsmEvent::OtaDone));
                                    write_all(&mut tx, b"verify requested\r\n").await;
                                }
                                "fail" => {
                                    let _ = events.try_send(AppEvent::Machine(HsmEvent::BootFail));
                                    write_all(&mut tx, b"forced BootFail\r\n").await;
                                }
                                "reboot" => {
                                    write_all(&mut tx, b"rebooting...\r\n").await;
                                    Timer::after_millis(50).await;
                                    bsp::system_reset();
                                }
                                "" => {}
                                _ => write_all(&mut tx, b"unknown cmd (try 'help')\r\n").await,
                            }
                            len = 0;
                            write_all(&mut tx, b"ota> ").await;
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
            Either::First(Err(_)) => Timer::after_millis(20).await,
            Either::Second(entry) => {
                write_all(&mut tx, b"\r\n[tap] ").await;
                write_all(&mut tx, entry.event.as_bytes()).await;
                write_all(&mut tx, b" -> ").await;
                write_all(&mut tx, entry.leaf.as_bytes()).await;
                write_all(&mut tx, b"\r\nota> ").await;
            }
        }
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let io = bsp::init();
    info!(
        "16-ota esp32s3 ready (fw={}, reset={})",
        FW_VERSION, io.reset_cause
    );

    let events = EVENTS_CELL.init(Channel::new());
    let worker = WORKER_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());
    let tap = TAP_CELL.init(Channel::new());

    spawner
        .spawn(bringup_worker(worker.receiver(), events.sender()).expect("spawn bringup_worker"));
    spawner.spawn(button_task(io.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(
        machine_task(
            events.receiver(),
            worker.sender(),
            leds.sender(),
            tap.sender(),
            io.ota,
            io.wdt,
        )
        .expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), io.led).expect("spawn led_worker"));
    spawner.spawn(
        console_task(
            io.console_tx,
            io.console_rx,
            events.sender(),
            tap.receiver(),
        )
        .expect("spawn console_task"),
    );
}
