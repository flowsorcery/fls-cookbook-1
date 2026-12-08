//! Chapter 14 hardware `TIMG0` MWDT watchdog & priority-tier profile for ESP32-S3.

use embassy_executor::SendSpawner;
use embassy_time::Duration;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::peripherals::TIMG0;
use esp_hal::timer::timg::{TimerGroup, Wdt};

use super::{init_timg0_wdt, read_prev_state_code, start_high_executor, DEFAULT_WDT_WINDOW};
pub use super::{read_and_clear_reset_cause, record_state_code};

/// Status LED GPIO output type (`GPIO4`).
pub type LedOutput = Output<'static>;

/// Onboard `BOOT` button GPIO input type (`GPIO0`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// ESP32-S3 `TIMG0` Main Watchdog Timer handle.
pub type WatchdogHandle = Wdt<TIMG0<'static>>;

/// Watchdog timeout window (8 s).
pub const WDT_WINDOW: Duration = DEFAULT_WDT_WINDOW;

/// Peripherals initialized for Chapter 14 (`14-watchdogs`).
pub struct WdtIo {
    /// Status LED (`GPIO4`).
    pub led: LedOutput,
    /// Onboard `BOOT` button (`GPIO0`).
    pub button: ButtonInput,
    /// Armed `TIMG0` MWDT watchdog handle.
    pub wdt: WatchdogHandle,
    /// Spawner for the `FROM_CPU_INTR1 @ Priority2` high-priority interrupt executor.
    pub spawner_high: SendSpawner,
    /// Human-readable reset cause from `esp_hal::system::reset_reason()`.
    pub reset_cause: &'static str,
    /// Previous state code preserved across warm resets in `.noinit` RAM.
    pub prev_state_code: u32,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use WdtIo as Io;

/// Initialize ESP32-S3 `TIMG1` time driver, `TIMG0` MWDT (8 s), `FROM_CPU_INTR1 @ Priority2`,
/// LED, and `BOOT` button.
pub fn init_wdt() -> WdtIo {
    let reset_cause = read_and_clear_reset_cause();
    let prev_state_code = read_prev_state_code();

    let p = esp_hal::init(esp_hal::Config::default());

    let timg1 = TimerGroup::new(p.TIMG1);
    esp_rtos::start(timg1.timer0, p.FROM_CPU_INTR0);

    let wdt = init_timg0_wdt(p.TIMG0);
    let spawner_high = start_high_executor(p.FROM_CPU_INTR1);

    WdtIo {
        led: Output::new(p.GPIO4, Level::Low, OutputConfig::default()),
        button: Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up)),
        wdt,
        spawner_high,
        reset_cause,
        prev_state_code,
    }
}

/// Alias for [`init_wdt`].
pub fn init() -> Io {
    init_wdt()
}
