//! Chapter 15 dual-core Xtensa LX7 profile (`PRO` Core 0 + `APP` Core 1) for ESP32-S3.

use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::peripherals::{CPU_CTRL, FROM_CPU_INTR1, FROM_CPU_INTR2};
use esp_hal::timer::timg::TimerGroup;

/// Status LED GPIO output type (`GPIO4`, PRO core).
pub type LedOutput = Output<'static>;

/// Onboard `BOOT` button GPIO input type (`GPIO0`, PRO core).
pub type ButtonInput = Input<'static>;

/// GPIO probe output type for logic-analyzer hop-latency measurements.
pub type ProbePin = Output<'static>;

/// Peripherals owned exclusively by PRO Core (Core 0) in Chapter 15 (`15-multicore`).
pub struct ProCoreIo {
    /// Status LED (`GPIO4`).
    pub led: LedOutput,
    /// Onboard `BOOT` button (`GPIO0`).
    pub button: ButtonInput,
    /// PRO-core supervisor hop-latency probe pin (`GPIO6`).
    pub pin_hop: ProbePin,
    /// `CPU_CTRL` peripheral token passed to `esp_rtos::start_second_core`.
    pub cpu_ctrl: CPU_CTRL<'static>,
    /// `FROM_CPU_INTR1` peripheral token passed to `esp_rtos::start_second_core`.
    pub intr1: FROM_CPU_INTR1<'static>,
}

/// Peripherals owned exclusively by APP Core (Core 1) in Chapter 15 (`15-multicore`).
pub struct AppCoreIo {
    /// APP-core fast-sampler send probe pin (`GPIO5`).
    pub pin_send: ProbePin,
    /// `FROM_CPU_INTR2` token for APP-core `InterruptExecutor<2>`.
    pub intr2: FROM_CPU_INTR2<'static>,
}

/// Cross-board alias for [`ProCoreIo`].
pub use ProCoreIo as Core0Io;

/// Cross-board alias for [`AppCoreIo`].
pub use AppCoreIo as Core1Io;

/// Initialize ESP32-S3 `esp-rtos` and return per-core `(ProCoreIo, AppCoreIo)` handles.
pub fn init_multicore() -> (ProCoreIo, AppCoreIo) {
    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);

    (
        ProCoreIo {
            led: Output::new(p.GPIO4, Level::Low, OutputConfig::default()),
            button: Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up)),
            pin_hop: Output::new(p.GPIO6, Level::Low, OutputConfig::default()),
            cpu_ctrl: p.CPU_CTRL,
            intr1: p.FROM_CPU_INTR1,
        },
        AppCoreIo {
            pin_send: Output::new(p.GPIO5, Level::Low, OutputConfig::default()),
            intr2: p.FROM_CPU_INTR2,
        },
    )
}

/// Alias for [`init_multicore`].
pub fn init() -> (ProCoreIo, AppCoreIo) {
    init_multicore()
}
