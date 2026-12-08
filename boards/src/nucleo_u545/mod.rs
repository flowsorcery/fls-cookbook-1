//! ST Nucleo-U545RE-Q (STM32U545RE, Cortex-M33) — `embassy-stm32`.
//!
//! # Canonical Pin Map (Chapters 4–19)
//! - Traffic light (`05-statig-basics`, external LEDs + 330R): `PB10` (red), `PB5` (amber),
//!   `PA8` (green)
//! - Status LED: `PA5` (`LD2`) when `SPI1` is unused; moves to `PB0` in `09-sensors`
//!   and `--features nucleo-wifi` because `PA5` is `SPI1_SCK`
//! - User button `B1`: `PC13` (`EXTI13`, active-low with internal pull-up)
//! - Sensor `I2C1` (400 kHz, `GPDMA1_CH0`/`CH1`, BME280 @ `0x76`): `PB8` (SCL), `PB9` (SDA)
//! - Sensor `SPI1` (`09-sensors`, `GPDMA1_CH2`/`CH3`): `PA5` (SCK), `PA7` (MOSI), `PA6` (MISO),
//!   `PB6` (W25Q flash CS @ 24 MHz Mode 0), `PC7` (LIS3DH accel CS @ 4 MHz Mode 3)
//! - X-NUCLEO-67W61M1 (`nucleo-wifi`, blocking `SPI1`): `PA5` (SCK), `PA7` (MOSI), `PA6` (MISO),
//!   `PC9` (CS), `PB3` (`EXTI3`, RDY), `PB4` (CHIP_EN)
//! - Battery ADC (`11-power`, `19-full-system`): `PA0` (`ADC1`, external 2:1 divider)
//! - Native USB DRD FS (`nucleo-usb`, `Iclksel::HSI48`): `PA12` (DP), `PA11` (DM)
//! - Hardware `RNG` (`13-tls-mqtt` USB bridge): `peripherals::RNG`
//! - Trace / hop-latency probe pins:
//!   - `15-multicore`: `PA6` (`pin_send`, Domain 1), `PA7` (`pin_hop`, Domain 0)
//!   - `17-profiling`: `PB12` (`d0_isr`), `PB13` (`d1_fast`), `PB14` (`d2_machine`), `PB15` (`d3_telemetry`)
//!   - `19-full-system`: `PB14` (`d2_supervisor`), `PB15` (`d3_fast`)
//! - Borrowed high-priority `InterruptExecutor` vector: `TIM7` @ `P5`
//! - Independent watchdog (`IWDG`, 8 s window) + dual-bank flash OTA (`STATE @ 0x06000`, `DFU @ 0x40000`)

#[cfg(feature = "nucleo-full")]
pub mod full;
#[cfg(feature = "multicore")]
pub mod multicore;
#[cfg(feature = "nucleo-ota")]
pub mod ota;
#[cfg(feature = "power")]
pub mod power;
#[cfg(feature = "sensors")]
pub mod sensors;
#[cfg(feature = "nucleo-trace")]
pub mod trace;
#[cfg(feature = "nucleo-usb")]
pub mod usb;
#[cfg(feature = "wdt")]
pub mod wdt;
#[cfg(any(feature = "nucleo-wifi", feature = "nucleo-usb"))]
pub mod wifi;

