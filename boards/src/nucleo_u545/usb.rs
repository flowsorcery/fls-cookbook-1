//! Chapter 10 & 18 USB CDC-ACM console profile for Nucleo-U545RE.

use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::mode::Async;
use embassy_stm32::peripherals::USB;
use embassy_stm32::usb::Driver;
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx, State as CdcState};
use embassy_usb::UsbDevice;
use static_cell::StaticCell;

pub use super::system_reset;
use super::{init_single_cdc, usb_config_hsi48, Exti13Irqs, UsbSingleBufs};

/// Status LED GPIO output type (`PA5` / `LD2`).
pub type LedOutput = Output<'static>;

/// User button `B1` EXTI input type (`PC13` / `EXTI13`).
pub type ButtonInput = ExtiInput<'static, Async>;

/// STM32U5 native USB DRD FS driver type.
pub type UsbDrv = Driver<'static, USB>;

static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
static CDC_STATE: StaticCell<CdcState<'static>> = StaticCell::new();

/// Peripherals initialized for USB CDC-ACM console chapters (`10-usb-console`, `18-smc-dsl`).
pub struct UsbIo {
    /// Status LED (`PA5`).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// USB device runner handle (`dev.run().await`).
    pub usb_dev: UsbDevice<'static, UsbDrv>,
    /// CDC-ACM bulk IN sender.
    pub cdc_tx: CdcTx<'static, UsbDrv>,
    /// CDC-ACM bulk OUT receiver.
    pub cdc_rx: CdcRx<'static, UsbDrv>,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use UsbIo as Io;

/// Initialize Nucleo-U545RE HSI48 USB clock, `PA5` LED, `PC13` button, and single-port CDC-ACM.
pub fn init_usb() -> UsbIo {
    let p = embassy_stm32::init(usb_config_hsi48());
    let (usb_dev, cdc_tx, cdc_rx) = init_single_cdc(
        p.USB,
        p.PA12,
        p.PA11,
        "Embedded Rust Cookbook Console",
        UsbSingleBufs {
            config_desc: &CONFIG_DESC,
            bos_desc: &BOS_DESC,
            control_buf: &CONTROL_BUF,
            cdc_state: &CDC_STATE,
        },
    );

    UsbIo {
        led: Output::new(p.PA5, Level::Low, Speed::Low),
        button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
        usb_dev,
        cdc_tx,
        cdc_rx,
    }
}

/// Alias for [`init_usb`].
pub fn init() -> Io {
    init_usb()
}
