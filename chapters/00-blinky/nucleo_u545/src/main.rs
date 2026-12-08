//! 00-blinky — the book's first example (Chapters 1 & 3).
//! Nucleo-U545RE: user LED on PA5. Flash + log: `cargo run --release`.

#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_time::{Duration, Timer};
use panic_probe as _;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_stm32::init(Default::default());
    info!("blinky ready");
    let mut led = Output::new(p.PA5, Level::High, Speed::Low);
    loop {
        led.set_high();
        info!("led on");
        Timer::after(Duration::from_millis(500)).await;
        led.set_low();
        info!("led off");
        Timer::after(Duration::from_millis(500)).await;
    }
}
