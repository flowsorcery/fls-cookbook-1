//! ESP32-S3-DevKitC-1 (dual Xtensa LX7, on-chip WiFi/BLE) — `esp-hal` + `esp-rtos`.
//!
//! Requires the Espressif Rust toolchain (`espup install`, channel `esp`).
//!
//! # Canonical Pin Map (Chapters 4–19)
//! - Traffic light (`05-statig-basics`, external LEDs + 330R): `GPIO16` (red), `GPIO17`
//!   (amber), `GPIO18` (green)
//! - Status LED (external + 330R): `GPIO4` (onboard RGB LED pin varies by vendor)
//! - Onboard `BOOT` button (active-low, internal pull-up): `GPIO0`
//! - Sensor `I2C0` (400 kHz, BME280 @ `0x76`): `GPIO9` (SCL), `GPIO8` (SDA)
//! - Sensor `SPI2` + `DMA_CH0` (`09-sensors`): `GPIO12` (SCK), `GPIO11` (MOSI), `GPIO13` (MISO),
//!   `GPIO10` (W25Q flash CS @ 24 MHz Mode 0), `GPIO14` (LIS3DH accel CS @ 4 MHz Mode 3)
//! - Battery ADC (`11-power`, `19-full-system`): `GPIO1` (`ADC1`, 11 dB + curve calibration, 2:1 divider)
//! - USB-Serial-JTAG (`USB_DEVICE`): `GPIO19`/`GPIO20` (internal PHY)
//! - Trace / hop-latency probe pins:
//!   - `15-multicore`: `GPIO5` (`pin_send`, APP core), `GPIO6` (`pin_hop`, PRO core)
//!   - `17-profiling`: `GPIO5` (`d0_isr`), `GPIO6` (`d1_fast`), `GPIO7` (`d2_machine`), `GPIO15` (`d3_telemetry`)
//!   - `19-full-system`: `GPIO5` (`d3_fast`, APP core), `GPIO6` (`d2_supervisor`, PRO core)
//! - Timers & interrupts:
//!   - Default profiles: `TIMG0.timer0` + `FROM_CPU_INTR0` for `esp_rtos::start(...)`
//!   - Watchdog profiles (`14-watchdogs`, `16-ota`, `19-full-system`): `TIMG1.timer0` + `FROM_CPU_INTR0`
//!     for `esp_rtos::start(...)`, dedicating `TIMG0` MWDT (`Wdt<TIMG0>`) as `WatchdogHandle` (8 s)
//!   - High-priority `InterruptExecutor<1>`: `FROM_CPU_INTR1 @ Priority::Priority2` (`14-watchdogs`, `17-profiling`)
//!   - Dual-core APP core (`start_second_core`): `CPU_CTRL` + `FROM_CPU_INTR1`, `InterruptExecutor<2>` on
//!     `FROM_CPU_INTR2 @ Priority::Priority2` (`15-multicore`, `19-full-system`)

#[cfg(feature = "esp32s3-full")]
pub mod full;
#[cfg(feature = "multicore")]
pub mod multicore;
#[cfg(feature = "esp32s3-ota")]
pub mod ota;
#[cfg(feature = "power")]
pub mod power;
#[cfg(feature = "sensors")]
pub mod sensors;
#[cfg(feature = "esp32s3-trace")]
pub mod trace;
#[cfg(feature = "esp32s3-usb")]
pub mod usb;
#[cfg(feature = "wdt")]
pub mod wdt;
#[cfg(feature = "esp32s3-wifi")]
pub mod wifi;

#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
use core::cell::UnsafeCell;
#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
use core::mem::MaybeUninit;
#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
use core::sync::atomic::{AtomicBool, Ordering};
use defmt::info;
#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
use embassy_executor::SendSpawner;
use embassy_executor::Spawner;
#[cfg(feature = "esp32s3-wifi")]
use embassy_net::{Config as NetConfig, Runner as NetRunner, Stack, StackResources};
#[cfg(feature = "wdt")]
use embassy_time::Duration;
#[cfg(feature = "esp32s3-wifi")]
use esp_alloc as _;
use esp_bootloader_esp_idf as _;
#[cfg(any(feature = "power", feature = "esp32s3-full"))]
use esp_hal::analog::adc::{Adc, AdcCalCurve, AdcPin};
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
use esp_hal::interrupt::Priority;
#[cfg(any(feature = "wdt", feature = "esp32s3-trace", feature = "esp32s3-wifi"))]
use esp_hal::peripherals;
#[cfg(any(feature = "power", feature = "esp32s3-full"))]
use esp_hal::peripherals::{ADC1, GPIO1};
#[cfg(feature = "esp32s3-wifi")]
use esp_hal::rng::Rng;
#[cfg(feature = "wdt")]
use esp_hal::rtc_cntl::SocResetReason;
use esp_hal::time::Rate;
#[cfg(feature = "wdt")]
use esp_hal::timer::timg::{MwdtStage, TimerGroup, Wdt};
#[cfg(any(feature = "power", feature = "esp32s3-full"))]
use esp_hal::Blocking;
#[cfg(feature = "esp32s3-wifi")]
use esp_radio::wifi::sta::StationConfig;
#[cfg(feature = "esp32s3-wifi")]
use esp_radio::wifi::{
    AuthenticationMethodConfig, Config as WifiConfig, ControllerConfig, Interface as WifiInterface,
    WifiController,
};
#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
use esp_rtos::embassy::InterruptExecutor;
#[cfg(feature = "esp32s3-wifi")]
use static_cell::StaticCell;

