//! Chapter 19 full-system dual-core capstone profile for ESP32-S3.

use embassy_net::{Runner as NetRunner, Stack, StackResources};
use embassy_time::Duration;
use esp_bootloader_esp_idf::ota::OtaImageState;
use esp_bootloader_esp_idf::ota_updater::OtaUpdater;
use esp_bootloader_esp_idf::partitions::PARTITION_TABLE_MAX_LEN;
use esp_hal::analog::adc::{Adc, AdcCalCurve, AdcConfig, Attenuation};
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::peripherals::{ADC1, CPU_CTRL, FROM_CPU_INTR1, FROM_CPU_INTR2, TIMG0};
use esp_hal::time::Rate;
use esp_hal::timer::timg::{TimerGroup, Wdt};
use esp_hal::usb::usb_serial_jtag::{UsbSerialJtag, UsbSerialJtagRx, UsbSerialJtagTx};
use esp_radio::wifi::{Interface as WifiInterface, WifiController};
use esp_storage::FlashStorage;
use static_cell::StaticCell;

use super::{
    init_timg0_wdt, init_wifi_net, read_prev_state_code, DEFAULT_WDT_WINDOW, DEFAULT_WIFI_PASS,
    DEFAULT_WIFI_SSID,
};
pub use super::{read_and_clear_reset_cause, record_state_code, system_reset, BatteryAdc};

/// Watchdog timeout window (8 s).
pub const WDT_WINDOW: Duration = DEFAULT_WDT_WINDOW;

/// Status LED GPIO output type (`GPIO4`).
pub type LedOutput = Output<'static>;

/// Onboard `BOOT` button GPIO input type (`GPIO0`).
pub type ButtonInput = Input<'static>;

/// Logic-analyzer trace pin output type.
pub type TracePin = Output<'static>;

/// ESP32-S3 `TIMG0` Main Watchdog Timer handle.
pub type WatchdogHandle = Wdt<TIMG0<'static>>;

/// Async 400 kHz `I2C0` sensor bus type.
pub type SensorI2c = I2c<'static, esp_hal::Async>;

/// Async USB-Serial-JTAG RX stream type.
pub type ConsoleRx = UsbSerialJtagRx<'static, esp_hal::Async>;

/// Async USB-Serial-JTAG TX stream type.
pub type ConsoleTx = UsbSerialJtagTx<'static, esp_hal::Async>;

static NET_RESOURCES: StaticCell<StackResources<4>> = StaticCell::new();

/// Multicore-safe ESP-IDF OTA trial-boot commit handle (`multicore_auto_park()`).
pub struct OtaFlash {
    flash: FlashStorage<'static>,
}

impl OtaFlash {
    /// Mark a `PendingVerify` trial image as `Valid` (returns `true` if committed).
    pub fn mark_booted(&mut self) -> bool {
        let mut pt_buf = [0u8; PARTITION_TABLE_MAX_LEN];
        let Ok(mut ota) = OtaUpdater::new(&mut self.flash, &mut pt_buf) else {
            return false;
        };
        if matches!(ota.current_ota_state(), Ok(OtaImageState::PendingVerify)) {
            ota.set_current_ota_state(OtaImageState::Valid).is_ok()
        } else {
            false
        }
    }
}

/// Peripherals owned by PRO Core (Core 0) in Chapter 19 (`19-full-system`).
pub struct ProCoreIo {
    /// Status LED (`GPIO4`).
    pub led: LedOutput,
    /// Onboard `BOOT` button (`GPIO0`).
    pub button: ButtonInput,
    /// Supervisor dispatch WCET trace pin (`GPIO6`).
    pub d2_supervisor: TracePin,
    /// Async 400 kHz `I2C0` bus (`GPIO9` SCL, `GPIO8` SDA).
    pub i2c: SensorI2c,
    /// Calibrated `ADC1` battery divider monitor (`GPIO1`, external 2:1 divider).
    pub battery: BatteryAdc,
    /// Armed `TIMG0` MWDT watchdog handle.
    pub wdt: WatchdogHandle,
    /// Multicore-parked ESP-IDF OTA flash commit handle.
    pub ota: OtaFlash,
    /// `esp-radio` station controller handle.
    pub controller: WifiController<'static>,
    /// `embassy-net` DHCPv4 background runner.
    pub net_runner: NetRunner<'static, WifiInterface>,
    /// `embassy-net` TCP/IP stack handle.
    pub stack: Stack<'static>,
    /// USB-Serial-JTAG async RX handle.
    pub console_rx: ConsoleRx,
    /// USB-Serial-JTAG async TX handle.
    pub console_tx: ConsoleTx,
    /// `CPU_CTRL` token for `esp_rtos::start_second_core`.
    pub cpu_ctrl: CPU_CTRL<'static>,
    /// `FROM_CPU_INTR1` token for `esp_rtos::start_second_core`.
    pub intr1: FROM_CPU_INTR1<'static>,
    /// Human-readable reset cause captured at startup.
    pub reset_cause: &'static str,
    /// Previous supervisor state code preserved across warm resets in `.noinit` RAM.
    pub prev_state_code: u32,
}

