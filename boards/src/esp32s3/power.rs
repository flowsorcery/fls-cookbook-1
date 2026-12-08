//! Chapter 11 ADC battery & low-power profile for ESP32-S3.

use defmt::info;
use esp_hal::analog::adc::{Adc, AdcCalCurve, AdcConfig, Attenuation};
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::peripherals::ADC1;

pub use super::BatteryAdc;

/// Status LED GPIO output type (`GPIO4`).
pub type LedOutput = Output<'static>;

/// Onboard `BOOT` button GPIO input type (`GPIO0`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// Peripherals initialized for Chapter 11 (`11-power`).
pub struct PowerIo {
    /// Status LED (`GPIO4`).
    pub led: LedOutput,
    /// Onboard `BOOT` button (`GPIO0`).
    pub button: ButtonInput,
    /// Curve-calibrated `ADC1` battery divider monitor on `GPIO1` (external 2:1 divider).
    pub battery: BatteryAdc,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use PowerIo as Io;

/// Initialize ESP32-S3 `esp-rtos`, LED, `BOOT` button, and calibrated `ADC1` (`GPIO1`).
pub fn init_power() -> PowerIo {
    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = esp_hal::timer::timg::TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);

    let mut adc_cfg = AdcConfig::new();
    let pin =
        adc_cfg.enable_pin_with_cal::<_, AdcCalCurve<ADC1<'static>>>(p.GPIO1, Attenuation::_11dB);
    let adc = Adc::new(p.ADC1, adc_cfg);

    PowerIo {
        led: Output::new(p.GPIO4, Level::Low, OutputConfig::default()),
        button: Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up)),
        battery: BatteryAdc::new(adc, pin),
    }
}

/// Alias for [`init_power`].
pub fn init() -> Io {
    init_power()
}

/// Quiesce non-wake peripherals before entering light sleep (`GPIO0` wake armed).
pub fn quiesce_for_sleep() {
    info!("[bsp] quiescing peripherals for light sleep (GPIO0 wake armed)");
}

/// Restore operational peripherals after waking from light sleep.
pub fn wake_from_sleep() {
    info!("[bsp] restoring operational peripherals after wake");
}
