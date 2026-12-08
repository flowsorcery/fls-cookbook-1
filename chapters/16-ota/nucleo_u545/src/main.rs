//! 16-ota — Chapter 16: the compiled `ch16-ota-trialboot` chart on
//! Nucleo-U545RE. A trial boot proves itself with a two-step self-test and
//! commits with `mark_booted()` only when the chart says `trial_ok` and a
//! swap is pending. A failed trial withholds the commit and the watchdog
//! feed, so the board resets; a bootloader in flash would then roll the swap
//! back. The console stages an image (`stage`, on a charger only), checks a
//! signed proof (`verify`) and can fail a trial (`fail`); a press aborts a
//! trial. The board profile hands over an updater on `STATE` (8 KiB) and
//! `DFU` (232 KiB), the USB console and the W61 WiFi board, and arms the
//! watchdog. No bootloader ships: the app is linked over all flash.

#![no_std]
#![no_main]

use ch16_ota_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::ota as bsp;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use defmt::{error, info, warn};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_stm32 as _;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Ticker, Timer};
#[cfg(feature = "wifi")]
use embassy_usb as _;
use panic_probe as _;
use static_cell::StaticCell;

const DEMO_IMAGE_BYTES: u32 = 8192;
const FW_VERSION: &str = "1.4.2";
const STAGING_BLOCK_BYTES: usize = 4096;

/// Bench Ed25519 verifying public key (pair with `signify-openbsd` private key in `secrets/`).
const OTA_PUBLIC_KEY: [u8; 32] = [
    0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64, 0x07, 0x3a,
    0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68, 0xf7, 0x07, 0x51, 0x1a,
];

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
const OTA_HOST: &str = match option_env!("FLS_OTA_HOST") {
    Some(v) => v,
    None => "192.168.1.10",
};
#[cfg(feature = "wifi")]
const OTA_PORT: u16 = 8080;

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

type EventTx = Sender<'static, ThreadModeRawMutex, AppEvent, 16>;
type EventRx = Receiver<'static, ThreadModeRawMutex, AppEvent, 16>;
type WorkerTx = Sender<'static, ThreadModeRawMutex, WorkerCmd, 8>;
type WorkerRx = Receiver<'static, ThreadModeRawMutex, WorkerCmd, 8>;
type LedTx = Sender<'static, ThreadModeRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, ThreadModeRawMutex, LedCmd, 8>;
type TapTx = Sender<'static, ThreadModeRawMutex, TapEntry, 8>;
#[cfg(not(feature = "wifi"))]
type TapRx = Receiver<'static, ThreadModeRawMutex, TapEntry, 8>;

// Rule M2/M5: ThreadModeRawMutex — all tasks share the single thread-mode executor (no ISR/multicore access).
static EVENTS_CELL: StaticCell<Channel<ThreadModeRawMutex, AppEvent, 16>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to bringup_worker.
static WORKER_CELL: StaticCell<Channel<ThreadModeRawMutex, WorkerCmd, 8>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to led_worker.
static LED_CELL: StaticCell<Channel<ThreadModeRawMutex, LedCmd, 8>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to console_task tap.
static TAP_CELL: StaticCell<Channel<ThreadModeRawMutex, TapEntry, 8>> = StaticCell::new();

static CHARGER_ATTACHED: AtomicBool = AtomicBool::new(true);
static TRIAL_CONFIRMED: AtomicBool = AtomicBool::new(false);
static ROLLBACK_REFUSAL: AtomicBool = AtomicBool::new(false);
static STAGED_BYTES: AtomicU32 = AtomicU32::new(0);
static MACHINE_STATE_CODE: AtomicU8 = AtomicU8::new(0);

fn encode_leaf(leaf: &str) -> u8 {
    match leaf {
        "bring_up" => 0,
        "failed" => 1,
        "running" => 2,
        "updating" => 3,
        _ => 4,
    }
}

#[cfg(not(feature = "wifi"))]
fn leaf_from_code(code: u8) -> &'static [u8] {
    match code {
        0 => b"trial_boot.bring_up",
        1 => b"failed",
        2 => b"running",
        3 => b"updating",
        _ => b"Unknown",
    }
}

fn state_label(state: &bsp::BootState) -> &'static str {
    match state {
        bsp::BootState::Boot => "Boot (confirmed)",
        bsp::BootState::Swap => "Swap (trial boot)",
        bsp::BootState::Revert => "Revert (rolled back)",
        bsp::BootState::DfuDetach => "DfuDetach",
    }
}

/// Static 4 KiB staging buffer shared by OTA streaming (Rule MEM1: zero heap).
static mut STAGING_BLOCK: [u8; STAGING_BLOCK_BYTES] = [0u8; STAGING_BLOCK_BYTES];

