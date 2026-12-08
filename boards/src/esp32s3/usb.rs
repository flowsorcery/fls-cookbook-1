//! Chapters 10 & 18 USB-Serial-JTAG console profile for ESP32-S3.

use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::usb::usb_serial_jtag::{UsbSerialJtag, UsbSerialJtagRx, UsbSerialJtagTx};

pub use super::system_reset;

/// Status LED GPIO output type (`GPIO4`).
pub type LedOutput = Output<'static>;

/// Onboard `BOOT` button GPIO input type (`GPIO0`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// Async USB-Serial-JTAG RX stream type.
pub type ConsoleRx = UsbSerialJtagRx<'static, esp_hal::Async>;

/// Async USB-Serial-JTAG TX stream type.
pub type ConsoleTx = UsbSerialJtagTx<'static, esp_hal::Async>;

/// Peripherals initialized for USB console chapters (`10-usb-console`, `18-smc-dsl`).
pub struct UsbIo {
    /// Status LED (`GPIO4`).
    pub led: LedOutput,
    /// Onboard `BOOT` button (`GPIO0`).
    pub button: ButtonInput,
    /// USB-Serial-JTAG async RX handle.
    pub console_rx: ConsoleRx,
    /// USB-Serial-JTAG async TX handle.
    pub console_tx: ConsoleTx,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use UsbIo as Io;

/// Initialize ESP32-S3 `esp-rtos`, LED, `BOOT` button, and async USB-Serial-JTAG console.
pub fn init_usb() -> UsbIo {
    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = esp_hal::timer::timg::TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);

    let (console_rx, console_tx) = UsbSerialJtag::new(p.USB_DEVICE).into_async().split();

    UsbIo {
        led: Output::new(p.GPIO4, Level::Low, OutputConfig::default()),
        button: Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up)),
        console_rx,
        console_tx,
    }
}

/// Alias for [`init_usb`].
pub fn init() -> Io {
    init_usb()
}
