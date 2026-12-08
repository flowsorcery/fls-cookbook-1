//! Chapters 12 & 13 on-chip WiFi (`esp-radio`) + `embassy-net` profile for ESP32-S3.

use embassy_net::{Runner as NetRunner, Stack, StackResources};
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
pub use esp_hal::rng::Rng;
use esp_hal::timer::timg::TimerGroup;
use esp_radio::wifi::{Interface as WifiInterface, WifiController};
use static_cell::StaticCell;

use super::{init_wifi_net, DEFAULT_WIFI_PASS, DEFAULT_WIFI_SSID};

/// Status LED GPIO output type (`GPIO4`).
pub type LedOutput = Output<'static>;

/// Onboard `BOOT` button GPIO input type (`GPIO0`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

static NET_RESOURCES: StaticCell<StackResources<6>> = StaticCell::new();

/// Peripherals initialized for Chapters 12 & 13 (`12-mqtt`, `13-tls-mqtt`).
pub struct WifiIo {
    /// Status LED (`GPIO4`).
    pub led: LedOutput,
    /// Onboard `BOOT` button (`GPIO0`).
    pub button: ButtonInput,
    /// `esp-radio` station controller handle.
    pub controller: WifiController<'static>,
    /// `embassy-net` DHCPv4 background runner.
    pub net_runner: NetRunner<'static, WifiInterface>,
    /// `embassy-net` TCP/UDP/DNS stack handle.
    pub stack: Stack<'static>,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use WifiIo as Io;

/// Initialize ESP32-S3 `esp-alloc` (72 KiB), `esp-radio` station WiFi using `FLS_WIFI_*` env vars,
/// and `embassy-net` DHCPv4 stack.
pub fn init_wifi() -> WifiIo {
    init_wifi_with_creds(DEFAULT_WIFI_SSID, DEFAULT_WIFI_PASS)
}

/// Initialize ESP32-S3 WiFi with explicit SSID and WPA2-Personal passphrase.
pub fn init_wifi_with_creds(ssid: &str, pass: &str) -> WifiIo {
    esp_alloc::heap_allocator!(size: 72 * 1024);

    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);

    let (controller, net_runner, stack) = init_wifi_net(p.WIFI, ssid, pass, &NET_RESOURCES);

    WifiIo {
        led: Output::new(p.GPIO4, Level::Low, OutputConfig::default()),
        button: Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up)),
        controller,
        net_runner,
        stack,
    }
}

/// Alias for [`init_wifi`].
pub fn init() -> Io {
    init_wifi()
}
