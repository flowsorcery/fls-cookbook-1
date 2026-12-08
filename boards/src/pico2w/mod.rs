//! Raspberry Pi Pico 2 W (RP2350, dual Cortex-M33 + CYW43439 WiFi) — `embassy-rp`.
//!
//! # Canonical Pin Map (Chapters 4–19)
//! - Status LED (external + 330R): `GP15` (onboard LED belongs to CYW43 `WL_GPIO0`)
//! - Traffic light (`05-statig-basics`, external LEDs + 330R): `GP6` (red), `GP7` (amber),
//!   `GP8` (green)
//! - Tactile button (active-low, internal pull-up): `GP14`
//! - Sensor `I2C0` (400 kHz, BME280 @ `0x76`): `GP5` (SCL), `GP4` (SDA)
//! - Sensor `SPI0` (`09-sensors`): `GP18` (SCK), `GP19` (MOSI), `GP16` (MISO),
//!   `GP17` (W25Q flash CS @ 24 MHz Mode 0), `GP20` (LIS3DH accel CS @ 4 MHz Mode 3)
//! - Trace / hop-latency probe pins (`15-multicore`, `17-profiling`, `19-full-system`):
//!   - `15-multicore`: `GP16` (`pin_send`, Core 1), `GP17` (`pin_hop`, Core 0)
//!   - `17-profiling`: `GP10` (`d0_isr`), `GP11` (`d1_fast`), `GP12` (`d2_machine`), `GP13` (`d3_telemetry`)
//!   - `19-full-system`: `GP16` (`d3_fast`, Core 1), `GP17` (`d2_supervisor`, Core 0)
//! - Battery ADC:
//!   - `11-power` (no WiFi): `GP29` (`ADC3`, internal 3:1 VSYS divider)
//!   - `19-full-system` (WiFi active): `GP26` (`ADC0`, external 2:1 divider; `GP29` used by CYW43)
//! - CYW43439 WiFi (`PIO0` + `DMA_CH0`): `GP23` (WL_ON), `GP24` (DATA), `GP25` (CS), `GP29` (CLK)
//! - USB CDC-ACM: native RP2350 `USB` peripheral (`USBCTRL_IRQ`)
//! - Interrupt executors: `SWI_IRQ_0 @ P1` (single-core fast tier), `SWI_IRQ_1 @ P1` (Core 1 fast tier)

#[cfg(feature = "pico2w-full")]
pub mod full;
#[cfg(feature = "multicore")]
pub mod multicore;
#[cfg(feature = "pico2w-ota")]
pub mod ota;
#[cfg(feature = "power")]
pub mod power;
#[cfg(feature = "sensors")]
pub mod sensors;
#[cfg(feature = "pico2w-trace")]
pub mod trace;
#[cfg(feature = "pico2w-usb")]
pub mod usb;
#[cfg(feature = "wdt")]
pub mod wdt;
#[cfg(feature = "wifi")]
pub mod wifi;

#[cfg(feature = "pico2w-ota")]
use core::cell::RefCell;
#[cfg(feature = "wifi")]
use cyw43::{Control, NetDriver, Runner as CywRunner, State as CywState};
#[cfg(feature = "wifi")]
use cyw43_pio::{PioSpi, RM2_CLOCK_DIVIDER};
use defmt::info;
#[cfg(feature = "pico2w-ota")]
use embassy_boot_rp::{AlignedBuffer, BlockingFirmwareUpdater, FirmwareUpdaterConfig};
#[cfg(feature = "pico2w-ota")]
use embassy_embedded_hal::flash::partition::BlockingPartition;
use embassy_executor::Spawner;
#[cfg(feature = "wifi")]
use embassy_net::{Config as NetConfig, Runner as NetRunner, Stack, StackResources};
#[cfg(any(feature = "power", feature = "pico2w-full"))]
use embassy_rp::adc::{self, Adc, Channel as AdcChannel};
#[cfg(feature = "wifi")]
use embassy_rp::clocks::RoscRng;
#[cfg(any(feature = "wifi", feature = "sensors"))]
use embassy_rp::dma;
#[cfg(feature = "wifi")]
use embassy_rp::dma::Channel as DmaChannel;
#[cfg(feature = "pico2w-ota")]
use embassy_rp::flash::{Blocking, Flash, WRITE_SIZE};
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c::{self, Config as I2cConfig, I2c};
#[cfg(any(
    feature = "wifi",
    feature = "sensors",
    feature = "pico2w-usb",
    feature = "pico2w-ota"
))]
use embassy_rp::peripherals;
#[cfg(feature = "wifi")]
use embassy_rp::peripherals::{DMA_CH0, PIO0};
#[cfg(feature = "wifi")]
use embassy_rp::pio::{self, Pio};
#[cfg(feature = "pico2w-usb")]
use embassy_rp::usb::{self as rp_usb, Driver as UsbDriver};
#[cfg(feature = "wdt")]
use embassy_rp::watchdog::{ResetReason, Watchdog};
#[cfg(feature = "pico2w-usb")]
use embassy_rp::Peri;
#[cfg(feature = "pico2w-ota")]
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
#[cfg(feature = "pico2w-ota")]
use embassy_sync::blocking_mutex::Mutex as BlockingMutex;
#[cfg(feature = "wdt")]
use embassy_time::Duration;
#[cfg(feature = "pico2w-usb")]
use embassy_usb::class::cdc_acm::{
    CdcAcmClass, Receiver as CdcRx, Sender as CdcTx, State as CdcState,
};
#[cfg(feature = "pico2w-usb")]
use embassy_usb::{Builder, Config as UsbConfig, UsbDevice};
#[cfg(any(feature = "wifi", feature = "pico2w-usb", feature = "pico2w-ota"))]
use static_cell::StaticCell;