#[cfg(feature = "nucleo-ota")]
use core::cell::RefCell;
use cortex_m as _;
use defmt::info;
#[cfg(feature = "nucleo-ota")]
use embassy_boot_stm32::{AlignedBuffer, BlockingFirmwareUpdater, FirmwareUpdaterConfig};
#[cfg(feature = "nucleo-ota")]
use embassy_embedded_hal::flash::partition::BlockingPartition;
use embassy_executor::Spawner;
#[cfg(any(feature = "power", feature = "nucleo-full"))]
use embassy_stm32::adc::{Adc, SampleTime};
use embassy_stm32::exti::{self, ExtiInput};
#[cfg(feature = "nucleo-ota")]
use embassy_stm32::flash::{Blocking, Flash, WRITE_SIZE};
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::i2c::{self, Config as I2cConfig, I2c};
#[cfg(feature = "nucleo-wifi")]
use embassy_stm32::mode::Async;
#[cfg(feature = "wdt")]
use embassy_stm32::pac;
#[cfg(feature = "nucleo-usb")]
use embassy_stm32::peripherals;
#[cfg(any(feature = "power", feature = "nucleo-full"))]
use embassy_stm32::peripherals::{ADC1, PA0};
#[cfg(feature = "nucleo-usb")]
use embassy_stm32::rcc::mux::Iclksel;
#[cfg(feature = "nucleo-usb")]
use embassy_stm32::rng;
#[cfg(feature = "nucleo-wifi")]
use embassy_stm32::spi::{Config as SpiConfig, Spi};
use embassy_stm32::time::Hertz;
#[cfg(feature = "nucleo-usb")]
use embassy_stm32::usb::{self as stm32_usb, Driver as UsbDriver};
#[cfg(any(
    feature = "power",
    feature = "nucleo-full",
    feature = "nucleo-usb",
    feature = "nucleo-wifi"
))]
use embassy_stm32::Peri;
#[cfg(feature = "nucleo-ota")]
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
#[cfg(feature = "nucleo-ota")]
use embassy_sync::blocking_mutex::Mutex as BlockingMutex;
#[cfg(feature = "wdt")]
use embassy_time::Duration;
#[cfg(feature = "nucleo-wifi")]
use embassy_time::Timer;
#[cfg(feature = "nucleo-usb")]
use embassy_usb::class::cdc_acm::{
    CdcAcmClass, Receiver as CdcRx, Sender as CdcTx, State as CdcState,
};
#[cfg(feature = "nucleo-usb")]
use embassy_usb::{Builder, Config as UsbConfig, UsbDevice};
#[cfg(any(feature = "nucleo-usb", feature = "nucleo-ota"))]
use static_cell::StaticCell;

use super::{BoardPeripherals, TrafficLight};

// ─── Single board-level IRQ bindings (collision-free across all profiles) ───

embassy_stm32::bind_interrupts!(pub(crate) struct Exti13Irqs {
    EXTI13 => exti::InterruptHandler<embassy_stm32::interrupt::typelevel::EXTI13>;
});

embassy_stm32::bind_interrupts!(pub(crate) struct I2c1Irqs {
    I2C1_EV => i2c::EventInterruptHandler<embassy_stm32::peripherals::I2C1>;
    I2C1_ER => i2c::ErrorInterruptHandler<embassy_stm32::peripherals::I2C1>;
    GPDMA1_CHANNEL0 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH0>;
    GPDMA1_CHANNEL1 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH1>;
});

#[cfg(feature = "sensors")]
embassy_stm32::bind_interrupts!(pub(crate) struct Spi1DmaIrqs {
    GPDMA1_CHANNEL2 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH2>;
    GPDMA1_CHANNEL3 => embassy_stm32::dma::InterruptHandler<embassy_stm32::peripherals::GPDMA1_CH3>;
});

#[cfg(feature = "nucleo-usb")]
embassy_stm32::bind_interrupts!(pub(crate) struct UsbIrqs {
    USB => stm32_usb::InterruptHandler<peripherals::USB>;
});

#[cfg(feature = "nucleo-usb")]
embassy_stm32::bind_interrupts!(pub(crate) struct RngIrqs {
    RNG => rng::InterruptHandler<peripherals::RNG>;
});

#[cfg(feature = "nucleo-wifi")]
embassy_stm32::bind_interrupts!(pub(crate) struct Exti3Irqs {
    EXTI3 => exti::InterruptHandler<embassy_stm32::interrupt::typelevel::EXTI3>;
});

// ─── Shared heap + W61 driver (when `nucleo-wifi` is active) ────────────────

#[cfg(feature = "nucleo-wifi")]
pub(crate) mod heap {
    use core::sync::atomic::{AtomicBool, Ordering};
    use embedded_alloc::TlsfHeap as Heap;

    #[global_allocator]
    static HEAP: Heap = Heap::empty();
    static mut HEAP_MEM: [u8; 32 * 1024] = [0; 32 * 1024];
    static INIT_DONE: AtomicBool = AtomicBool::new(false);

    pub fn init() {
        if INIT_DONE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            // SAFETY: Guarded by `INIT_DONE` and called once during startup before any allocation.
            unsafe {
                HEAP.init(core::ptr::addr_of_mut!(HEAP_MEM) as usize, 32 * 1024);
            }
        }
    }
}

