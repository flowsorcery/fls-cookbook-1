//! Chapter 9: Sensors on I2C and SPI — ESP32-S3.
//!
//! Demonstrates:
//! - Recipe 9.1: Async I2C probing BME280 with `with_timeout`
//! - Recipe 9.2: Shared SPI + DMA with `SpiDeviceWithConfig` at two speeds/modes
//!   (W25Q flash at 24 MHz Mode 0, LIS3DH accel at 4 MHz Mode 3)
//! - Recipe 9.3: State machine (`ch09_sensors_actors`) turns probe/bus failures into retry/fault policy
//!
//! Hardware pins, clocks, and shared buses are isolated in `cookbook-boards` (`cookbook_boards::sensors`).

#![no_std]
#![no_main]

use ch09_sensors_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::sensors as bsp;
use defmt::{error, info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{with_timeout, Duration, Instant, Ticker, Timer};
use embedded_hal_async::i2c::I2c as AsyncI2c;
use embedded_hal_async::spi::SpiDevice as AsyncSpiDevice;
use esp_backtrace as _;
use esp_hal as _;
use esp_println as _;
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

const BME280_ADDR: u8 = 0x76;
const BME280_REG_ID: u8 = 0xD0;
const BME280_REG_CALIB: u8 = 0x88;
const BME280_REG_CTRL_MEAS: u8 = 0xF4;
const BME280_REG_TEMP_MSB: u8 = 0xFA;

#[derive(Clone, Copy, Default)]
struct TempCalib {
    t1: u16,
    t2: i16,
    t3: i16,
}

impl TempCalib {
    fn from_bytes(bytes: &[u8; 6]) -> Self {
        Self {
            t1: u16::from_le_bytes([bytes[0], bytes[1]]),
            t2: i16::from_le_bytes([bytes[2], bytes[3]]),
            t3: i16::from_le_bytes([bytes[4], bytes[5]]),
        }
    }

    /// Bosch BME280 integer compensation returning centidegrees C (e.g., 2500 = 25.00 C).
    fn compensate_centi(self, adc_t: i32) -> i32 {
        let adc = adc_t as i64;
        let t1 = self.t1 as i64;
        let t2 = self.t2 as i64;
        let t3 = self.t3 as i64;
        let var1 = (((adc >> 3) - (t1 << 1)) * t2) >> 11;
        let diff = (adc >> 4) - t1;
        let var2 = (((diff * diff) >> 12) * t3) >> 14;
        let t_fine = var1 + var2;
        ((t_fine * 5 + 128) >> 8) as i32
    }
}

#[derive(defmt::Format, Clone, Copy)]
enum AppEvent {
    Start,
    StepOk,
    Timeout,
    TimerElapsed,
    Sample(i32),
    SampleError,
    ButtonPressed,
}

#[derive(defmt::Format, Clone, Copy)]
enum SensorCmd {
    ProbeWhoAmI,
    ReadCalib,
    StartMeasure,
    ArmBackoffMs(u64),
    Stop,
}

#[derive(defmt::Format, Clone, Copy)]
enum LedCmd {
    Off,
    Solid,
    BlinkFast,
}

type EventTx = Sender<'static, CriticalSectionRawMutex, AppEvent, 16>;
type EventRx = Receiver<'static, CriticalSectionRawMutex, AppEvent, 16>;
type CmdTx = Sender<'static, CriticalSectionRawMutex, SensorCmd, 8>;
type CmdRx = Receiver<'static, CriticalSectionRawMutex, SensorCmd, 8>;
type LedTx = Sender<'static, CriticalSectionRawMutex, LedCmd, 8>;
type LedRx = Receiver<'static, CriticalSectionRawMutex, LedCmd, 8>;

// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static EVENTS_CELL: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, 16>> = StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static CMD_CELL: StaticCell<Channel<CriticalSectionRawMutex, SensorCmd, 8>> = StaticCell::new();
// Rule M5: CriticalSectionRawMutex — required on Xtensa ESP32-S3 where ThreadModeRawMutex does not exist.
static LED_CELL: StaticCell<Channel<CriticalSectionRawMutex, LedCmd, 8>> = StaticCell::new();

#[embassy_executor::task]
async fn button_task(mut button: bsp::ButtonInput, events: EventTx) {
    loop {
        button.wait_for_falling_edge().await;
        loop {
            let quiet = Timer::after(Duration::from_millis(20));
            match select(quiet, button.wait_for_any_edge()).await {
                Either::First(_) => break,
                Either::Second(_) => continue,
            }
        }
        if button.is_low() {
            events.send(AppEvent::ButtonPressed).await;
        }
    }
}

#[embassy_executor::task]
async fn kickoff_task(events: EventTx) {
    Timer::after(Duration::from_millis(300)).await;
    events.send(AppEvent::Start).await;
}

#[embassy_executor::task]
async fn i2c_sensor_task(mut bme: bsp::I2cDev, cmds: CmdRx, events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_secs(2));
    let mut ready = false;
    let mut calib = TempCalib::default();
    let mut timer_deadline: Option<Instant> = None;

    loop {
        let next_timer = async {
            match timer_deadline {
                Some(at) => Timer::at(at).await,
                None => core::future::pending().await,
            }
        };
        match select(cmds.receive(), select(ticker.next(), next_timer)).await {
            Either::First(cmd) => match cmd {
                SensorCmd::ProbeWhoAmI => {
                    ready = false;
                    timer_deadline = None;
                    let mut id = [0u8; 1];
                    match with_timeout(
                        Duration::from_millis(500),
                        bme.write_read(BME280_ADDR, &[BME280_REG_ID], &mut id),
                    )
                    .await
                    {
                        Ok(Ok(())) if id[0] == 0x60 => {
                            info!("[i2c] BME280 WHO_AM_I=0x{:02x}", id[0]);
                            events.send(AppEvent::StepOk).await;
                        }
                        _ => {
                            warn!("[i2c] BME280 probe failed or timed out");
                            events.send(AppEvent::Timeout).await;
                        }
                    }
                }
                SensorCmd::ReadCalib => {
                    let mut buf = [0u8; 6];
                    match with_timeout(
                        Duration::from_millis(500),
                        bme.write_read(BME280_ADDR, &[BME280_REG_CALIB], &mut buf),
                    )
                    .await
                    {
                        Ok(Ok(())) => {
                            calib = TempCalib::from_bytes(&buf);
                            events.send(AppEvent::StepOk).await;
                        }
                        _ => events.send(AppEvent::Timeout).await,
                    }
                }
                SensorCmd::StartMeasure => {
                    match with_timeout(
                        Duration::from_millis(500),
                        bme.write(BME280_ADDR, &[BME280_REG_CTRL_MEAS, 0x27]),
                    )
                    .await
                    {
                        Ok(Ok(())) => {
                            ready = true;
                            events.send(AppEvent::StepOk).await;
                        }
                        _ => events.send(AppEvent::Timeout).await,
                    }
                }
                SensorCmd::ArmBackoffMs(ms) => {
                    ready = false;
                    timer_deadline = Some(Instant::now() + Duration::from_millis(ms));
                }
                SensorCmd::Stop => {
                    ready = false;
                    timer_deadline = None;
                }
            },
            Either::Second(Either::First(_)) if ready => {
                let mut raw = [0u8; 3];
                match with_timeout(
                    Duration::from_millis(500),
                    bme.write_read(BME280_ADDR, &[BME280_REG_TEMP_MSB], &mut raw),
                )
                .await
                {
                    Ok(Ok(())) => {
                        let adc = ((raw[0] as i32) << 12)
                            | ((raw[1] as i32) << 4)
                            | ((raw[2] as i32) >> 4);
                        let temp_centi = calib.compensate_centi(adc);
                        let _ = events.try_send(AppEvent::Sample(temp_centi));
                    }
                    _ => {
                        let _ = events.try_send(AppEvent::SampleError);
                    }
                }
            }
            Either::Second(Either::First(_)) => {}
            Either::Second(Either::Second(())) => {
                timer_deadline = None;
                events.send(AppEvent::TimerElapsed).await;
            }
        }
    }
}

