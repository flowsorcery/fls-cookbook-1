//! Chapter 15 dual-core RP2350 profile (`CORE0` + `CORE1` partitioned hardware).

use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::peripherals::CORE1;
use embassy_rp::Peri;

/// Status LED GPIO output type (`GP15`, Core 0).
pub type LedOutput = Output<'static>;

/// Tactile button GPIO input type (`GP14`, Core 0).
pub type ButtonInput = Input<'static>;

/// GPIO probe output type for logic-analyzer hop-latency measurements.
pub type ProbePin = Output<'static>;

/// Peripherals owned exclusively by Core 0 in Chapter 15 (`15-multicore`).
pub struct Core0Io {
    /// Status LED (`GP15`).
    pub led: LedOutput,
    /// Active-low tactile button (`GP14`).
    pub button: ButtonInput,
    /// Core 0 supervisor hop-latency probe pin (`GP17`).
    pub pin_hop: ProbePin,
    /// Peripheral token passed to `embassy_rp::multicore::spawn_core1`.
    pub core1: Peri<'static, CORE1>,
}

/// Peripherals owned exclusively by Core 1 in Chapter 15 (`15-multicore`).
pub struct Core1Io {
    /// Core 1 fast-sampler send probe pin (`GP16`).
    pub pin_send: ProbePin,
}

/// Initialize RP2350 and return per-core partitioned `(Core0Io, Core1Io)` handles.
pub fn init_multicore() -> (Core0Io, Core1Io) {
    let p = embassy_rp::init(Default::default());

    (
        Core0Io {
            led: Output::new(p.PIN_15, Level::Low),
            button: Input::new(p.PIN_14, Pull::Up),
            pin_hop: Output::new(p.PIN_17, Level::Low),
            core1: p.CORE1,
        },
        Core1Io {
            pin_send: Output::new(p.PIN_16, Level::Low),
        },
    )
}

/// Alias for [`init_multicore`].
pub fn init() -> (Core0Io, Core1Io) {
    init_multicore()
}
