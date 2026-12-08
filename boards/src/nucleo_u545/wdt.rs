//! Chapter 14 hardware `IWDG` watchdog & priority-tier profile for Nucleo-U545RE.

use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::interrupt::{self, InterruptExt};
use embassy_stm32::mode::Async;
use embassy_stm32::peripherals::IWDG;
use embassy_stm32::wdg::IndependentWatchdog;
use embassy_time::Duration;

pub use super::read_and_clear_reset_cause;
use super::{Exti13Irqs, DEFAULT_WDT_WINDOW};

/// Status LED GPIO output type (`PA5` / `LD2`).
pub type LedOutput = Output<'static>;

/// User button `B1` EXTI input type (`PC13` / `EXTI13`).
pub type ButtonInput = ExtiInput<'static, Async>;

/// STM32U5 Independent Watchdog peripheral handle.
pub type WatchdogHandle = IndependentWatchdog<'static, IWDG>;

/// Watchdog timeout window (8 s).
pub const WDT_WINDOW: Duration = DEFAULT_WDT_WINDOW;

/// Peripherals initialized for Chapter 14 (`14-watchdogs`).
pub struct WdtIo {
    /// Status LED (`PA5`).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// Unleashed STM32U5 `IWDG` watchdog handle.
    pub wdt: WatchdogHandle,
    /// Reset cause decoded from `RCC.csr` before clearing flags.
    pub reset_cause: &'static str,
    /// Placeholder state code (`0`, STM32U545 relies on `RCC.csr` reset flags here).
    pub prev_state_code: u32,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use WdtIo as Io;

/// Initialize Nucleo-U545RE `IWDG` (8 s), `TIM7 @ P5`, `PA5` LED, and `PC13` button.
pub fn init_wdt() -> WdtIo {
    let p = embassy_stm32::init(Default::default());
    let reset_cause = read_and_clear_reset_cause();

    let mut wdt = IndependentWatchdog::new(p.IWDG, 8_000_000);
    wdt.unleash();

    interrupt::TIM7.set_priority(interrupt::Priority::P5);

    WdtIo {
        led: Output::new(p.PA5, Level::Low, Speed::Low),
        button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
        wdt,
        reset_cause,
        prev_state_code: 0,
    }
}

/// Alias for [`init_wdt`].
pub fn init() -> Io {
    init_wdt()
}