#[embassy_executor::task]
async fn spi_bus_task(mut flash: bsp::SpiDev, mut accel: bsp::SpiDev) {
    let mut ticker = Ticker::every(Duration::from_secs(5));
    loop {
        ticker.next().await;
        let mut jedec = [0x9Fu8, 0, 0, 0];
        match with_timeout(
            Duration::from_millis(200),
            flash.transfer_in_place(&mut jedec),
        )
        .await
        {
            Ok(Ok(())) => info!("[spi:flash] JEDEC={:?}", &jedec[1..]),
            _ => warn!("[spi:flash] probe failed or timed out"),
        }

        let mut who = [0x8Fu8, 0];
        match with_timeout(
            Duration::from_millis(200),
            accel.transfer_in_place(&mut who),
        )
        .await
        {
            Ok(Ok(())) => info!("[spi:accel] WHO_AM_I=0x{:02x}", who[1]),
            _ => warn!("[spi:accel] probe failed or timed out"),
        }
    }
}

fn dispatch_action(action: &str, cmds: &CmdTx, led: &LedTx) {
    match action {
        "led_off" => {
            let _ = cmds.try_send(SensorCmd::Stop);
            let _ = led.try_send(LedCmd::Off);
        }
        "probe_who_am_i" => {
            let _ = cmds.try_send(SensorCmd::ProbeWhoAmI);
        }
        "read_calib" => {
            let _ = cmds.try_send(SensorCmd::ReadCalib);
        }
        "start_measure" => {
            let _ = cmds.try_send(SensorCmd::StartMeasure);
        }
        "arm_backoff" => {
            let _ = cmds.try_send(SensorCmd::ArmBackoffMs(1_000));
        }
        "led_solid" => {
            let _ = led.try_send(LedCmd::Solid);
        }
        "led_fast" => {
            let _ = led.try_send(LedCmd::BlinkFast);
        }
        "arm_recovery" => {
            error!("[machine] sensor fault; recovery in 5s");
            let _ = led.try_send(LedCmd::Off);
            let _ = cmds.try_send(SensorCmd::ArmBackoffMs(5_000));
        }
        _ => {}
    }
}

