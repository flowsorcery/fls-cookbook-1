//! Chapter 10 & 18 USB CDC-ACM console profile for Pico 2 W.

use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::USB;
use embassy_rp::usb::Driver;
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx, State as CdcState};
use embassy_usb::UsbDevice;
use static_cell::StaticCell;

pub use super::system_reset;
use super::{init_single_cdc, UsbStaticBufs};

/// Status LED GPIO output type (`GP15`).
pub type LedOutput = Output<'static>;

/// Tactile button GPIO input type (`GP14`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// RP2350 USB CDC-ACM driver type.
pub type UsbDrv = Driver<'static, USB>;

static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
static CDC_STATE: StaticCell<CdcState<'static>> = StaticCell::new();

/// Peripherals initialized for USB CDC-ACM console chapters (`10-usb-console`, `18-smc-dsl`).
pub struct UsbIo {
    /// Status LED (`GP15`).
    pub led: LedOutput,
    /// Active-low tactile button (`GP14`).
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

/// Initialize Pico 2 W LED, button, and single-port USB CDC-ACM device.
pub fn init_usb() -> UsbIo {
    let p = embassy_rp::init(Default::default());
    let (usb_dev, cdc_tx, cdc_rx) = init_single_cdc(
        p.USB,
        "Embedded Rust Cookbook Console",
        UsbStaticBufs {
            config_desc: &CONFIG_DESC,
            bos_desc: &BOS_DESC,
            control_buf: &CONTROL_BUF,
            cdc_state: &CDC_STATE,
        },
    );

    UsbIo {
        led: Output::new(p.PIN_15, Level::Low),
        button: Input::new(p.PIN_14, Pull::Up),
        usb_dev,
        cdc_tx,
        cdc_rx,
    }
}

/// Alias for [`init_usb`].
pub fn init() -> Io {
    init_usb()
}
