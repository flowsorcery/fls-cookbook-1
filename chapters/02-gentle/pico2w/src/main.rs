//! 02-gentle — Chapter 2 recipes on the Pico 2 W: blocking blink (2.1) and
//! polled button (2.2). Deliberately un-async: this is the baseline the book
//! climbs away from.
//!
//! External LED + 330R resistor on GP15; tactile button on GP14 to GND.

#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use panic_probe as _;

/// 1 runs Recipe 2.1, the blocking blink. 2 runs Recipe 2.2, which is also
/// the chapter's combining example: the LED follows the button.
const RECIPE: u8 = 2;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_rp::init(Default::default());
    info!("02-gentle pico2w ready");
    let led = Output::new(p.PIN_15, Level::High);
    let button = Input::new(p.PIN_14, Pull::Up);
    match RECIPE {
        1 => blocking_blink(led),
        _ => polled_button(led, button),
    }
}

/// Recipe 2.1: a plain loop that toggles the pin and burns CPU cycles.
fn blocking_blink(mut led: Output<'static>) {
    loop {
        led.set_high();
        cortex_m::asm::delay(15_000_000);
        led.set_low();
        cortex_m::asm::delay(15_000_000);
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