/// Layers 3 and 4: the consumer task steps the chart once per event. The
/// producers report, and the seam keeps the chart's three slots up to date.
/// Nothing here reads the state to decide what an event means.
#[embassy_executor::task]
async fn machine_task(events: EventRx, cmds: CmdTx, led: LedTx) {
    let mut rt = HsmRuntime::new(0);
    let mut attempts: i32 = 0;
    let mut faults: i32 = 0;
    let (init_acts, n) = rt.drain_actions();
    for &action in init_acts[..n].iter().flatten() {
        dispatch_action(action, &cmds, &led);
    }
    let mut last_state = rt.snapshot().state_path;
    info!("[machine] initial state: {}", last_state);

    loop {
        let ev = events.receive().await;
        let hsm_ev = match ev {
            AppEvent::Start => HsmEvent::Start,
            AppEvent::StepOk => HsmEvent::StepOk,
            // Each step that timed out is one attempt.
            AppEvent::Timeout => {
                attempts += 1;
                rt.set_slot("attempts", attempts).expect("attempts slot");
                HsmEvent::Timeout
            }
            AppEvent::TimerElapsed => HsmEvent::TimerElapsed,
            // A good reading carries no fault.
            AppEvent::Sample(temp_centi) => {
                faults = 0;
                rt.set_slot("faults", faults).expect("faults slot");
                rt.set_slot("temp_centi", temp_centi)
                    .expect("temp_centi slot");
                info!("[machine] sample {} centi-C", temp_centi);
                HsmEvent::Sample
            }
            AppEvent::SampleError => {
                faults += 1;
                rt.set_slot("faults", faults).expect("faults slot");
                warn!("[machine] sample error (faults={})", faults);
                HsmEvent::SampleErr
            }
            AppEvent::ButtonPressed => HsmEvent::ButtonPressed,
        };

        let (snap, acts, n, _, _) = rt.step_and_collect(hsm_ev);
        for &action in acts[..n].iter().flatten() {
            match action {
                // The chart says when each count starts over.
                "reset_attempts" => attempts = 0,
                "reset_faults" => faults = 0,
                _ => dispatch_action(action, &cmds, &led),
            }
        }
        rt.set_slot("attempts", attempts).expect("attempts slot");
        rt.set_slot("faults", faults).expect("faults slot");
        if snap.state_path != last_state {
            info!("[machine] {} -> {}", last_state, snap.state_path);
            last_state = snap.state_path;
        }
    }
}

#[embassy_executor::task]
async fn led_worker(cmds: LedRx, mut led: bsp::LedOutput) {
    let mut mode = LedCmd::Off;
    let mut ticker = Ticker::every(Duration::from_millis(120));
    loop {
        match mode {
            LedCmd::Off => {
                led.set_low();
                mode = cmds.receive().await;
            }
            LedCmd::Solid => {
                led.set_high();
                mode = cmds.receive().await;
            }
            LedCmd::BlinkFast => match select(ticker.next(), cmds.receive()).await {
                Either::First(_) => led.toggle(),
                Either::Second(next_mode) => mode = next_mode,
            },
        }
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let io = bsp::init();
    info!("09-sensors esp32s3 ready");

    let events = EVENTS_CELL.init(Channel::new());
    let cmds = CMD_CELL.init(Channel::new());
    let leds = LED_CELL.init(Channel::new());

    spawner.spawn(button_task(io.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(kickoff_task(events.sender()).expect("spawn kickoff_task"));
    spawner.spawn(
        i2c_sensor_task(io.bme280, cmds.receiver(), events.sender())
            .expect("spawn i2c_sensor_task"),
    );
    spawner.spawn(spi_bus_task(io.flash, io.accel).expect("spawn spi_bus_task"));
    spawner.spawn(
        machine_task(events.receiver(), cmds.sender(), leds.sender()).expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(leds.receiver(), io.led).expect("spawn led_worker"));
}
