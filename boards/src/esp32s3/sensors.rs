//! Chapter 9 sensor profile for ESP32-S3 (`I2C0` + `SPI2` DMA).

use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_embedded_hal::shared_bus::asynch::spi::SpiDeviceWithConfig;
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::mutex::Mutex;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::spi::master::{Config as SpiConfig, Spi, SpiDma};
use esp_hal::spi::Mode;
use esp_hal::time::Rate;
use esp_hal::{dma_rx_buffer, dma_tx_buffer};
use static_cell::StaticCell;

/// Status LED GPIO output type (`GPIO4`).
pub type LedOutput = Output<'static>;

/// Onboard `BOOT` button GPIO input type (`GPIO0`, active-low with pull-up).
pub type ButtonInput = Input<'static>;

/// Shared async `I2C0` bus type.
pub type I2cBus = Mutex<NoopRawMutex, I2c<'static, esp_hal::Async>>;

/// Shared async DMA-backed `SPI2` bus type.
pub type SpiBus = Mutex<NoopRawMutex, SpiDma<'static, esp_hal::Async>>;

/// Shared `I2C0` device handle for the BME280 sensor.
pub type I2cDev = I2cDevice<'static, NoopRawMutex, I2c<'static, esp_hal::Async>>;

/// Shared `SPI2` device handle with per-device clock/mode config.
pub type SpiDev =
    SpiDeviceWithConfig<'static, NoopRawMutex, SpiDma<'static, esp_hal::Async>, Output<'static>>;

static I2C_BUS: StaticCell<I2cBus> = StaticCell::new();
static SPI_BUS: StaticCell<SpiBus> = StaticCell::new();

/// Peripherals initialized for Chapter 9 (`09-sensors`).
pub struct SensorsIo {
    /// Status LED (`GPIO4`).
    pub led: LedOutput,
    /// Onboard `BOOT` button (`GPIO0`).
    pub button: ButtonInput,
    /// Shared `I2C0` handle for BME280 (`GPIO9` SCL, `GPIO8` SDA, 400 kHz).
    pub bme280: I2cDev,
    /// Shared `SPI2` handle for W25Q flash (`GPIO10` CS, 24 MHz Mode 0).
    pub flash: SpiDev,
    /// Shared `SPI2` handle for LIS3DH accelerometer (`GPIO14` CS, 4 MHz Mode 3).
    pub accel: SpiDev,
}

/// Alias matching existing chapter `bsp::Io` naming.
pub use SensorsIo as Io;

/// Initialize ESP32-S3 `esp-rtos`, LED, `BOOT` button, `I2C0`, and DMA-backed `SPI2`.
pub fn init_sensors() -> SensorsIo {
    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = esp_hal::timer::timg::TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);

    let i2c = I2c::new(
        p.I2C0,
        I2cConfig::default().with_frequency(Rate::from_khz(400)),
    )
    .expect("i2c config")
    .with_scl(p.GPIO9)
    .with_sda(p.GPIO8)
    .into_async();
    let i2c_bus = I2C_BUS.init(Mutex::new(i2c));

    let dma_rx = dma_rx_buffer!(256).expect("dma rx");
    let dma_tx = dma_tx_buffer!(256).expect("dma tx");

    let spi = Spi::new(p.SPI2, SpiConfig::default())
        .expect("spi config")
        .with_sck(p.GPIO12)
        .with_mosi(p.GPIO11)
        .with_miso(p.GPIO13)
        .with_dma(p.DMA_CH0)
        .with_buffers(dma_rx, dma_tx)
        .into_async();
    let spi_bus = SPI_BUS.init(Mutex::new(spi));

    let cs_flash = Output::new(p.GPIO10, Level::High, OutputConfig::default());
    let cs_accel = Output::new(p.GPIO14, Level::High, OutputConfig::default());

    let flash_cfg = SpiConfig::default()
        .with_frequency(Rate::from_mhz(24))
        .with_mode(Mode::_0);
    let accel_cfg = SpiConfig::default()
        .with_frequency(Rate::from_mhz(4))
        .with_mode(Mode::_3);

    SensorsIo {
        led: Output::new(p.GPIO4, Level::Low, OutputConfig::default()),
        button: Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up)),
        bme280: I2cDevice::new(i2c_bus),
        flash: SpiDeviceWithConfig::new(spi_bus, cs_flash, flash_cfg),
        accel: SpiDeviceWithConfig::new(spi_bus, cs_accel, accel_cfg),
    }
}

/// Alias for [`init_sensors`].
pub fn init() -> Io {
    init_sensors()
}
