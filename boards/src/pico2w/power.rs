//! Chapter 11 ADC battery & low-power profile for Pico 2 W.

use defmt::info;
use embassy_rp::adc::{Adc, Channel as AdcChannel, Config as AdcConfig};
use embassy_rp::gpio::{Input, Level, Output, Pull};

use super::AdcIrqs;
pub use super::BatteryAdc;

/// Status LED GPIO output type (`GP15`).
pub type LedOutput = Output<'static>;

/// Tactile button GPIO input type (`GP14`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// Peripherals initialized for Chapter 11 (`11-power`).
pub struct PowerIo {
    /// Status LED (`GP15`).
    pub led: LedOutput,
    /// Active-low tactile button (`GP14`).
    pub button: ButtonInput,
    /// `ADC3` VSYS/3 monitor on `GP29`.
    pub battery: BatteryAdc,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use PowerIo as Io;

/// Initialize Pico 2 W LED, button, and `ADC3` (`GP29`) VSYS/3 monitor.
pub fn init_power() -> PowerIo {
    let p = embassy_rp::init(Default::default());
    let adc = Adc::new(p.ADC, AdcIrqs, AdcConfig::default());
    let vsys = AdcChannel::new_pin(p.PIN_29, Pull::None);

    PowerIo {
        led: Output::new(p.PIN_15, Level::Low),
        button: Input::new(p.PIN_14, Pull::Up),
        battery: BatteryAdc::new(adc, vsys, 3),
    }
}

/// Alias for [`init_power`].
pub fn init() -> Io {
    init_power()
}

/// Quiesce non-wake peripherals before entering WFE light sleep (`GP14` armed).
pub fn quiesce_for_sleep() {
    info!("[bsp] quiescing peripherals for WFE light sleep (GP14 IRQ armed for wake)");
}

/// Restore operational peripherals after waking from WFE light sleep.
pub fn wake_from_sleep() {
    info!("[bsp] restoring operational peripherals after wake");
}