/// Blocking SPI + EXTI3 hardware transport for the ST X-NUCLEO-67W61M1 (`ST67W611M1`) WiFi shield.
#[cfg(feature = "nucleo-wifi")]
pub struct W61Spi {
    spi: Spi<'static, embassy_stm32::mode::Blocking, embassy_stm32::spi::mode::Master>,
    cs: Output<'static>,
    rdy: ExtiInput<'static, Async>,
    en: Output<'static>,
}

#[cfg(feature = "nucleo-wifi")]
impl W61Spi {
    /// Pulse `CHIP_EN` (`PB4`) low then high to hardware-reset the ST67W611M1 module.
    pub async fn reset_pulse(&mut self) {
        self.en.set_low();
        Timer::after_millis(50).await;
        self.en.set_high();
        Timer::after_millis(250).await;
    }
}

#[cfg(feature = "nucleo-wifi")]
impl w61::spisync::RawSpi for W61Spi {
    type Error = embassy_stm32::spi::Error;

    async fn txrx(&mut self, tx: &[u8], rx: &mut [u8]) -> Result<(), Self::Error> {
        self.spi.blocking_transfer(rx, tx)
    }

    async fn wait_rdy(&mut self) -> Result<(), Self::Error> {
        if self.rdy.is_high() {
            return Ok(());
        }
        self.rdy.wait_for_rising_edge().await;
        Ok(())
    }

    async fn wait_hdr_ack(&mut self) -> Result<(), Self::Error> {
        if self.rdy.is_low() {
            return Ok(());
        }
        self.rdy.wait_for_falling_edge().await;
        Ok(())
    }

    fn is_ready(&self) -> bool {
        self.rdy.is_high()
    }

    fn set_cs(&mut self, on: bool) {
        if on {
            self.cs.set_low();
        } else {
            self.cs.set_high();
        }
    }
}

#[cfg(feature = "nucleo-wifi")]
pub(crate) fn init_w61_spi(
    spi1: Peri<'static, embassy_stm32::peripherals::SPI1>,
    pa5: Peri<'static, embassy_stm32::peripherals::PA5>,
    pa7: Peri<'static, embassy_stm32::peripherals::PA7>,
    pa6: Peri<'static, embassy_stm32::peripherals::PA6>,
    pc9: Peri<'static, embassy_stm32::peripherals::PC9>,
    pb3: Peri<'static, embassy_stm32::peripherals::PB3>,
    exti3: Peri<'static, embassy_stm32::peripherals::EXTI3>,
    pb4: Peri<'static, embassy_stm32::peripherals::PB4>,
) -> W61Spi {
    let spi = Spi::new_blocking(spi1, pa5, pa7, pa6, SpiConfig::default());
    let cs = Output::new(pc9, Level::High, Speed::VeryHigh);
    let rdy = ExtiInput::new(pb3, exti3, Pull::Down, Exti3Irqs);
    let en = Output::new(pb4, Level::Low, Speed::Low);
    W61Spi { spi, cs, rdy, en }
}

// ─── Shared helpers across Nucleo capability modules ─────────────────────────

/// Perform an STM32U545 Cortex-M33 software system reset.
#[cfg(any(
    feature = "nucleo-usb",
    feature = "nucleo-ota",
    feature = "nucleo-full"
))]
pub fn system_reset() -> ! {
    cortex_m::peripheral::SCB::sys_reset()
}

/// 12-bit `ADC1` battery voltage reader on `PA0` (external 2:1 divider).
#[cfg(any(feature = "power", feature = "nucleo-full"))]
pub struct BatteryAdc {
    adc: Adc<'static, ADC1>,
    pin: Peri<'static, PA0>,
}

#[cfg(any(feature = "power", feature = "nucleo-full"))]
impl BatteryAdc {
    pub(crate) fn new(adc: Adc<'static, ADC1>, pin: Peri<'static, PA0>) -> Self {
        Self { adc, pin }
    }

    /// Sample `PA0` through a 2:1 resistor divider (4-sample average, integer millivolt math).
    pub fn read_mv(&mut self) -> u16 {
        let mut sum: u32 = 0;
        for _ in 0..4 {
            sum += self
                .adc
                .blocking_read(&mut self.pin, SampleTime::CYCLES160_5) as u32;
        }
        let avg = sum / 4;
        ((avg * 3300 * 2) / 4095) as u16
    }
}

#[cfg(feature = "wdt")]
pub(crate) const DEFAULT_WDT_WINDOW: Duration = Duration::from_secs(8);

