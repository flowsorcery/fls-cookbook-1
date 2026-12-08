//! 02-gentle — Chapter 2 recipes on the ESP32-S3: blocking blink (2.1) and
//! polled button (2.2). Deliberately un-async: this is the baseline the book
//! climbs away from.
//!
//! External LED + 330R resistor on GPIO4; onboard BOOT button on GPIO0.

#![no_std]
#![no_main]

use defmt::info;
use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_println as _;

esp_bootloader_esp_idf::esp_app_desc!();

/// 1 runs Recipe 2.1, the blocking blink. 2 runs Recipe 2.2, which is also
/// the chapter's combining example: the LED follows the button.
const RECIPE: u8 = 2;

#[esp_rtos::main]
async fn main(_spawner: Spawner) {
    let p = esp_hal::init(esp_hal::Config::default());
    let timg0 = esp_hal::timer::timg::TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);
    info!("02-gentle esp32s3 ready");
    let led = Output::new(p.GPIO4, Level::High, OutputConfig::default());
    let button = Input::new(p.GPIO0, InputConfig::default().with_pull(Pull::Up));
    match RECIPE {
        1 => blocking_blink(led),
        _ => polled_button(led, button),
    }
}

/// Recipe 2.1: a plain loop that toggles the pin and burns CPU cycles.
fn blocking_blink(mut led: Output<'static>) {
    loop {
        led.set_high();
        for i in 0..15_000_000 {
            core::hint::black_box(i);
        }
        led.set_low();
        for i in 0..15_000_000 {
            core::hint::black_box(i);
        }
    }
}

/// Recipe 2.2 and the combining example: the LED follows the button.
fn polled_button(mut led: Output<'static>, button: Input<'static>) {
    loop {
        if button.is_low() {
            led.set_high();
        } else {
            led.set_low();
        }
    }
}
