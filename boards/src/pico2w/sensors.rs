//! Chapter 9 sensor profile for Pico 2 W (`I2C0` + shared `SPI0`).

use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_embedded_hal::shared_bus::asynch::spi::SpiDeviceWithConfig;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c::{self, Config as I2cConfig, I2c};
use embassy_rp::peripherals::{I2C0, SPI0};
use embassy_rp::spi::{self, Config as SpiConfig, Phase, Polarity, Spi};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use static_cell::StaticCell;

use super::{DmaIrqs, I2cIrqs};

/// Status LED GPIO output type (`GP15`).
pub type LedOutput = Output<'static>;

/// Tactile button GPIO input type (`GP14`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// Shared async `I2C0` bus type.
pub type I2cBus = Mutex<NoopRawMutex, I2c<'static, I2C0, i2c::Async>>;

/// Shared async `SPI0` bus type.
pub type SpiBus = Mutex<NoopRawMutex, Spi<'static, SPI0, spi::Async>>;

/// Shared `I2C0` device handle for the BME280 sensor.
pub type I2cDev = I2cDevice<'static, NoopRawMutex, I2c<'static, I2C0, i2c::Async>>;

/// Shared `SPI0` device handle with per-device clock/mode config.
pub type SpiDev =
    SpiDeviceWithConfig<'static, NoopRawMutex, Spi<'static, SPI0, spi::Async>, Output<'static>>;

static I2C_BUS: StaticCell<I2cBus> = StaticCell::new();
static SPI_BUS: StaticCell<SpiBus> = StaticCell::new();

/// Peripherals initialized for Chapter 9 (`09-sensors`).
pub struct SensorsIo {
    /// Status LED (`GP15`).
    pub led: LedOutput,
    /// Active-low tactile button (`GP14`).
    pub button: ButtonInput,
    /// Shared `I2C0` handle for BME280 (`GP5` SCL, `GP4` SDA, 400 kHz).
    pub bme280: I2cDev,
    /// Shared `SPI0` handle for W25Q flash (`GP17` CS, 24 MHz Mode 0).
    pub flash: SpiDev,
    /// Shared `SPI0` handle for LIS3DH accelerometer (`GP20` CS, 4 MHz Mode 3).
    pub accel: SpiDev,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use SensorsIo as Io;

/// Initialize Pico 2 W LED, button, `I2C0` (400 kHz), and shared `SPI0` bus.
pub fn init_sensors() -> SensorsIo {
    let p = embassy_rp::init(Default::default());

    let mut i2c_cfg = I2cConfig::default();
    i2c_cfg.frequency = 400_000;
    let i2c = I2c::new_async(p.I2C0, p.PIN_5, p.PIN_4, I2cIrqs, i2c_cfg);
    let i2c_bus = I2C_BUS.init(Mutex::new(i2c));

    let spi = Spi::new(
        p.SPI0,
        p.PIN_18,
        p.PIN_19,
        p.PIN_16,
        p.DMA_CH0,
        p.DMA_CH1,
        DmaIrqs,
        Default::default(),
    );
    let spi_bus = SPI_BUS.init(Mutex::new(spi));

    // Active-low CS pins start High before any SPI transaction.
    let cs_flash = Output::new(p.PIN_17, Level::High);
    let cs_accel = Output::new(p.PIN_20, Level::High);

    let mut flash_cfg = SpiConfig::default();
    flash_cfg.frequency = 24_000_000;
    flash_cfg.polarity = Polarity::IdleLow;
    flash_cfg.phase = Phase::CaptureOnFirstTransition;

    let mut accel_cfg = SpiConfig::default();
    accel_cfg.frequency = 4_000_000;
    accel_cfg.polarity = Polarity::IdleHigh;
    accel_cfg.phase = Phase::CaptureOnSecondTransition;

    SensorsIo {
        led: Output::new(p.PIN_15, Level::Low),
        button: Input::new(p.PIN_14, Pull::Up),
        bme280: I2cDevice::new(i2c_bus),
        flash: SpiDeviceWithConfig::new(spi_bus, cs_flash, flash_cfg),
        accel: SpiDeviceWithConfig::new(spi_bus, cs_accel, accel_cfg),
    }
}

/// Alias for [`init_sensors`].
pub fn init() -> Io {
    init_sensors()
}