use super::{BoardPeripherals, TrafficLight};

/// External status LED GPIO pin number (Appendix A.3: `GPIO4`).
pub const LED_PIN: u8 = 4;

/// Onboard `BOOT` button GPIO pin number (`GPIO0`, active-low with pull-up).
pub const BUTTON_PIN: u8 = 0;

/// Sensor `I2C0` SCL GPIO pin number (`GPIO9`).
pub const I2C_SCL_PIN: u8 = 9;

/// Sensor `I2C0` SDA GPIO pin number (`GPIO8`).
pub const I2C_SDA_PIN: u8 = 8;

// ─── Shared helpers across ESP32-S3 capability modules ───────────────────────

/// Perform an ESP32-S3 software system reset.
#[cfg(any(
    feature = "esp32s3-usb",
    feature = "esp32s3-ota",
    feature = "esp32s3-full"
))]
pub fn system_reset() -> ! {
    esp_hal::system::software_reset()
}

/// Calibrated 12-bit `ADC1` battery voltage reader on `GPIO1` (11 dB attenuation, 2:1 divider).
#[cfg(any(feature = "power", feature = "esp32s3-full"))]
pub struct BatteryAdc {
    adc: Adc<'static, ADC1<'static>, Blocking>,
    pin: AdcPin<GPIO1<'static>, ADC1<'static>, AdcCalCurve<ADC1<'static>>>,
}

#[cfg(any(feature = "power", feature = "esp32s3-full"))]
impl BatteryAdc {
    pub(crate) fn new(
        adc: Adc<'static, ADC1<'static>, Blocking>,
        pin: AdcPin<GPIO1<'static>, ADC1<'static>, AdcCalCurve<ADC1<'static>>>,
    ) -> Self {
        Self { adc, pin }
    }

    /// Sample `GPIO1` with 11 dB attenuation and Espressif curve calibration (2:1 divider).
    pub fn read_mv(&mut self) -> u16 {
        let mut sum: u32 = 0;
        for _ in 0..4 {
            sum += self.adc.read_blocking(&mut self.pin) as u32;
        }
        let pin_mv = sum / 4;
        (pin_mv * 2) as u16
    }
}

#[cfg(feature = "wdt")]
pub(crate) const DEFAULT_WDT_WINDOW: Duration = Duration::from_secs(8);

/// Survives software & watchdog resets (cleared only by power-on).
#[cfg(feature = "wdt")]
#[link_section = ".noinit"]
static mut LAST_STATE_CODE: u32 = 0;

/// Record the supervisor/machine state code into `.noinit` RAM across warm resets.
#[cfg(feature = "wdt")]
pub fn record_state_code(code: u32) {
    // SAFETY: Single-writer volatile update to `.noinit` diagnostic word from PRO core supervisor.
    unsafe {
        core::ptr::write_volatile(core::ptr::addr_of_mut!(LAST_STATE_CODE), code);
    }
}

/// Read the previous state code from `.noinit` RAM (returns `0` after power-on reset).
#[cfg(feature = "wdt")]
pub(crate) fn read_prev_state_code() -> u32 {
    if matches!(
        esp_hal::system::reset_reason(),
        Some(SocResetReason::ChipPowerOn)
    ) {
        0
    } else {
        // SAFETY: Single-reader volatile read at startup of `.noinit` diagnostic word.
        unsafe { core::ptr::read_volatile(core::ptr::addr_of!(LAST_STATE_CODE)) }
    }
}

/// Decode the ESP32-S3 hardware reset reason into a human-readable string.
#[cfg(feature = "wdt")]
pub fn read_and_clear_reset_cause() -> &'static str {
    match esp_hal::system::reset_reason() {
        Some(SocResetReason::ChipPowerOn) => "power-on reset",
        Some(SocResetReason::CoreSw) | Some(SocResetReason::CpuSw) => "software reset",
        Some(SocResetReason::CoreMwdt0) | Some(SocResetReason::CpuMwdt0) => {
            "TIMG0 MWDT watchdog reset"
        }
        Some(SocResetReason::CoreMwdt1) | Some(SocResetReason::CpuMwdt1) => {
            "TIMG1 MWDT watchdog reset"
        }
        Some(SocResetReason::CoreRtcWdt)
        | Some(SocResetReason::CpuRtcWdt)
        | Some(SocResetReason::SysRtcWdt) => "RTC watchdog reset",
        Some(SocResetReason::SysBrownOut) => "brown-out reset",
        Some(_) => "other reset",
        None => "unknown reset",
    }
}

