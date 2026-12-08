//! Chapter 14 hardware watchdog & priority-tier profile for Pico 2 W.

use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::interrupt::{self, InterruptExt};
use embassy_rp::watchdog::Watchdog;
use embassy_time::Duration;

use super::{init_watchdog, DEFAULT_WDT_WINDOW};

/// Status LED GPIO output type (`GP15`).
pub type LedOutput = Output<'static>;

/// Tactile button GPIO input type (`GP14`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// RP2350 hardware watchdog peripheral handle.
pub type WatchdogHandle = Watchdog;

/// Watchdog timeout window (8 s, well under RP2350's 16.7 s ceiling).
pub const WDT_WINDOW: Duration = DEFAULT_WDT_WINDOW;

/// Peripherals initialized for Chapter 14 (`14-watchdogs`).
pub struct WdtIo {
    /// Status LED (`GP15`).
    pub led: LedOutput,
    /// Active-low tactile button (`GP14`).
    pub button: ButtonInput,
    /// Armed RP2350 hardware watchdog handle.
    pub wdt: WatchdogHandle,
    /// Human-readable reset reason captured from the watchdog before arming.
    pub reset_cause: &'static str,
    /// Previous supervisor state code preserved in `WATCHDOG.scratch[0]`.
    pub prev_state_code: u32,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use WdtIo as Io;

/// Initialize RP2350 clocks, watchdog (`WDT_WINDOW`), `SWI_IRQ_0 @ P1`, LED, and button.
pub fn init_wdt() -> WdtIo {
    let p = embassy_rp::init(Default::default());
    let (wdt, reset_cause, prev_state_code) = init_watchdog(p.WATCHDOG, WDT_WINDOW);

    interrupt::SWI_IRQ_0.set_priority(interrupt::Priority::P1);

    WdtIo {
        led: Output::new(p.PIN_15, Level::Low),
        button: Input::new(p.PIN_14, Pull::Up),
        wdt,
        reset_cause,
        prev_state_code,
    }
}

/// Alias for [`init_wdt`].
pub fn init() -> Io {
    init_wdt()
}
