//! 03-async-basics — Chapter 3's combining example on Pico 2 W: blink, count,
//! report as three cooperating tasks; the CPU sleeps between events.
//!
//! External LED + 330R resistor on GP15; tactile button on GP14 to GND.

#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_time::{Duration, Ticker, Timer};
use panic_probe as _;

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

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    let led = Output::new(p.PIN_15, Level::High);
    let button = Input::new(p.PIN_14, Pull::Up);
    spawner.spawn(defmt::unwrap!(blink(led)));
    spawner.spawn(defmt::unwrap!(watch_button(button)));
    spawner.spawn(defmt::unwrap!(report()));
}