/// Read STM32U5 `RCC.csr` reset flags and clear them via `RMVF`.
#[cfg(feature = "wdt")]
pub fn read_and_clear_reset_cause() -> &'static str {
    let csr = pac::RCC.csr().read();
    let cause = if csr.iwdgrstf() {
        "IWDG watchdog reset"
    } else if csr.wwdgrstf() {
        "WWDG watchdog reset"
    } else if csr.sftrstf() {
        "software reset"
    } else if csr.borrstf() {
        "power-on / brown-out reset"
    } else if csr.pinrstf() {
        "NRST pin reset"
    } else {
        "unknown reset"
    };
    pac::RCC.csr().modify(|w| w.set_rmvf(true));
    cause
}

#[cfg(feature = "nucleo-usb")]
pub(crate) fn usb_config_hsi48() -> embassy_stm32::Config {
    let mut cfg = board_config();
    cfg.rcc.mux.iclksel = Iclksel::HSI48;
    cfg
}

#[cfg(feature = "nucleo-usb")]
pub(crate) struct UsbSingleBufs {
    pub config_desc: &'static StaticCell<[u8; 256]>,
    pub bos_desc: &'static StaticCell<[u8; 256]>,
    pub control_buf: &'static StaticCell<[u8; 64]>,
    pub cdc_state: &'static StaticCell<CdcState<'static>>,
}

#[cfg(feature = "nucleo-usb")]
pub(crate) fn init_single_cdc(
    usb_peri: Peri<'static, peripherals::USB>,
    pa12: Peri<'static, peripherals::PA12>,
    pa11: Peri<'static, peripherals::PA11>,
    product: &'static str,
    bufs: UsbSingleBufs,
) -> (
    UsbDevice<'static, UsbDriver<'static, peripherals::USB>>,
    CdcTx<'static, UsbDriver<'static, peripherals::USB>>,
    CdcRx<'static, UsbDriver<'static, peripherals::USB>>,
) {
    let driver = UsbDriver::new(usb_peri, UsbIrqs, pa12, pa11);
    let mut usb_cfg = UsbConfig::new(0xc0de, 0xcafe);
    usb_cfg.manufacturer = Some("Embedded Rust Cookbook");
    usb_cfg.product = Some(product);
    let mut builder = Builder::new(
        driver,
        usb_cfg,
        bufs.config_desc.init([0; 256]),
        bufs.bos_desc.init([0; 256]),
        &mut [],
        bufs.control_buf.init([0; 64]),
    );
    let cdc = CdcAcmClass::new(&mut builder, bufs.cdc_state.init(CdcState::new()), 64);
    let (cdc_tx, cdc_rx) = cdc.split();
    (builder.build(), cdc_tx, cdc_rx)
}

#[cfg(feature = "nucleo-usb")]
pub(crate) struct UsbCompositeBufs {
    pub config_desc: &'static StaticCell<[u8; 512]>,
    pub bos_desc: &'static StaticCell<[u8; 256]>,
    pub control_buf: &'static StaticCell<[u8; 64]>,
    pub cli_state: &'static StaticCell<CdcState<'static>>,
    pub net_state: &'static StaticCell<CdcState<'static>>,
}

#[cfg(feature = "nucleo-usb")]
#[allow(clippy::type_complexity)]
pub(crate) fn init_composite_cdc(
    usb_peri: Peri<'static, peripherals::USB>,
    pa12: Peri<'static, peripherals::PA12>,
    pa11: Peri<'static, peripherals::PA11>,
    product: &'static str,
    bufs: UsbCompositeBufs,
) -> (
    UsbDevice<'static, UsbDriver<'static, peripherals::USB>>,
    CdcTx<'static, UsbDriver<'static, peripherals::USB>>,
    CdcRx<'static, UsbDriver<'static, peripherals::USB>>,
    CdcTx<'static, UsbDriver<'static, peripherals::USB>>,
    CdcRx<'static, UsbDriver<'static, peripherals::USB>>,
) {
    let driver = UsbDriver::new(usb_peri, UsbIrqs, pa12, pa11);
    let mut usb_cfg = UsbConfig::new(0xc0de, 0xcafe);
    usb_cfg.manufacturer = Some("Embedded Rust Cookbook");
    usb_cfg.product = Some(product);
    usb_cfg.composite_with_iads = true;

    let mut builder = Builder::new(
        driver,
        usb_cfg,
        bufs.config_desc.init([0; 512]),
        bufs.bos_desc.init([0; 256]),
        &mut [],
        bufs.control_buf.init([0; 64]),
    );
    let cli = CdcAcmClass::new(&mut builder, bufs.cli_state.init(CdcState::new()), 64);
    let net = CdcAcmClass::new(&mut builder, bufs.net_state.init(CdcState::new()), 64);
    let (cli_tx, cli_rx) = cli.split();
    let (net_tx, net_rx) = net.split();
    (builder.build(), cli_tx, cli_rx, net_tx, net_rx)
}