fn stage_synthetic_image(
    updater: &mut bsp::OtaUpdater,
    total_bytes: u32,
) -> Result<u32, &'static str> {
    let aligned_total = (total_bytes as usize).clamp(bsp::PAGE_WRITE_ALIGN, 64 * 1024);
    let aligned_total = (aligned_total / bsp::PAGE_WRITE_ALIGN) * bsp::PAGE_WRITE_ALIGN;
    // SAFETY: STAGING_BLOCK is only borrowed inside stage_synthetic_image, called solely from machine_task.
    let buf = unsafe { &mut *core::ptr::addr_of_mut!(STAGING_BLOCK) };
    let mut offset = 0usize;
    while offset < aligned_total {
        let chunk_len = (aligned_total - offset).min(STAGING_BLOCK_BYTES);
        for (i, b) in buf[..chunk_len].iter_mut().enumerate() {
            *b = ((offset + i) & 0xFF) as u8;
        }
        updater
            .write_firmware(offset, &buf[..chunk_len])
            .map_err(|_| "dfu flash write failed")?;
        offset += chunk_len;
    }
    STAGED_BYTES.store(aligned_total as u32, Ordering::Release);
    Ok(aligned_total as u32)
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
                info!("[ota:bringup] step 2 nominal (console + transport ready)");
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
            let quiet = Timer::after_millis(20);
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
async fn dispatch_action(action: &str, worker: &WorkerTx, updater: &mut bsp::OtaUpdater) {
    match action {
        "run_self_test" => {
            let _ = worker.try_send(WorkerCmd::RunSelfTest);
        }
        "mark_booted" => {
            // Rule OTA1: mark_booted() is earned only by a passed trial.
            if !TRIAL_CONFIRMED.swap(true, Ordering::AcqRel) {
                match updater.get_state() {
                    Ok(bsp::BootState::Swap) => match updater.mark_booted() {
                        Ok(()) => info!("[ota] trial boot confirmed: mark_booted() committed"),
                        Err(e) => error!("[ota] mark_booted() failed: {:?}", e),
                    },
                    Ok(other) => {
                        info!(
                            "[ota] trial passed in state={} (no pending swap)",
                            state_label(&other)
                        );
                    }
                    Err(e) => warn!("[ota] read boot state failed: {:?}", e),
                }
            }
        }
        "refuse_wdt" => {
            // Rule OTA2: a failed trial refuses both mark_booted() and the
            // watchdog feed, so the reset rolls the swap back.
            ROLLBACK_REFUSAL.store(true, Ordering::Release);
            error!(
                "[ota] trial boot FAILED — refusing mark_booted() and IWDG pet; rollback on reset"
            );
        }
        "begin_staging" => match stage_synthetic_image(updater, DEMO_IMAGE_BYTES) {
            Ok(written) => info!("[ota] staged {} bytes into DFU partition", written),
            Err(reason) => warn!("[ota] staging blocked: {}", reason),
        },
        "verify_and_swap" => {
            let len = STAGED_BYTES.load(Ordering::Acquire);
            if len == 0 {
                warn!("[ota] verify ignored: no staged DFU image");
            } else {
                let sig = [0u8; 64];
                match updater.verify_and_mark_updated(&OTA_PUBLIC_KEY, &sig, len) {
                    Ok(()) => {
                        info!("[ota] Ed25519 signature verified; swapping on reset");
                        Timer::after_millis(100).await;
                        bsp::system_reset();
                    }
                    Err(e) => {
                        warn!(
                            "[ota] Ed25519 verify rejected ({:?}); staying on current slot",
                            e
                        );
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
    mut updater: bsp::OtaUpdater,
    mut wdt: bsp::WatchdogHandle,
) {
    let boot_st = updater.get_state().unwrap_or(bsp::BootState::Boot);
    info!("[ota] initial boot state: {}", state_label(&boot_st));

    let mut rt = HsmRuntime::new(0);
    let mut last_leaf = rt.snapshot().leaf_state;
    MACHINE_STATE_CODE.store(encode_leaf(last_leaf), Ordering::Relaxed);
    let _ = led.try_send(LedCmd::BlinkFast);
    let (init_acts, init_n) = rt.drain_actions();
    for &action in init_acts[..init_n].iter().flatten() {
        dispatch_action(action, &worker, &mut updater).await;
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
            dispatch_action(action, &worker, &mut updater).await;
        }

        if !ROLLBACK_REFUSAL.load(Ordering::Acquire) {
            wdt.pet();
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

#[cfg(not(feature = "wifi"))]
mod usb_console {
    use super::*;
    use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx};
    use embassy_usb::UsbDevice;

    #[embassy_executor::task]
    pub async fn usb_task(mut dev: UsbDevice<'static, bsp::UsbDrv>) -> ! {
        dev.run().await
    }

    async fn write_all(tx: &mut CdcTx<'static, bsp::UsbDrv>, data: &[u8]) {
        for chunk in data.chunks(64) {
            if tx.write_packet(chunk).await.is_err() {
                return;
            }
        }
    }

    #[embassy_executor::task]
    pub async fn console_task(
        mut tx: CdcTx<'static, bsp::UsbDrv>,
        mut rx: CdcRx<'static, bsp::UsbDrv>,
        events: EventTx,
        tap: TapRx,
    ) {
        let mut pkt = [0u8; 64];
        loop {
            tx.wait_connection().await;
            write_all(
                &mut tx,
                b"\r\nCh16 OTA Console (help | version | status | charger on|off | stage | abort | verify | fail | reboot)\r\nota> ",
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
                                    write_all(&mut tx, b"\r\n").await;
                                    let cmd =
                                        core::str::from_utf8(&line[..len]).unwrap_or("").trim();
                                    match cmd {
                                        "help" => {
                                            write_all(&mut tx, b"cmds: version | status | charger on | charger off | stage | abort | verify | fail | reboot\r\n").await;
                                        }
                                        "version" => {
                                            write_all(&mut tx, b"fw=").await;
                                            write_all(&mut tx, FW_VERSION.as_bytes()).await;
                                            write_all(&mut tx, b" slot=ACTIVE(0x08008000)\r\n")
                                                .await;
                                        }
                                        "status" => {
                                            let st = leaf_from_code(
                                                MACHINE_STATE_CODE.load(Ordering::Relaxed),
                                            );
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
                                            let _ = events
                                                .try_send(AppEvent::Machine(HsmEvent::OtaBegin));
                                            write_all(
                                                &mut tx,
                                                b"staging requested (on a charger only)\r\n",
                                            )
                                            .await;
                                        }
                                        "abort" => {
                                            let _ = events
                                                .try_send(AppEvent::Machine(HsmEvent::OtaAbort));
                                            write_all(&mut tx, b"update abandoned\r\n").await;
                                        }

                                        "verify" => {
                                            let _ = events
                                                .try_send(AppEvent::Machine(HsmEvent::OtaDone));
                                            write_all(&mut tx, b"verify requested\r\n").await;
                                        }
                                        "fail" => {
                                            let _ = events
                                                .try_send(AppEvent::Machine(HsmEvent::BootFail));
                                            write_all(&mut tx, b"forced BootFail\r\n").await;
                                        }
                                        "reboot" => {
                                            write_all(&mut tx, b"rebooting...\r\n").await;
                                            Timer::after_millis(50).await;
                                            bsp::system_reset();
                                        }
                                        "" => {}
                                        _ => {
                                            write_all(&mut tx, b"unknown cmd (try 'help')\r\n")
                                                .await
                                        }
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
                    Either::First(Err(_)) => break 'session,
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
    }
}

#[cfg(feature = "wifi")]
mod w61_ota {
    use super::*;
    use w61::at::AtLink;

    #[embassy_executor::task]
    pub async fn w61_ota_task(mut spi: bsp::W61Spi, events: EventTx) {
        spi.reset_pulse().await;
        let mut at = AtLink::new(spi);

        loop {
            if !at.sync(10).await || at.reset().await.is_err() {
                warn!("[w61] sync/reset failed; retrying");
                Timer::after_secs(3).await;
                continue;
            }
            if let Err(e) = at.join(WIFI_SSID, WIFI_PASS).await {
                warn!("[w61] join failed {:?}; retrying", defmt::Debug2Format(&e));
                Timer::after_secs(5).await;
                continue;
            }
            if at.net_init().await.is_err() {
                warn!("[w61] net_init failed; retrying");
                Timer::after_secs(3).await;
                continue;
            }
            info!(
                "[w61] WiFi connected; OTA check endpoint {}:{}",
                OTA_HOST, OTA_PORT
            );
            if at
                .socket_connect(0, OTA_HOST, OTA_PORT, false, 15)
                .await
                .is_ok()
            {
                let _ = events.try_send(AppEvent::Machine(HsmEvent::OtaBegin));
                let _ = at.socket_close(0).await;
            }
            Timer::after_secs(30).await;
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let io = bsp::init();
    info!(
        "16-ota nucleo_u545 ready (fw={}, reset={})",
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
            io.updater,
            io.wdt,
        )
        .expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), io.led).expect("spawn led_worker"));

    #[cfg(not(feature = "wifi"))]
    {
        spawner.spawn(usb_console::usb_task(io.usb_dev).expect("spawn usb_task"));
        spawner.spawn(
            usb_console::console_task(io.cdc_tx, io.cdc_rx, events.sender(), tap.receiver())
                .expect("spawn console_task"),
        );
    }

    #[cfg(feature = "wifi")]
    {
        let _ = tap.receiver();
        spawner.spawn(w61_ota::w61_ota_task(io.w61, events.sender()).expect("spawn w61_ota_task"));
    }
}
