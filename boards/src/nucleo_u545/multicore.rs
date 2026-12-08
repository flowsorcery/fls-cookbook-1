//! Chapter 15 single-core dual-domain priority-partitioned profile for Nucleo-U545RE.

use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::interrupt::{self, InterruptExt};
use embassy_stm32::mode::Async;

use super::Exti13Irqs;

/// Status LED GPIO output type (`PA5` / `LD2`).
pub type LedOutput = Output<'static>;

/// User button `B1` EXTI input type (`PC13` / `EXTI13`).
pub type ButtonInput = ExtiInput<'static, Async>;

/// GPIO probe output type for logic-analyzer hop-latency measurements.
pub type ProbePin = Output<'static>;

/// Peripherals owned by Domain 0 (thread executor @ `P15`) in Chapter 15 (`15-multicore`).
pub struct Domain0Io {
    /// Status LED (`PA5`).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// Domain 0 supervisor hop-latency probe pin (`PA7`).
    pub pin_hop: ProbePin,
}

/// Peripherals owned by Domain 1 (`TIM7` interrupt executor @ `P5`) in Chapter 15 (`15-multicore`).
pub struct Domain1Io {
    /// Domain 1 fast-sampler send probe pin (`PA6`).
    pub pin_send: ProbePin,
}

/// Cross-board alias for [`Domain0Io`].
pub use Domain0Io as Core0Io;

/// Cross-board alias for [`Domain1Io`].
pub use Domain1Io as Core1Io;

/// Initialize Nucleo-U545RE (`TIM7 @ P5`) and return partitioned `(Domain0Io, Domain1Io)` handles.
pub fn init_multicore() -> (Domain0Io, Domain1Io) {
    let p = embassy_stm32::init(Default::default());
    interrupt::TIM7.set_priority(interrupt::Priority::P5);

    (
        Domain0Io {
            led: Output::new(p.PA5, Level::Low, Speed::Low),
            button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
            pin_hop: Output::new(p.PA7, Level::Low, Speed::VeryHigh),
        },
        Domain1Io {
            pin_send: Output::new(p.PA6, Level::Low, Speed::VeryHigh),
        },
    )
}

/// Alias for [`init_multicore`].
pub fn init() -> (Domain0Io, Domain1Io) {
    init_multicore()
}