use super::{BoardPeripherals, TrafficLight};

/// External status LED GPIO pin number (Appendix A.3: `GP15`).
pub const LED_PIN: u8 = 15;

/// External tactile button GPIO pin number (`GP14`, active-low with pull-up).
pub const BUTTON_PIN: u8 = 14;

/// Traffic light red lamp GPIO pin number (`GP6`, Chapter 5).
pub const TRAFFIC_RED_PIN: u8 = 6;

/// Traffic light amber lamp GPIO pin number (`GP7`, Chapter 5).
pub const TRAFFIC_AMBER_PIN: u8 = 7;

/// Traffic light green lamp GPIO pin number (`GP8`, Chapter 5).
pub const TRAFFIC_GREEN_PIN: u8 = 8;

/// Sensor `I2C0` SCL GPIO pin number (`GP5`).
pub const I2C_SCL_PIN: u8 = 5;

/// Sensor `I2C0` SDA GPIO pin number (`GP4`).
pub const I2C_SDA_PIN: u8 = 4;

// ─── Single board-level IRQ bindings (collision-free across all profiles) ───

embassy_rp::bind_interrupts!(pub(crate) struct I2cIrqs {
    I2C0_IRQ => i2c::InterruptHandler<embassy_rp::peripherals::I2C0>;
});

#[cfg(feature = "sensors")]
embassy_rp::bind_interrupts!(pub(crate) struct DmaIrqs {
    DMA_IRQ_0 => dma::InterruptHandler<peripherals::DMA_CH0>,
                 dma::InterruptHandler<peripherals::DMA_CH1>;
});

#[cfg(all(feature = "wifi", not(feature = "sensors")))]
embassy_rp::bind_interrupts!(pub(crate) struct DmaIrqs {
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

#[cfg(feature = "wifi")]
embassy_rp::bind_interrupts!(pub(crate) struct PioIrqs {
    PIO0_IRQ_0 => pio::InterruptHandler<PIO0>;
});

#[cfg(feature = "pico2w-usb")]
embassy_rp::bind_interrupts!(pub(crate) struct UsbIrqs {
    USBCTRL_IRQ => rp_usb::InterruptHandler<peripherals::USB>;
});

#[cfg(any(feature = "power", feature = "pico2w-full"))]
embassy_rp::bind_interrupts!(pub(crate) struct AdcIrqs {
    ADC_IRQ_FIFO => adc::InterruptHandler;
});

// ─── Shared internal helpers ────────────────────────────────────────────────

/// Perform an RP2350 Cortex-M33 software system reset.
#[cfg(any(
    feature = "pico2w-usb",
    feature = "pico2w-ota",
    feature = "pico2w-full"
))]
pub fn system_reset() -> ! {
    cortex_m::peripheral::SCB::sys_reset()
}

/// 12-bit ADC battery voltage reader on RP2350.
#[cfg(any(feature = "power", feature = "pico2w-full"))]
pub struct BatteryAdc {
    adc: Adc<'static, adc::Async>,
    channel: AdcChannel<'static>,
    divider_mul: u32,
}

#[cfg(any(feature = "power", feature = "pico2w-full"))]
impl BatteryAdc {
    pub(crate) fn new(
        adc: Adc<'static, adc::Async>,
        channel: AdcChannel<'static>,
        divider_mul: u32,
    ) -> Self {
        Self {
            adc,
            channel,
            divider_mul,
        }
    }

