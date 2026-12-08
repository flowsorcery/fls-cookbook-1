//! Chapter 16 OTA trial-boot profile (`embassy-boot-stm32` + IWDG + USB or W61) for Nucleo-U545RE.

use core::cell::RefCell;
use embassy_boot_stm32::AlignedBuffer;
pub use embassy_boot_stm32::State as BootState;
use embassy_stm32::exti::ExtiInput;
use embassy_stm32::flash::{Blocking, Flash, WRITE_SIZE};
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::mode::Async;
use embassy_stm32::peripherals::IWDG;
#[cfg(not(feature = "nucleo-wifi"))]
use embassy_stm32::peripherals::USB;
#[cfg(not(feature = "nucleo-wifi"))]
use embassy_stm32::usb::Driver;
use embassy_stm32::wdg::IndependentWatchdog;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::blocking_mutex::Mutex as BlockingMutex;
use embassy_time::Duration;
#[cfg(not(feature = "nucleo-wifi"))]
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx, State as CdcState};
#[cfg(not(feature = "nucleo-wifi"))]
use embassy_usb::UsbDevice;
use static_cell::StaticCell;

#[cfg(feature = "nucleo-wifi")]
pub use super::W61Spi;
#[cfg(feature = "nucleo-wifi")]
use super::{heap, init_w61_spi};
use super::{init_ota_updater, Exti13Irqs, SharedOtaUpdater, DEFAULT_WDT_WINDOW};
#[cfg(not(feature = "nucleo-wifi"))]
use super::{init_single_cdc, usb_config_hsi48, UsbSingleBufs};
pub use super::{read_and_clear_reset_cause, system_reset};

/// STM32U5 flash write alignment (16 bytes).
pub const PAGE_WRITE_ALIGN: usize = WRITE_SIZE;

/// Watchdog timeout window (8 s).
pub const WDT_WINDOW: Duration = DEFAULT_WDT_WINDOW;

/// Status LED GPIO output type (`PA5` in USB mode; `PB0` when `nucleo-wifi` is active).
pub type LedOutput = Output<'static>;

/// User button `B1` EXTI input type (`PC13` / `EXTI13`).
pub type ButtonInput = ExtiInput<'static, Async>;

/// STM32U5 Independent Watchdog peripheral handle.
pub type WatchdogHandle = IndependentWatchdog<'static, IWDG>;

/// `embassy-boot-stm32` A/B firmware updater type.
pub type OtaUpdater = SharedOtaUpdater;

/// STM32U5 native USB DRD FS driver type (when `not(nucleo-wifi)`).
#[cfg(not(feature = "nucleo-wifi"))]
pub type UsbDrv = Driver<'static, USB>;

static FLASH_CELL: StaticCell<BlockingMutex<NoopRawMutex, RefCell<Flash<'static, Blocking>>>> =
    StaticCell::new();
static MAGIC_CELL: StaticCell<AlignedBuffer<WRITE_SIZE>> = StaticCell::new();

#[cfg(not(feature = "nucleo-wifi"))]
static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
#[cfg(not(feature = "nucleo-wifi"))]
static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
#[cfg(not(feature = "nucleo-wifi"))]
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
#[cfg(not(feature = "nucleo-wifi"))]
static CDC_STATE: StaticCell<CdcState<'static>> = StaticCell::new();

/// Peripherals initialized for Chapter 16 (`16-ota`).
pub struct OtaIo {
    /// Status LED (`PA5` in USB mode; `PB0` in `nucleo-wifi` mode).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// Unleashed STM32U5 `IWDG` watchdog handle.
    pub wdt: WatchdogHandle,
    /// `embassy-boot-stm32` A/B firmware updater (`STATE` + `DFU` partitions).
    pub updater: OtaUpdater,
    /// Reset cause decoded from `RCC.csr` before clearing flags.
    pub reset_cause: &'static str,
    /// USB device runner handle (USB console mode).
    #[cfg(not(feature = "nucleo-wifi"))]
    pub usb_dev: UsbDevice<'static, UsbDrv>,
    /// CDC-ACM bulk IN sender (USB console mode).
    #[cfg(not(feature = "nucleo-wifi"))]
    pub cdc_tx: CdcTx<'static, UsbDrv>,
    /// CDC-ACM bulk OUT receiver (USB console mode).
    #[cfg(not(feature = "nucleo-wifi"))]
    pub cdc_rx: CdcRx<'static, UsbDrv>,
    /// ST X-NUCLEO-67W61M1 SPI1 transport (`nucleo-wifi` mode).
    #[cfg(feature = "nucleo-wifi")]
    pub w61: W61Spi,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use OtaIo as Io;

/// Initialize STM32U5 dual-bank OTA flash, `IWDG`, button, LED, and USB console or W61 shield.
pub fn init_ota() -> OtaIo {
    #[cfg(feature = "nucleo-wifi")]
    heap::init();

    #[cfg(not(feature = "nucleo-wifi"))]
    let cfg = usb_config_hsi48();
    #[cfg(feature = "nucleo-wifi")]
    let cfg = embassy_stm32::Config::default();

    let p = embassy_stm32::init(cfg);
    let reset_cause = read_and_clear_reset_cause();
    let updater = init_ota_updater(p.FLASH, &FLASH_CELL, &MAGIC_CELL);

    let mut wdt = IndependentWatchdog::new(p.IWDG, 8_000_000);
    wdt.unleash();

    #[cfg(not(feature = "nucleo-wifi"))]
    let (usb_dev, cdc_tx, cdc_rx, led) = {
        let (dev, tx, rx) = init_single_cdc(
            p.USB,
            p.PA12,
            p.PA11,
            "Ch16 OTA TrialBoot",
            UsbSingleBufs {
                config_desc: &CONFIG_DESC,
                bos_desc: &BOS_DESC,
                control_buf: &CONTROL_BUF,
                cdc_state: &CDC_STATE,
            },
        );
        (dev, tx, rx, Output::new(p.PA5, Level::Low, Speed::Low))
    };

    #[cfg(feature = "nucleo-wifi")]
    let (w61, led) = (
        init_w61_spi(p.SPI1, p.PA5, p.PA7, p.PA6, p.PC9, p.PB3, p.EXTI3, p.PB4),
        Output::new(p.PB0, Level::Low, Speed::Low),
    );

    OtaIo {
        led,
        button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
        wdt,
        updater,
        reset_cause,
        #[cfg(not(feature = "nucleo-wifi"))]
        usb_dev,
        #[cfg(not(feature = "nucleo-wifi"))]
        cdc_tx,
        #[cfg(not(feature = "nucleo-wifi"))]
        cdc_rx,
        #[cfg(feature = "nucleo-wifi")]
        w61,
    }
}

/// Alias for [`init_ota`].
pub fn init() -> Io {
    init_ota()
}
