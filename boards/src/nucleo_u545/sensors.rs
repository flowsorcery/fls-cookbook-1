//! Chapter 9 sensor profile for Nucleo-U545RE (`I2C1` + shared `SPI1`).

use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_embedded_hal::shared_bus::asynch::spi::SpiDeviceWithConfig;
use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::i2c::{self, Config as I2cConfig, I2c};
use embassy_stm32::mode::Async;
use embassy_stm32::spi::{self, Config as SpiConfig, Spi, MODE_0, MODE_3};
use embassy_stm32::time::Hertz;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use static_cell::StaticCell;

use super::{board_config, Exti13Irqs, I2c1Irqs, Spi1DmaIrqs};

/// Status LED GPIO output type (`PB0`; `PA5` is shared with `SPI1` SCK).
pub type LedOutput = Output<'static>;

/// User button `B1` EXTI input type (`PC13` / `EXTI13`).
pub type ButtonInput = ExtiInput<'static, Async>;

/// Shared async DMA-backed `I2C1` bus type.
pub type I2cBus = Mutex<NoopRawMutex, I2c<'static, Async, i2c::Master>>;

/// Shared async DMA-backed `SPI1` bus type.
pub type SpiBus = Mutex<NoopRawMutex, Spi<'static, Async, spi::mode::Master>>;

/// Shared `I2C1` device handle for the BME280 sensor.
pub type I2cDev = I2cDevice<'static, NoopRawMutex, I2c<'static, Async, i2c::Master>>;

/// Shared `SPI1` device handle with per-device clock/mode config.
pub type SpiDev = SpiDeviceWithConfig<
    'static,
    NoopRawMutex,
    Spi<'static, Async, spi::mode::Master>,
    Output<'static>,
>;

static I2C_BUS: StaticCell<I2cBus> = StaticCell::new();
static SPI_BUS: StaticCell<SpiBus> = StaticCell::new();

/// Peripherals initialized for Chapter 9 (`09-sensors`).
pub struct SensorsIo {
    /// Status LED (`PB0`, because `PA5` serves as `SPI1` SCK).
    pub led: LedOutput,
    /// User button `B1` (`PC13` / `EXTI13`).
    pub button: ButtonInput,
    /// Shared `I2C1` handle for BME280 (`PB8` SCL, `PB9` SDA, 400 kHz).
    pub bme280: I2cDev,
    /// Shared `SPI1` handle for W25Q flash (`PB6` CS, 24 MHz Mode 0).
    pub flash: SpiDev,
    /// Shared `SPI1` handle for LIS3DH accelerometer (`PC7` CS, 4 MHz Mode 3).
    pub accel: SpiDev,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use SensorsIo as Io;

/// Initialize Nucleo-U545RE `PB0` LED, `PC13` EXTI button, `I2C1` (400 kHz), and shared `SPI1`.
pub fn init_sensors() -> SensorsIo {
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
    let i2c_bus = I2C_BUS.init(Mutex::new(i2c));

    let spi = Spi::new(
        p.SPI1,
        p.PA5,
        p.PA7,
        p.PA6,
        p.GPDMA1_CH2,
        p.GPDMA1_CH3,
        Spi1DmaIrqs,
        Default::default(),
    );
    let spi_bus = SPI_BUS.init(Mutex::new(spi));

    // Active-low CS pins start High before any SPI transaction.
    let cs_flash = Output::new(p.PB6, Level::High, Speed::VeryHigh);
    let cs_accel = Output::new(p.PC7, Level::High, Speed::VeryHigh);

    let mut flash_cfg = SpiConfig::default();
    flash_cfg.frequency = Hertz::mhz(24);
    flash_cfg.mode = MODE_0;

    let mut accel_cfg = SpiConfig::default();
    accel_cfg.frequency = Hertz::mhz(4);
    accel_cfg.mode = MODE_3;

    SensorsIo {
        led: Output::new(p.PB0, Level::Low, Speed::Low),
        button: ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Exti13Irqs),
        bme280: I2cDevice::new(i2c_bus),
        flash: SpiDeviceWithConfig::new(spi_bus, cs_flash, flash_cfg),
        accel: SpiDeviceWithConfig::new(spi_bus, cs_accel, accel_cfg),
    }
}

/// Alias for [`init_sensors`].
pub fn init() -> Io {
    init_sensors()
}
