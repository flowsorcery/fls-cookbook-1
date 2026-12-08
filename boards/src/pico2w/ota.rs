//! Chapter 16 OTA trial-boot profile (`embassy-boot-rp` + USB CDC-ACM + WDT) for Pico 2 W.

use core::cell::RefCell;
use embassy_boot_rp::AlignedBuffer;
pub use embassy_boot_rp::State as BootState;
use embassy_rp::flash::WRITE_SIZE;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::USB;
use embassy_rp::usb::Driver;
use embassy_rp::watchdog::Watchdog;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::blocking_mutex::Mutex as BlockingMutex;
use embassy_time::Duration;
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx, State as CdcState};
use embassy_usb::UsbDevice;
use static_cell::StaticCell;

pub use super::system_reset;
use super::{
    init_ota_updater, init_single_cdc, init_watchdog, SharedOtaUpdater, SharedRpFlash,
    UsbStaticBufs, DEFAULT_WDT_WINDOW, RP_FLASH_SIZE,
};

/// RP2350 QSPI flash size (2 MiB).
pub const FLASH_SIZE: usize = RP_FLASH_SIZE;

/// Watchdog timeout window (8 s).
pub const WDT_WINDOW: Duration = DEFAULT_WDT_WINDOW;

/// Status LED GPIO output type (`GP15`).
pub type LedOutput = Output<'static>;

/// Tactile button GPIO input type (`GP14`).
pub type ButtonInput = Input<'static>;

/// RP2350 hardware watchdog peripheral handle.
pub type WatchdogHandle = Watchdog;

/// RP2350 USB CDC-ACM driver type.
pub type UsbDrv = Driver<'static, USB>;

/// RP2350 blocking QSPI flash type.
pub type RpFlash = SharedRpFlash;

/// `embassy-boot-rp` A/B firmware updater type.
pub type OtaUpdater = SharedOtaUpdater;

static FLASH_CELL: StaticCell<BlockingMutex<NoopRawMutex, RefCell<RpFlash>>> = StaticCell::new();
static MAGIC_CELL: StaticCell<AlignedBuffer<WRITE_SIZE>> = StaticCell::new();
static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
static CDC_STATE: StaticCell<CdcState<'static>> = StaticCell::new();

/// Peripherals initialized for Chapter 16 (`16-ota`).
pub struct OtaIo {
    /// Status LED (`GP15`).
    pub led: LedOutput,
    /// Active-low tactile button (`GP14`).
    pub button: ButtonInput,
    /// Armed RP2350 watchdog handle.
    pub wdt: WatchdogHandle,
    /// `embassy-boot-rp` A/B firmware updater (`STATE` + `DFU` partitions).
    pub updater: OtaUpdater,
    /// USB device runner handle.
    pub usb_dev: UsbDevice<'static, UsbDrv>,
    /// CDC-ACM bulk IN sender.
    pub cdc_tx: CdcTx<'static, UsbDrv>,
    /// CDC-ACM bulk OUT receiver.
    pub cdc_rx: CdcRx<'static, UsbDrv>,
    /// Human-readable reset cause captured before arming the watchdog.
    pub reset_cause: &'static str,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use OtaIo as Io;

/// Initialize RP2350 watchdog, A/B OTA flash partitions, USB CDC-ACM console, LED, and button.
pub fn init_ota() -> OtaIo {
    let p = embassy_rp::init(Default::default());
    let (wdt, reset_cause, _) = init_watchdog(p.WATCHDOG, WDT_WINDOW);
    let updater = init_ota_updater(p.FLASH, &FLASH_CELL, &MAGIC_CELL);
    let (usb_dev, cdc_tx, cdc_rx) = init_single_cdc(
        p.USB,
        "Ch16 OTA TrialBoot",
        UsbStaticBufs {
            config_desc: &CONFIG_DESC,
            bos_desc: &BOS_DESC,
            control_buf: &CONTROL_BUF,
            cdc_state: &CDC_STATE,
        },
    );

    OtaIo {
        led: Output::new(p.PIN_15, Level::Low),
        button: Input::new(p.PIN_14, Pull::Up),
        wdt,
        updater,
        usb_dev,
        cdc_tx,
        cdc_rx,
        reset_cause,
    }
}

/// Alias for [`init_ota`].
pub fn init() -> Io {
    init_ota()
}
