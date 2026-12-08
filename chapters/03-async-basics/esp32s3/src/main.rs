//! 03-async-basics — Chapter 3's combining example on ESP32-S3: blink, count,
//! report as three cooperating tasks; the CPU sleeps between events.
//!
//! External LED + 330R resistor on GPIO4; onboard BOOT button on GPIO0.

#![no_std]
#![no_main]

use defmt::info;
use embassy_executor::Spawner;
use embassy_time::{Duration, Ticker, Timer};
use esp_backtrace as _;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_println as _;

esp_bootloader_esp_idf::esp_app_desc!();

#[embassy_executor::task]
async fn blink(mut led: Output<'static>) {
    loop {
        led.set_high();
        Timer::after(Duration::from_millis(500)).await;
        led.set_low();
        Timer::after(Duration::from_millis(500)).await;
    }
}

#[embassy_executor::task]
async fn watch_button(mut button: Input<'static>) {
    let mut presses = 0u32;
    loop {
        button.wait_for_any_edge().await;
        presses += 1;
        info!("button event #{}", presses);
    }
}

#[embassy_executor::task]
async fn report() {
    let mut ticker = Ticker::every(Duration::from_secs(1));
    loop {
        ticker.next().await;
        info!("uptime {} s", embassy_time::Instant::now().as_secs());
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = esp_hal::timer::timg::TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);

    let led = Output::new(p.GPIO4, Level::High, OutputConfig::default());
    let button = Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up));
    spawner.spawn(defmt::unwrap!(blink(led)));
    spawner.spawn(defmt::unwrap!(watch_button(button)));
    spawner.spawn(defmt::unwrap!(report()));
}
