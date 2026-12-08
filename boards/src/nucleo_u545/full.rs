//! Chapter 19 full-system capstone profile for Nucleo-U545RE.

use core::cell::RefCell;
use embassy_boot_stm32::AlignedBuffer;
pub use embassy_boot_stm32::State as BootState;
use embassy_stm32::adc::Adc;
use embassy_stm32::exti::ExtiInput;
use embassy_stm32::flash::{Blocking, Flash, WRITE_SIZE};
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::i2c::{self, Config as I2cConfig, I2c};
use embassy_stm32::interrupt::{self, InterruptExt};
use embassy_stm32::mode::Async;
use embassy_stm32::peripherals::IWDG;
#[cfg(not(feature = "nucleo-wifi"))]
use embassy_stm32::peripherals::USB;
use embassy_stm32::time::Hertz;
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
use super::{board_config, heap, init_w61_spi};
#[cfg(not(feature = "nucleo-wifi"))]
use super::{init_composite_cdc, usb_config_hsi48, UsbCompositeBufs};
use super::{init_ota_updater, Exti13Irqs, I2c1Irqs, SharedOtaUpdater, DEFAULT_WDT_WINDOW};
pub use super::{read_and_clear_reset_cause, system_reset, BatteryAdc};

/// Watchdog timeout window (8 s).
pub const WDT_WINDOW: Duration = DEFAULT_WDT_WINDOW;

/// Status LED GPIO output type (`PA5` in USB mode; `PB0` when `nucleo-wifi` is active).
pub type LedOutput = Output<'static>;

/// User button `B1` EXTI input type (`PC13` / `EXTI13`).
pub type ButtonInput = ExtiInput<'static, Async>;

/// Logic-analyzer trace pin output type.
pub type TracePin = Output<'static>;

/// STM32U5 Independent Watchdog peripheral handle.
pub type WatchdogHandle = IndependentWatchdog<'static, IWDG>;

/// Async 400 kHz DMA-backed `I2C1` sensor bus type.
pub type SensorI2c = I2c<'static, Async, i2c::Master>;

/// `embassy-boot-stm32` A/B firmware updater type.
pub type OtaUpdater = SharedOtaUpdater;

/// STM32U5 native USB DRD FS driver type (when `not(nucleo-wifi)`).
#[cfg(not(feature = "nucleo-wifi"))]
pub type UsbDrv = Driver<'static, USB>;

static FLASH_CELL: StaticCell<BlockingMutex<NoopRawMutex, RefCell<Flash<'static, Blocking>>>> =
    StaticCell::new();
static MAGIC_CELL: StaticCell<AlignedBuffer<WRITE_SIZE>> = StaticCell::new();

#[cfg(not(feature = "nucleo-wifi"))]
static CONFIG_DESC: StaticCell<[u8; 512]> = StaticCell::new();
#[cfg(not(feature = "nucleo-wifi"))]
static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
#[cfg(not(feature = "nucleo-wifi"))]
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
#[cfg(not(feature = "nucleo-wifi"))]
static CDC_CLI_STATE: StaticCell<CdcState<'static>> = StaticCell::new();
#[cfg(not(feature = "nucleo-wifi"))]
static CDC_NET_STATE: StaticCell<CdcState<'static>> = StaticCell::new();