#[cfg(feature = "wdt")]
pub(crate) fn init_timg0_wdt(
    timg0: peripherals::TIMG0<'static>,
) -> Wdt<peripherals::TIMG0<'static>> {
    let tg0 = TimerGroup::new(timg0);
    let mut wdt = tg0.wdt;
    wdt.set_timeout(MwdtStage::Stage0, esp_hal::time::Duration::from_secs(8));
    wdt.enable();
    wdt.feed();
    wdt
}

#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
struct HighExecSlot {
    init: AtomicBool,
    cell: UnsafeCell<MaybeUninit<InterruptExecutor<1>>>,
}

// SAFETY: Claimed at most once at startup via `init` before any `FROM_CPU_INTR1` ISR fires.
#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
unsafe impl Sync for HighExecSlot {}

#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
static EXECUTOR_HIGH: HighExecSlot = HighExecSlot {
    init: AtomicBool::new(false),
    cell: UnsafeCell::new(MaybeUninit::uninit()),
};

#[cfg(any(feature = "wdt", feature = "esp32s3-trace"))]
pub(crate) fn start_high_executor(intr1: peripherals::FROM_CPU_INTR1<'static>) -> SendSpawner {
    assert!(
        EXECUTOR_HIGH
            .init
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok(),
        "high-priority executor initialized twice"
    );
    // SAFETY: `EXECUTOR_HIGH` was atomically claimed once above before enabling the interrupt.
    let exec_high = unsafe {
        let ptr = EXECUTOR_HIGH.cell.get();
        (*ptr).write(InterruptExecutor::new(intr1));
        (*ptr).assume_init_mut()
    };
    exec_high.start(Priority::Priority2)
}

#[cfg(feature = "esp32s3-wifi")]
pub(crate) const DEFAULT_WIFI_SSID: &str = match option_env!("FLS_WIFI_SSID") {
    Some(v) => v,
    None => "fls-bench",
};

#[cfg(feature = "esp32s3-wifi")]
pub(crate) const DEFAULT_WIFI_PASS: &str = match option_env!("FLS_WIFI_PASS") {
    Some(v) => v,
    None => "fls-bench-pass",
};

#[cfg(feature = "esp32s3-wifi")]
pub(crate) fn init_wifi_net<const N: usize>(
    wifi_peri: peripherals::WIFI<'static>,
    ssid: &str,
    pass: &str,
    net_res_cell: &'static StaticCell<StackResources<N>>,
) -> (
    WifiController<'static>,
    NetRunner<'static, WifiInterface>,
    Stack<'static>,
) {
    let sta_cfg = StationConfig::default()
        .with_ssid(ssid.try_into().expect("valid WIFI_SSID"))
        .with_authentication(AuthenticationMethodConfig::Wpa2Personal(
            pass.try_into().expect("valid WIFI_PASS"),
        ));
    let ctrl_cfg = ControllerConfig::default().with_initial_config(WifiConfig::Station(sta_cfg));
    let controller = WifiController::new(wifi_peri, ctrl_cfg).expect("init WiFi controller");
    let net_iface = WifiInterface::station();

    let rng = Rng::new();
    let seed = ((rng.random() as u64) << 32) | (rng.random() as u64);
    let (stack, net_runner) = embassy_net::new(
        net_iface,
        NetConfig::dhcpv4(Default::default()),
        net_res_cell.init(StackResources::new()),
        seed,
    );

    (controller, net_runner, stack)
}

// ─── Base BSP entry point (Chapters 4–8) ────────────────────────────────────

/// Initialize ESP32-S3 clocks, `esp-rtos` timer driver, GPIO LED, button and traffic light,
/// and `I2C0` (400 kHz).
pub async fn init(_spawner: Spawner) -> BoardPeripherals {
    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = esp_hal::timer::timg::TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);

    let i2c = I2c::new(
        p.I2C0,
        I2cConfig::default().with_frequency(Rate::from_khz(400)),
    )
    .expect("configure esp32s3 i2c0")
    .with_scl(p.GPIO9)
    .with_sda(p.GPIO8)
    .into_async();

    let led = Output::new(p.GPIO4, Level::Low, OutputConfig::default());
    let button = Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up));
    let traffic_light = TrafficLight {
        red: Output::new(p.GPIO16, Level::Low, OutputConfig::default()),
        amber: Output::new(p.GPIO17, Level::Low, OutputConfig::default()),
        green: Output::new(p.GPIO18, Level::Low, OutputConfig::default()),
    };

    info!("[bsp] ESP32-S3 initialized");

    BoardPeripherals {
        led,
        button,
        i2c,
        traffic_light,
    }
}