    /// Sample the configured ADC channel (4-sample average, integer millivolt math).
    pub async fn read_mv(&mut self) -> u16 {
        let mut sum: u32 = 0;
        for _ in 0..4 {
            if let Ok(raw) = self.adc.read(&mut self.channel).await {
                sum += raw as u32;
            }
        }
        let avg = sum / 4;
        ((avg * 3300 * self.divider_mul) / 4095) as u16
    }
}

#[cfg(feature = "wdt")]
pub(crate) const DEFAULT_WDT_WINDOW: Duration = Duration::from_secs(8);

#[cfg(feature = "wdt")]
pub(crate) fn init_watchdog(
    wdt_peri: embassy_rp::Peri<'static, embassy_rp::peripherals::WATCHDOG>,
    window: Duration,
) -> (Watchdog, &'static str, u32) {
    let mut wdt = Watchdog::new(wdt_peri);
    let reset_cause = match wdt.reset_reason() {
        Some(ResetReason::TimedOut) => "WATCHDOG timeout reset",
        Some(ResetReason::Forced) => "WATCHDOG forced reset",
        None => "power-on / SWD / clean reset",
    };
    let prev_state_code = wdt.get_scratch(0);
    wdt.pause_on_debug(true);
    wdt.start(window);
    (wdt, reset_cause, prev_state_code)
}

#[cfg(feature = "pico2w-usb")]
pub(crate) struct UsbStaticBufs {
    pub config_desc: &'static StaticCell<[u8; 256]>,
    pub bos_desc: &'static StaticCell<[u8; 256]>,
    pub control_buf: &'static StaticCell<[u8; 64]>,
    pub cdc_state: &'static StaticCell<CdcState<'static>>,
}

#[cfg(feature = "pico2w-usb")]
pub(crate) fn init_single_cdc(
    usb_peri: Peri<'static, peripherals::USB>,
    product: &'static str,
    bufs: UsbStaticBufs,
) -> (
    UsbDevice<'static, UsbDriver<'static, peripherals::USB>>,
    CdcTx<'static, UsbDriver<'static, peripherals::USB>>,
    CdcRx<'static, UsbDriver<'static, peripherals::USB>>,
) {
    let driver = UsbDriver::new(usb_peri, UsbIrqs);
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

#[cfg(feature = "pico2w-ota")]
pub(crate) const RP_FLASH_SIZE: usize = 2 * 1024 * 1024;
#[cfg(feature = "pico2w-ota")]
const RP_STATE_OFFSET: u32 = 0x0000_8000;
#[cfg(feature = "pico2w-ota")]
const RP_STATE_SIZE: u32 = 0x0000_1000;
#[cfg(feature = "pico2w-ota")]
const RP_DFU_OFFSET: u32 = 0x000F_9000;
#[cfg(feature = "pico2w-ota")]
const RP_DFU_SIZE: u32 = 0x000F_1000;

#[cfg(feature = "pico2w-ota")]
pub(crate) type SharedRpFlash = Flash<'static, peripherals::FLASH, Blocking, RP_FLASH_SIZE>;
#[cfg(feature = "pico2w-ota")]
pub(crate) type SharedOtaUpdater = BlockingFirmwareUpdater<
    'static,
    BlockingPartition<'static, NoopRawMutex, SharedRpFlash>,
    BlockingPartition<'static, NoopRawMutex, SharedRpFlash>,
>;

#[cfg(feature = "pico2w-ota")]
pub(crate) fn init_ota_updater(
    flash_peri: Peri<'static, peripherals::FLASH>,
    flash_cell: &'static StaticCell<BlockingMutex<NoopRawMutex, RefCell<SharedRpFlash>>>,
    magic_cell: &'static StaticCell<AlignedBuffer<WRITE_SIZE>>,
) -> SharedOtaUpdater {
    let flash = Flash::<_, Blocking, RP_FLASH_SIZE>::new_blocking(flash_peri);
    let flash_mutex = flash_cell.init(BlockingMutex::new(RefCell::new(flash)));
    let dfu = BlockingPartition::new(flash_mutex, RP_DFU_OFFSET, RP_DFU_SIZE);
    let state = BlockingPartition::new(flash_mutex, RP_STATE_OFFSET, RP_STATE_SIZE);
    let magic = magic_cell.init(AlignedBuffer([0u8; WRITE_SIZE]));
    BlockingFirmwareUpdater::new(FirmwareUpdaterConfig { dfu, state }, &mut magic.0)
}

#[cfg(feature = "wifi")]
pub(crate) type SharedCywSpi = PioSpi<'static, PIO0, 0>;

#[cfg(feature = "wifi")]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn init_cyw43_net<const N: usize>(
    pin_23: embassy_rp::Peri<'static, peripherals::PIN_23>,
    pin_25: embassy_rp::Peri<'static, peripherals::PIN_25>,
    pio0: embassy_rp::Peri<'static, PIO0>,
    pin_24: embassy_rp::Peri<'static, peripherals::PIN_24>,
    pin_29: embassy_rp::Peri<'static, peripherals::PIN_29>,
    dma_ch0: embassy_rp::Peri<'static, DMA_CH0>,
    cyw_state_cell: &'static StaticCell<CywState>,
    net_res_cell: &'static StaticCell<StackResources<N>>,
) -> (
    Control<'static>,
    CywRunner<'static, cyw43::SpiBus<Output<'static>, SharedCywSpi>>,
    NetRunner<'static, NetDriver<'static>>,
    Stack<'static>,
) {
    let pwr = Output::new(pin_23, Level::Low);
    let cs = Output::new(pin_25, Level::High);
    let mut pio = Pio::new(pio0, PioIrqs);
    let spi = PioSpi::new(
        &mut pio.common,
        pio.sm0,
        RM2_CLOCK_DIVIDER,
        pio.irq0,
        cs,
        pin_24,
        pin_29,
        DmaChannel::new(dma_ch0, DmaIrqs),
    );

    let state = cyw_state_cell.init(CywState::new());
    let (net_device, control, cyw_runner) =
        cyw43::new(state, pwr, spi, &cyw43_setup::FW, &cyw43_setup::NVRAM).await;

    let seed = RoscRng.next_u64();
    let (stack, net_runner) = embassy_net::new(
        net_device,
        NetConfig::dhcpv4(Default::default()),
        net_res_cell.init(StackResources::new()),
        seed,
    );

    (control, cyw_runner, net_runner, stack)
}

