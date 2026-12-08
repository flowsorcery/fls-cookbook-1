//! Chapter 17 logic-analyzer trace & USB-Serial-JTAG profiling profile for ESP32-S3.

use embassy_executor::SendSpawner;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::timer::timg::TimerGroup;
use esp_hal::usb::usb_serial_jtag::{UsbSerialJtag, UsbSerialJtagRx, UsbSerialJtagTx};

use super::start_high_executor;

/// Status LED GPIO output type (`GPIO4`).
pub type LedOutput = Output<'static>;

/// Onboard `BOOT` button GPIO input type (`GPIO0`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// Logic-analyzer GPIO instrumentation pin type.
pub type TracePin = Output<'static>;

/// Async USB-Serial-JTAG RX stream type.
pub type ConsoleRx = UsbSerialJtagRx<'static, esp_hal::Async>;

/// Async USB-Serial-JTAG TX stream type.
pub type ConsoleTx = UsbSerialJtagTx<'static, esp_hal::Async>;

/// Four logic-analyzer instrumentation pins (`D0=GPIO5`, `D1=GPIO6`, `D2=GPIO7`, `D3=GPIO15`).
pub struct TracePins {
    /// Channel 0: raw button bounce trace (`GPIO5`).
    pub d0_isr: TracePin,
    /// Channel 1: fast `InterruptExecutor` producer trace (`GPIO6`).
    pub d1_fast: TracePin,
    /// Channel 2: state-machine dispatch WCET trace (`GPIO7`).
    pub d2_machine: TracePin,
    /// Channel 3: telemetry report window trace (`GPIO15`).
    pub d3_telemetry: TracePin,
}

/// Peripherals initialized for Chapter 17 (`17-profiling`).
pub struct TraceIo {
    /// Status LED (`GPIO4`).
    pub led: LedOutput,
    /// Onboard `BOOT` button (`GPIO0`).
    pub button: ButtonInput,
    /// Four logic-analyzer trace pins.
    pub trace: TracePins,
    /// Spawner for the `FROM_CPU_INTR1 @ Priority2` high-priority interrupt executor.
    pub spawner_high: SendSpawner,
    /// USB-Serial-JTAG async RX handle.
    pub console_rx: ConsoleRx,
    /// USB-Serial-JTAG async TX handle.
    pub console_tx: ConsoleTx,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use TraceIo as Io;

/// Initialize ESP32-S3 `FROM_CPU_INTR1 @ Priority2`, trace pins (`GPIO5/6/7/15`), USB-Serial-JTAG,
/// LED, and button.
pub fn init_trace() -> TraceIo {
    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);

    let spawner_high = start_high_executor(p.FROM_CPU_INTR1);
    let (console_rx, console_tx) = UsbSerialJtag::new(p.USB_DEVICE).into_async().split();

    TraceIo {
        led: Output::new(p.GPIO4, Level::Low, OutputConfig::default()),
        button: Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up)),
        trace: TracePins {
            d0_isr: Output::new(p.GPIO5, Level::Low, OutputConfig::default()),
            d1_fast: Output::new(p.GPIO6, Level::Low, OutputConfig::default()),
            d2_machine: Output::new(p.GPIO7, Level::Low, OutputConfig::default()),
            d3_telemetry: Output::new(p.GPIO15, Level::Low, OutputConfig::default()),
        },
        spawner_high,
        console_rx,
        console_tx,
    }
}

/// Alias for [`init_trace`].
pub fn init() -> Io {
    init_trace()
}
