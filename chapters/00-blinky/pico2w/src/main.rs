//! 00-blinky — Pico 2 W variant (Chapters 1 & 3).
//! The Pico 2 W's onboard LED hangs off the WiFi chip (book Chapter 3 note):
//! wire an LED + ~330R resistor from the pin below to GND.

#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_rp::gpio::{Level, Output};
use embassy_time::{Duration, Timer};
use panic_probe as _;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    info!("blinky ready");
    let mut led = Output::new(p.PIN_15, Level::High);
    loop {
        led.set_high();
        info!("led on");
        Timer::after(Duration::from_millis(500)).await;
        led.set_low();
        info!("led off");
        Timer::after(Duration::from_millis(500)).await;
    }
}