// ─── Base BSP entry point (Chapters 4–8) ────────────────────────────────────

#[cfg(feature = "wifi")]
static CYW_STATE: StaticCell<CywState> = StaticCell::new();

#[cfg(feature = "wifi")]
static NET_RESOURCES: StaticCell<StackResources<4>> = StaticCell::new();

#[cfg(feature = "wifi")]
#[embassy_executor::task]
async fn cyw43_task(runner: CywRunner<'static, cyw43::SpiBus<Output<'static>, SharedCywSpi>>) -> ! {
    runner.run().await
}

#[cfg(feature = "wifi")]
#[embassy_executor::task]
async fn net_task(mut runner: NetRunner<'static, NetDriver<'static>>) -> ! {
    runner.run().await
}

/// Initialize RP2350 clocks, `I2C0` (400 kHz), GPIO LED, button and traffic light, and
/// optional CYW43 WiFi.
pub async fn init(
    #[cfg_attr(not(feature = "wifi"), allow(unused_variables))] spawner: Spawner,
) -> BoardPeripherals {
    let p = embassy_rp::init(Default::default());

    let mut i2c_cfg = I2cConfig::default();
    i2c_cfg.frequency = 400_000;
    let i2c = I2c::new_async(p.I2C0, p.PIN_5, p.PIN_4, I2cIrqs, i2c_cfg);

    let led = Output::new(p.PIN_15, Level::Low);
    let button = Input::new(p.PIN_14, Pull::Up);
    let traffic_light = TrafficLight {
        red: Output::new(p.PIN_6, Level::Low),
        amber: Output::new(p.PIN_7, Level::Low),
        green: Output::new(p.PIN_8, Level::Low),
    };

    #[cfg(feature = "wifi")]
    let (wifi_control, net_stack) = {
        let (mut control, cyw_runner, net_runner, stack) = init_cyw43_net(
            p.PIN_23,
            p.PIN_25,
            p.PIO0,
            p.PIN_24,
            p.PIN_29,
            p.DMA_CH0,
            &CYW_STATE,
            &NET_RESOURCES,
        )
        .await;

        spawner.spawn(cyw43_task(cyw_runner).expect("spawn cyw43 task"));
        spawner.spawn(net_task(net_runner).expect("spawn network task"));
        control.init(cyw43_setup::CLM).await;
        (control, stack)
    };

    info!("[bsp] Pico 2 W (RP2350) initialized");

    BoardPeripherals {
        led,
        button,
        i2c,
        traffic_light,
        #[cfg(feature = "wifi")]
        wifi_control,
        #[cfg(feature = "wifi")]
        net_stack,
    }
}