#[cfg(feature = "nucleo-ota")]
const STM32_STATE_OFFSET: u32 = 0x0000_6000;
#[cfg(feature = "nucleo-ota")]
const STM32_STATE_SIZE: u32 = 0x0000_2000;
#[cfg(feature = "nucleo-ota")]
const STM32_DFU_OFFSET: u32 = 0x0004_0000;
#[cfg(feature = "nucleo-ota")]
const STM32_DFU_SIZE: u32 = 0x0003_A000;

#[cfg(feature = "nucleo-ota")]
pub(crate) type SharedOtaUpdater = BlockingFirmwareUpdater<
    'static,
    BlockingPartition<'static, NoopRawMutex, Flash<'static, Blocking>>,
    BlockingPartition<'static, NoopRawMutex, Flash<'static, Blocking>>,
>;

#[cfg(feature = "nucleo-ota")]
pub(crate) fn init_ota_updater(
    flash_peri: Peri<'static, embassy_stm32::peripherals::FLASH>,
    flash_cell: &'static StaticCell<BlockingMutex<NoopRawMutex, RefCell<Flash<'static, Blocking>>>>,
    magic_cell: &'static StaticCell<AlignedBuffer<WRITE_SIZE>>,
) -> SharedOtaUpdater {
    let flash = Flash::new_blocking(flash_peri);
    let flash_mutex = flash_cell.init(BlockingMutex::new(RefCell::new(flash)));
    let dfu = BlockingPartition::new(flash_mutex, STM32_DFU_OFFSET, STM32_DFU_SIZE);
    let state = BlockingPartition::new(flash_mutex, STM32_STATE_OFFSET, STM32_STATE_SIZE);
    let magic = magic_cell.init(AlignedBuffer([0u8; WRITE_SIZE]));
    BlockingFirmwareUpdater::new(FirmwareUpdaterConfig { dfu, state }, &mut magic.0)
}

// ─── Base BSP entry point (Chapters 4–8) ────────────────────────────────────

/// STM32U545RE base RCC config: 48 MHz `MSIS` so Fast-Mode (400 kHz) `I2C1`
/// satisfies `embassy-stm32`'s `i2cclk >= 8 MHz` requirement and 24 MHz `SPI1`
/// has headroom without configuring a PLL.
pub(crate) fn board_config() -> embassy_stm32::Config {
    let mut cfg = embassy_stm32::Config::default();
    cfg.rcc.msis = Some(embassy_stm32::rcc::MSIRange::RANGE_48MHZ);
    cfg
}

/// Initialize STM32U545RE clocks, DMA-backed `I2C1` (400 kHz), `PA5` LED, `PC13` EXTI button,
/// and the Chapter 5 traffic light.
pub async fn init(_spawner: Spawner) -> BoardPeripherals {
    let p = embassy_stm32::init(board_config());

    let mut i2c_cfg = I2cConfig::default();
    i2c_cfg.frequency = Hertz::khz(400);
    let i2c = I2c::new(
        p.I2C1,
        p.PB8,
        p.PB9,
        p.GPDMA1_CH0,
        p.GPDMA1_CH1,
        I2c1Irqs,
        i2c_cfg,
    );

    let led = Output::new(p.PA5, Level::Low, Speed::Low);
    let button = ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs);
    let traffic_light = TrafficLight {
        red: Output::new(p.PB10, Level::Low, Speed::Low),
        amber: Output::new(p.PB5, Level::Low, Speed::Low),
        green: Output::new(p.PA8, Level::Low, Speed::Low),
    };

    info!("[bsp] NUCLEO-U545RE initialized");

    BoardPeripherals {
        led,
        button,
        i2c,
        traffic_light,
    }
}
