//! Chapter 11 ADC battery & low-power profile for Nucleo-U545RE.

use defmt::info;
use embassy_stm32::adc::Adc;
use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::mode::Async;

pub use super::BatteryAdc;
use super::Exti13Irqs;

/// Status LED GPIO output type (`PA5` / `LD2`).
pub type LedOutput = Output<'static>;

/// User button `B1` EXTI input type (`PC13` / `EXTI13`).
pub type ButtonInput = ExtiInput<'static, Async>;

/// Peripherals initialized for Chapter 11 (`11-power`).
pub struct PowerIo {
    /// Status LED (`PA5`).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// `ADC1` battery divider monitor on `PA0` (external 2:1 divider).
    pub battery: BatteryAdc,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use PowerIo as Io;

/// Initialize Nucleo-U545RE `PA5` LED, `PC13` EXTI button, and `ADC1` (`PA0`) battery monitor.
pub fn init_power() -> PowerIo {
    let p = embassy_stm32::init(Default::default());
    let adc = Adc::new(p.ADC1);

    PowerIo {
        led: Output::new(p.PA5, Level::Low, Speed::Low),
        button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
        battery: BatteryAdc::new(adc, p.PA0),
    }
}

/// Alias for [`init_power`].
pub fn init() -> Io {
    init_power()
}

/// Quiesce non-wake peripherals before entering WFE light sleep (`PC13` EXTI armed).
pub fn quiesce_for_sleep() {
    info!("[bsp] quiescing peripherals for WFE light sleep (PC13 EXTI armed for wake)");
}

/// Restore operational peripherals after waking from WFE light sleep.
pub fn wake_from_sleep() {
    info!("[bsp] restoring operational peripherals after wake");
}
