//! 03-async-basics — Chapter 3's combining example: blink, count, report as
//! three cooperating tasks; the CPU sleeps between events.

#![no_std]
#![no_main]

use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32::exti::{self, ExtiInput};
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::mode::Async;
use embassy_time::{Duration, Ticker, Timer};
use panic_probe as _;

embassy_stm32::bind_interrupts!(struct Irqs {
    EXTI13 => exti::InterruptHandler<embassy_stm32::interrupt::typelevel::EXTI13>;
});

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
async fn watch_button(mut button: ExtiInput<'static, Async>) {
    let mut presses = 0;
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
    let p = embassy_stm32::init(Default::default());
    let led = Output::new(p.PA5, Level::High, Speed::Low);
    let button = ExtiInput::new(p.PC13, p.EXTI13, Pull::Up, Irqs);
    spawner.spawn(defmt::unwrap!(blink(led)));
    spawner.spawn(defmt::unwrap!(watch_button(button)));
    spawner.spawn(defmt::unwrap!(report()));
}
