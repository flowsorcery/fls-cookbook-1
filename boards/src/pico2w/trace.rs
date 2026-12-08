//! Chapter 17 logic-analyzer trace & USB profiling profile for Pico 2 W.

use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::interrupt::{self, InterruptExt};
use embassy_rp::peripherals::USB;
use embassy_rp::usb::Driver;
use embassy_usb::class::cdc_acm::{Receiver as CdcRx, Sender as CdcTx, State as CdcState};
use embassy_usb::UsbDevice;
use static_cell::StaticCell;

use super::{init_single_cdc, UsbStaticBufs};

/// Status LED GPIO output type (`GP15`).
pub type LedOutput = Output<'static>;

/// Tactile button GPIO input type (`GP14`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// Logic-analyzer GPIO instrumentation pin type.
pub type TracePin = Output<'static>;

/// RP2350 USB CDC-ACM driver type.
pub type UsbDrv = Driver<'static, USB>;

static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
static CDC_STATE: StaticCell<CdcState<'static>> = StaticCell::new();

/// Four logic-analyzer instrumentation pins (`D0=GP10`, `D1=GP11`, `D2=GP12`, `D3=GP13`).
pub struct TracePins {
    /// Channel 0: raw button ISR/debounce bounce trace (`GP10`).
    pub d0_isr: TracePin,
    /// Channel 1: fast `InterruptExecutor` producer trace (`GP11`).
    pub d1_fast: TracePin,
    /// Channel 2: state-machine dispatch WCET trace (`GP12`).
    pub d2_machine: TracePin,
    /// Channel 3: telemetry report window trace (`GP13`).
    pub d3_telemetry: TracePin,
}

/// Peripherals initialized for Chapter 17 (`17-profiling`).
pub struct TraceIo {
    /// Status LED (`GP15`).
    pub led: LedOutput,
    /// Active-low tactile button (`GP14`).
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

/// Initialize RP2350 `SWI_IRQ_0 @ P1`, four trace pins (`GP10..GP13`), USB CDC-ACM, LED, and button.
pub fn init_trace() -> TraceIo {
    let p = embassy_rp::init(Default::default());
    interrupt::SWI_IRQ_0.set_priority(interrupt::Priority::P1);

    let (usb_dev, cdc_tx, cdc_rx) = init_single_cdc(
        p.USB,
        "Ch17 Profiling Lab",
        UsbStaticBufs {
            config_desc: &CONFIG_DESC,
            bos_desc: &BOS_DESC,
            control_buf: &CONTROL_BUF,
            cdc_state: &CDC_STATE,
        },
    );

    TraceIo {
        led: Output::new(p.PIN_15, Level::Low),
        button: Input::new(p.PIN_14, Pull::Up),
        trace: TracePins {
            d0_isr: Output::new(p.PIN_10, Level::Low),
            d1_fast: Output::new(p.PIN_11, Level::Low),
            d2_machine: Output::new(p.PIN_12, Level::Low),
            d3_telemetry: Output::new(p.PIN_13, Level::Low),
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