/// Complete Nucleo-U545RE hardware suite initialized for Chapter 19 (`19-full-system`).
pub struct FullIo {
    /// Status LED (`PA5` in USB mode; `PB0` in `nucleo-wifi` mode).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// Supervisor dispatch WCET trace pin (`PB14`).
    pub d2_supervisor: TracePin,
    /// Fast sampler trace pin (`PB15`, `TIM7 @ P5`).
    pub d3_fast: TracePin,
    /// Async 400 kHz `I2C1` bus (`PB8` SCL, `PB9` SDA).
    pub i2c: SensorI2c,
    /// `ADC1` battery divider monitor (`PA0`, external 2:1 divider).
    pub battery: BatteryAdc,
    /// Unleashed STM32U5 `IWDG` watchdog handle.
    pub wdt: WatchdogHandle,
    /// `embassy-boot-stm32` A/B firmware updater (`STATE` + `DFU` partitions).
    pub updater: OtaUpdater,
    /// Reset cause decoded from `RCC.csr` before clearing flags.
    pub reset_cause: &'static str,
    /// Composite USB device runner handle (`not(nucleo-wifi)`).
    #[cfg(not(feature = "nucleo-wifi"))]
    pub usb_dev: UsbDevice<'static, UsbDrv>,
    /// CDC-ACM Port 1 (CLI) IN sender (`not(nucleo-wifi)`).
    #[cfg(not(feature = "nucleo-wifi"))]
    pub cli_tx: CdcTx<'static, UsbDrv>,
    /// CDC-ACM Port 1 (CLI) OUT receiver (`not(nucleo-wifi)`).
    #[cfg(not(feature = "nucleo-wifi"))]
    pub cli_rx: CdcRx<'static, UsbDrv>,
    /// CDC-ACM Port 2 (MQTT bridge) IN sender (`not(nucleo-wifi)`).
    #[cfg(not(feature = "nucleo-wifi"))]
    pub net_tx: CdcTx<'static, UsbDrv>,
    /// CDC-ACM Port 2 (MQTT bridge) OUT receiver (`not(nucleo-wifi)`).
    #[cfg(not(feature = "nucleo-wifi"))]
    pub net_rx: CdcRx<'static, UsbDrv>,
    /// ST X-NUCLEO-67W61M1 SPI1 transport (`nucleo-wifi` mode).
    #[cfg(feature = "nucleo-wifi")]
    pub w61: W61Spi,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use FullIo as Io;

/// Initialize the complete Nucleo-U545RE Chapter 19 hardware suite.
pub fn init_full() -> FullIo {
    #[cfg(feature = "nucleo-wifi")]
    heap::init();

    #[cfg(not(feature = "nucleo-wifi"))]
    let cfg = usb_config_hsi48();
    #[cfg(feature = "nucleo-wifi")]
    let cfg = board_config();

    let p = embassy_stm32::init(cfg);
    let reset_cause = read_and_clear_reset_cause();
    interrupt::TIM7.set_priority(interrupt::Priority::P5);

    let mut i2c_cfg = I2cConfig::default();
    i2c_cfg.frequency = Hertz::khz(400);
    let i2c = I2c::new(
        p.I2C1,
        p.PB8,
        p.PB9,
        p.GPDMA1_CH0,
        p.GPDMA1_CH1,
        I2c1Irqs,
        i2c_cfg,
    );

    let adc = Adc::new(p.ADC1);
    let updater = init_ota_updater(p.FLASH, &FLASH_CELL, &MAGIC_CELL);

    let mut wdt = IndependentWatchdog::new(p.IWDG, 8_000_000);
    wdt.unleash();

    #[cfg(not(feature = "nucleo-wifi"))]
    let (usb_dev, cli_tx, cli_rx, net_tx, net_rx, led) = {
        let (dev, ct, cr, nt, nr) = init_composite_cdc(
            p.USB,
            p.PA12,
            p.PA11,
            "Ch19 Full System",
            UsbCompositeBufs {
                config_desc: &CONFIG_DESC,
                bos_desc: &BOS_DESC,
                control_buf: &CONTROL_BUF,
                cli_state: &CDC_CLI_STATE,
                net_state: &CDC_NET_STATE,
            },
        );
        (
            dev,
            ct,
            cr,
            nt,
            nr,
            Output::new(p.PA5, Level::Low, Speed::Low),
        )
    };

    #[cfg(feature = "nucleo-wifi")]
    let (w61, led) = (
        init_w61_spi(p.SPI1, p.PA5, p.PA7, p.PA6, p.PC9, p.PB3, p.EXTI3, p.PB4),
        Output::new(p.PB0, Level::Low, Speed::Low),
    );

    FullIo {
        led,
        button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
        d2_supervisor: Output::new(p.PB14, Level::Low, Speed::VeryHigh),
        d3_fast: Output::new(p.PB15, Level::Low, Speed::VeryHigh),
        i2c,
        battery: BatteryAdc::new(adc, p.PA0),
        wdt,
        updater,
        reset_cause,
        #[cfg(not(feature = "nucleo-wifi"))]
        usb_dev,
        #[cfg(not(feature = "nucleo-wifi"))]
        cli_tx,
        #[cfg(not(feature = "nucleo-wifi"))]
        cli_rx,
        #[cfg(not(feature = "nucleo-wifi"))]
        net_tx,
        #[cfg(not(feature = "nucleo-wifi"))]
        net_rx,
        #[cfg(feature = "nucleo-wifi")]
        w61,
    }
}

/// Alias for [`init_full`].
pub fn init() -> Io {
    init_full()
}
