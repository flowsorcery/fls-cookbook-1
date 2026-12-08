//! 02-gentle — Chapter 2 recipes on the Nucleo: blocking blink (2.1) and
//! polled button (2.2). Deliberately un-async: this is the baseline the book
//! climbs away from.

#![no_std]
#![no_main]

use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::gpio::{Input, Level, Output, Pull, Speed};
use panic_probe as _;

/// 1 runs Recipe 2.1, the blocking blink. 2 runs Recipe 2.2, which is also
/// the chapter's combining example: the LED follows the button.
const RECIPE: u8 = 2;

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_stm32::init(Default::default());
    let led = Output::new(p.PA5, Level::High, Speed::Low);
    let button = Input::new(p.PC13, Pull::Up);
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
