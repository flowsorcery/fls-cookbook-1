//! Chapter 17 logic-analyzer trace & USB profiling profile for Nucleo-U545RE.

use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::interrupt::{self, InterruptExt};
use embassy_stm32::mode::Async;
use embassy_stm32::peripherals::USB;
use embassy_stm32::usb::Driver;
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx, State as CdcState};
use embassy_usb::UsbDevice;
use static_cell::StaticCell;

use super::{init_single_cdc, usb_config_hsi48, Exti13Irqs, UsbSingleBufs};

/// Status LED GPIO output type (`PA5` / `LD2`).
pub type LedOutput = Output<'static>;

/// User button `B1` EXTI input type (`PC13` / `EXTI13`).
pub type ButtonInput = ExtiInput<'static, Async>;

/// Logic-analyzer GPIO instrumentation pin type.
pub type TracePin = Output<'static>;

/// STM32U5 native USB DRD FS driver type.
pub type UsbDrv = Driver<'static, USB>;

static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
static CDC_STATE: StaticCell<CdcState<'static>> = StaticCell::new();

/// Four logic-analyzer instrumentation pins (`D0=PB12`, `D1=PB13`, `D2=PB14`, `D3=PB15`).
pub struct TracePins {
    /// Channel 0: raw button EXTI/debounce bounce trace (`PB12`).
    pub d0_isr: TracePin,
    /// Channel 1: fast `InterruptExecutor` producer trace (`PB13`).
    pub d1_fast: TracePin,
    /// Channel 2: state-machine dispatch WCET trace (`PB14`).
    pub d2_machine: TracePin,
    /// Channel 3: telemetry report window trace (`PB15`).
    pub d3_telemetry: TracePin,
}

/// Peripherals initialized for Chapter 17 (`17-profiling`).
pub struct TraceIo {
    /// Status LED (`PA5`).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// Four logic-analyzer trace pins.
    pub trace: TracePins,
    /// USB device runner handle.
    pub usb_dev: UsbDevice<'static, UsbDrv>,
    /// CDC-ACM bulk IN sender.
    pub cdc_tx: CdcTx<'static, UsbDrv>,
    /// CDC-ACM bulk OUT receiver.
    pub cdc_rx: CdcRx<'static, UsbDrv>,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use TraceIo as Io;

/// Initialize Nucleo-U545RE `TIM7 @ P5`, trace pins (`PB12..PB15`), USB CDC-ACM, LED, and button.
pub fn init_trace() -> TraceIo {
    let p = embassy_stm32::init(usb_config_hsi48());
    interrupt::TIM7.set_priority(interrupt::Priority::P5);

    let (usb_dev, cdc_tx, cdc_rx) = init_single_cdc(
        p.USB,
        p.PA12,
        p.PA11,
        "Ch17 Profiling Lab",
        UsbSingleBufs {
            config_desc: &CONFIG_DESC,
            bos_desc: &BOS_DESC,
            control_buf: &CONTROL_BUF,
            cdc_state: &CDC_STATE,
        },
    );

    TraceIo {
        led: Output::new(p.PA5, Level::Low, Speed::Low),
        button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
        trace: TracePins {
            d0_isr: Output::new(p.PB12, Level::Low, Speed::VeryHigh),
            d1_fast: Output::new(p.PB13, Level::Low, Speed::VeryHigh),
            d2_machine: Output::new(p.PB14, Level::Low, Speed::VeryHigh),
            d3_telemetry: Output::new(p.PB15, Level::Low, Speed::VeryHigh),
        },
        usb_dev,
        cdc_tx,
        cdc_rx,
    }
}

/// Alias for [`init_trace`].
pub fn init() -> Io {
    init_trace()
}
