//! 00-blinky — ESP32-S3 variant (Chapters 1 & 3).
//! Wire an external LED + ~330R resistor to GPIO4 (Appendix A.3).

#![no_std]
#![no_main]

use defmt::info;
use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use esp_backtrace as _;
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_println as _;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(_spawner: Spawner) {
    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = esp_hal::timer::timg::TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);
    info!("blinky ready");
    let mut led = Output::new(p.GPIO4, Level::High, OutputConfig::default());
    loop {
        led.set_high();
        info!("led on");
        Timer::after(Duration::from_millis(500)).await;
        led.set_low();
        info!("led off");
        Timer::after(Duration::from_millis(500)).await;
    }
}
