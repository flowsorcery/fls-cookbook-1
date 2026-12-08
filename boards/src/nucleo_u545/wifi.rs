//! Chapters 12 & 13 connectivity profiles for Nucleo-U545RE:
//! - Default (`nucleo-usb`): composite USB CDC-ACM (CLI + network bridge) + hardware `RNG`
//! - `--features nucleo-wifi`: ST X-NUCLEO-67W61M1 (`ST67W611M1`) coprocessor on `SPI1` + `EXTI3`

use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::mode::Async;
#[cfg(feature = "nucleo-usb")]
use embassy_stm32::peripherals::{RNG, USB};
#[cfg(feature = "nucleo-usb")]
use embassy_stm32::rng::Rng;
#[cfg(feature = "nucleo-usb")]
use embassy_stm32::usb::Driver;
#[cfg(feature = "nucleo-usb")]
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx, State as CdcState};
#[cfg(feature = "nucleo-usb")]
use embassy_usb::UsbDevice;
#[cfg(feature = "nucleo-usb")]
use static_cell::StaticCell;

use super::Exti13Irqs;
#[cfg(feature = "nucleo-wifi")]
pub use super::W61Spi;
#[cfg(feature = "nucleo-wifi")]
use super::{heap, init_w61_spi};
#[cfg(feature = "nucleo-usb")]
use super::{init_composite_cdc, usb_config_hsi48, RngIrqs, UsbCompositeBufs};

/// Status LED GPIO output type (`PA5` in USB-bridge mode; `PB0` when `nucleo-wifi` is active).
pub type LedOutput = Output<'static>;

/// User button `B1` EXTI input type (`PC13` / `EXTI13`).
pub type ButtonInput = ExtiInput<'static, Async>;

/// STM32U5 native USB DRD FS driver type (when `nucleo-usb` is enabled).
#[cfg(feature = "nucleo-usb")]
pub type UsbDrv = Driver<'static, USB>;

/// STM32U5 hardware RNG peripheral type (when `nucleo-usb` is enabled).
#[cfg(feature = "nucleo-usb")]
pub type HardwareRng = Rng<'static, RNG>;

#[cfg(feature = "nucleo-usb")]
static CONFIG_DESC: StaticCell<[u8; 512]> = StaticCell::new();
#[cfg(feature = "nucleo-usb")]
static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
#[cfg(feature = "nucleo-usb")]
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
#[cfg(feature = "nucleo-usb")]
static CDC_CLI_STATE: StaticCell<CdcState<'static>> = StaticCell::new();
#[cfg(feature = "nucleo-usb")]
static CDC_NET_STATE: StaticCell<CdcState<'static>> = StaticCell::new();

/// Composite USB CDC-ACM bridge + hardware `RNG` handles for Chapters 12 & 13 (`not(wifi)`).
#[cfg(feature = "nucleo-usb")]
pub struct UsbBridgeIo {
    /// Status LED (`PA5`).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// Composite USB device runner handle.
    pub usb_dev: UsbDevice<'static, UsbDrv>,
    /// CDC-ACM Port 1 (CLI) IN sender.
    pub cli_tx: CdcTx<'static, UsbDrv>,
    /// CDC-ACM Port 1 (CLI) OUT receiver.
    pub cli_rx: CdcRx<'static, UsbDrv>,
    /// CDC-ACM Port 2 (MQTT/TLS stream bridge) IN sender.
    pub net_tx: CdcTx<'static, UsbDrv>,
    /// CDC-ACM Port 2 (MQTT/TLS stream bridge) OUT receiver.
    pub net_rx: CdcRx<'static, UsbDrv>,
    /// STM32U5 hardware TRNG for mTLS sessions (`13-tls-mqtt`).
    pub rng: Rng<'static, RNG>,
}

/// Initialize composite USB CDC-ACM bridge + `RNG` for Chapters 12 & 13.
#[cfg(feature = "nucleo-usb")]
pub fn init_usb_bridge() -> UsbBridgeIo {
    let p = embassy_stm32::init(usb_config_hsi48());
    let (usb_dev, cli_tx, cli_rx, net_tx, net_rx) = init_composite_cdc(
        p.USB,
        p.PA12,
        p.PA11,
        "Ch12/13 USB Bridge",
        UsbCompositeBufs {
            config_desc: &CONFIG_DESC,
            bos_desc: &BOS_DESC,
            control_buf: &CONTROL_BUF,
            cli_state: &CDC_CLI_STATE,
            net_state: &CDC_NET_STATE,
        },
    );

    UsbBridgeIo {
        led: Output::new(p.PA5, Level::Low, Speed::Low),
        button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
        usb_dev,
        cli_tx,
        cli_rx,
        net_tx,
        net_rx,
        rng: Rng::new(p.RNG, RngIrqs),
    }
}

/// ST X-NUCLEO-67W61M1 (`ST67W611M1`) WiFi shield handles for Chapters 12 & 13 (`nucleo-wifi`).
#[cfg(feature = "nucleo-wifi")]
pub struct W61Io {
    /// Status LED (`PB0`, because `PA5` serves as `SPI1` SCK).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// Blocking `SPI1` + `EXTI3` transport for `w61::at::AtLink`.
    pub w61: W61Spi,
}

/// Initialize the TLSF heap and ST X-NUCLEO-67W61M1 SPI1/EXTI3 WiFi coprocessor.
#[cfg(feature = "nucleo-wifi")]
pub fn init_w61() -> W61Io {
    heap::init();
    let p = embassy_stm32::init(Default::default());
    let w61 = init_w61_spi(p.SPI1, p.PA5, p.PA7, p.PA6, p.PC9, p.PB3, p.EXTI3, p.PB4);

    W61Io {
        led: Output::new(p.PB0, Level::Low, Speed::Low),
        button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
        w61,
    }
}

/// Active WiFi/network IO type for the selected Nucleo connectivity mode.
#[cfg(feature = "nucleo-wifi")]
pub use W61Io as WifiIo;

/// Active WiFi/network IO type for the selected Nucleo connectivity mode.
#[cfg(all(feature = "nucleo-usb", not(feature = "nucleo-wifi")))]
pub use UsbBridgeIo as WifiIo;

/// Alias matching existing chapter `bsp::Io` naming.
pub use WifiIo as Io;

/// Initialize the active Nucleo connectivity profile (`init_w61()` when `nucleo-wifi`, else `init_usb_bridge()`).
pub fn init_wifi() -> WifiIo {
    #[cfg(feature = "nucleo-wifi")]
    {
        init_w61()
    }
    #[cfg(all(feature = "nucleo-usb", not(feature = "nucleo-wifi")))]
    {
        init_usb_bridge()
    }
}

/// Alias for [`init_wifi`].
pub fn init() -> Io {
    init_wifi()
}