/// Peripherals owned by APP Core (Core 1) in Chapter 19 (`19-full-system`).
pub struct AppCoreIo {
    /// APP-core fast-sampler trace pin (`GPIO5`).
    pub d3_fast: TracePin,
    /// `FROM_CPU_INTR2` token for APP-core `InterruptExecutor<2>`.
    pub intr2: FROM_CPU_INTR2<'static>,
}

/// Cross-board alias for [`ProCoreIo`].
pub use ProCoreIo as Core0Io;

/// Cross-board alias for [`AppCoreIo`].
pub use AppCoreIo as Core1Io;

/// Initialize the complete ESP32-S3 Chapter 19 hardware suite using `FLS_WIFI_*` credentials.
pub fn init_full() -> (ProCoreIo, AppCoreIo) {
    init_full_with_creds(DEFAULT_WIFI_SSID, DEFAULT_WIFI_PASS)
}

/// Initialize the complete ESP32-S3 Chapter 19 hardware suite with explicit WiFi credentials.
pub fn init_full_with_creds(ssid: &str, pass: &str) -> (ProCoreIo, AppCoreIo) {
    esp_alloc::heap_allocator!(size: 72 * 1024);

    let reset_cause = read_and_clear_reset_cause();
    let prev_state_code = read_prev_state_code();

    let p = esp_hal::init(esp_hal::Config::default());

    let timg1 = TimerGroup::new(p.TIMG1);
    esp_rtos::start(timg1.timer0, p.FROM_CPU_INTR0);

    let wdt = init_timg0_wdt(p.TIMG0);
    let (controller, net_runner, stack) = init_wifi_net(p.WIFI, ssid, pass, &NET_RESOURCES);

    let i2c = I2c::new(
        p.I2C0,
        I2cConfig::default().with_frequency(Rate::from_khz(400)),
    )
    .expect("i2c config")
    .with_scl(p.GPIO9)
    .with_sda(p.GPIO8)
    .into_async();

    let mut adc_cfg = AdcConfig::new();
    let adc_pin =
        adc_cfg.enable_pin_with_cal::<_, AdcCalCurve<ADC1<'static>>>(p.GPIO1, Attenuation::_11dB);
    let adc = Adc::new(p.ADC1, adc_cfg);
    let (console_rx, console_tx) = UsbSerialJtag::new(p.USB_DEVICE).into_async().split();

    (
        ProCoreIo {
            led: Output::new(p.GPIO4, Level::Low, OutputConfig::default()),
            button: Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up)),
            d2_supervisor: Output::new(p.GPIO6, Level::Low, OutputConfig::default()),
            i2c,
            battery: BatteryAdc::new(adc, adc_pin),
            wdt,
            ota: OtaFlash {
                flash: FlashStorage::new(p.FLASH).multicore_auto_park(),
            },
            controller,
            net_runner,
            stack,
            console_rx,
            console_tx,
            cpu_ctrl: p.CPU_CTRL,
            intr1: p.FROM_CPU_INTR1,
            reset_cause,
            prev_state_code,
        },
        AppCoreIo {
            d3_fast: Output::new(p.GPIO5, Level::Low, OutputConfig::default()),
            intr2: p.FROM_CPU_INTR2,
        },
    )
}

/// Alias for [`init_full`].
pub fn init() -> (ProCoreIo, AppCoreIo) {
    init_full()
}
