//! Chapters 12 & 13 CYW43439 WiFi + `embassy-net` profile for Pico 2 W.

use cyw43::{Control, NetDriver, Runner as CywRunner, State as CywState};
use embassy_net::{Runner as NetRunner, Stack, StackResources};
pub use embassy_rp::clocks::RoscRng;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use static_cell::StaticCell;

use super::{init_cyw43_net, SharedCywSpi};

/// Status LED GPIO output type (`GP15`).
pub type LedOutput = Output<'static>;

/// Tactile button GPIO input type (`GP14`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// PIO0 SPI bus type driving the CYW43439 radio.
pub type CywSpi = SharedCywSpi;

static CYW_STATE: StaticCell<CywState> = StaticCell::new();
static NET_RESOURCES: StaticCell<StackResources<6>> = StaticCell::new();

/// Peripherals initialized for Chapters 12 & 13 (`12-mqtt`, `13-tls-mqtt`).
pub struct WifiIo {
    /// Status LED (`GP15`).
    pub led: LedOutput,
    /// Active-low tactile button (`GP14`).
    pub button: ButtonInput,
    /// CYW43439 control handle (call `.init(cyw43_setup::CLM)` and `.join(...)`).
    pub control: Control<'static>,
    /// CYW43439 background driver runner.
    pub cyw_runner: CywRunner<'static, cyw43::SpiBus<Output<'static>, CywSpi>>,
    /// `embassy-net` DHCPv4 background runner.
    pub net_runner: NetRunner<'static, NetDriver<'static>>,
    /// `embassy-net` TCP/UDP/DNS stack handle.
    pub stack: Stack<'static>,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use WifiIo as Io;

/// Initialize RP2350 clocks, GPIO LED/button, CYW43439 PIO SPI, and `embassy-net` DHCPv4 stack.
pub async fn init_wifi() -> WifiIo {
    let p = embassy_rp::init(Default::default());
    let (control, cyw_runner, net_runner, stack) = init_cyw43_net(
        p.PIN_23,
        p.PIN_25,
        p.PIO0,
        p.PIN_24,
        p.PIN_29,
        p.DMA_CH0,
        &CYW_STATE,
        &NET_RESOURCES,
    )
    .await;

    WifiIo {
        led: Output::new(p.PIN_15, Level::Low),
        button: Input::new(p.PIN_14, Pull::Up),
        control,
        cyw_runner,
        net_runner,
        stack,
    }
}

/// Alias for [`init_wifi`].
pub async fn init() -> Io {
    init_wifi().await
}
