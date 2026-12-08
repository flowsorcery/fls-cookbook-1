//! 04-first-machine — Chapter 4: the compiled `ch04-blinky` chart hosted in
//! an Embassy task (Recipe 4.2 and the combining section) on ESP32-S3.
//!
//! External LED + 330R resistor on GPIO4; onboard BOOT button on GPIO0.
//! Pins and clocks live in `cookbook-boards` (`Board::init`).

#![no_std]
#![no_main]

use ch04_first_machine_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::{Board, ButtonInput, LedOutput, BUTTON_DEBOUNCE};
use defmt::info;
use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Ticker, Timer};
use esp_backtrace as _;
use esp_hal as _;
use esp_println as _;
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

type EventTx = Sender<'static, CriticalSectionRawMutex, HsmEvent, 16>;
type EventRx = Receiver<'static, CriticalSectionRawMutex, HsmEvent, 16>;

// Rule M2/M5: CriticalSectionRawMutex: esp_rtos requires it here.
static EVENTS: StaticCell<Channel<CriticalSectionRawMutex, HsmEvent, 16>> = StaticCell::new();

/// Layer 2: the timer reports a tick. It is a producer of events.
#[embassy_executor::task]
async fn timer_producer(events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_millis(500));
    loop {
        ticker.next().await;
        let _ = events.try_send(HsmEvent::TimerElapsed);
    }
}

/// Layer 2: the button reports a press after it has settled.
#[embassy_executor::task]
async fn button_producer(mut button: ButtonInput, events: EventTx) {
    loop {
        button.wait_for_falling_edge().await;
        Timer::after(BUTTON_DEBOUNCE).await;
        if button.is_low() {
            events.send(HsmEvent::ButtonPressed).await;
        }
    }
}

/// The seam: chart actions become LED writes, in the order the chart emits
/// them. `blinky_task` is Layers 3 and 4: it steps the chart and hands the
/// actions it emits to this function.
fn dispatch_actions(acts: &[Option<&'static str>], led: &mut LedOutput) {
    for &action in acts.iter().flatten() {
        match action {
            "set_led_high" => led.set_high(),
            "set_led_low" => led.set_low(),
            _ => {}
        }
    }
}

#[embassy_executor::task]
async fn blinky_task(events: EventRx, mut led: LedOutput) {
    let mut rt = HsmRuntime::new(0);
    let (acts, n) = rt.drain_actions();
    dispatch_actions(&acts[..n], &mut led);
    loop {
        let event = events.receive().await;
        let name = event.as_str();
        let (snap, acts, n, _, _) = rt.step_and_collect(event);
        dispatch_actions(&acts[..n], &mut led);
        info!("{} -> {}", name, snap.leaf_state);
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let io = Board::init(spawner).await;
    info!("04-first-machine esp32s3 ready");

    let events = EVENTS.init(Channel::new());

    spawner.spawn(timer_producer(events.sender()).expect("spawn timer_producer"));
    spawner.spawn(button_producer(io.button, events.sender()).expect("spawn button_producer"));
    spawner.spawn(blinky_task(events.receiver(), io.led).expect("spawn blinky_task"));
}
