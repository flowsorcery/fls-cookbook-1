//! 05-statig-basics — Chapter 5: the compiled `ch05-traffic-light` chart on
//! Nucleo-U545RE. Entry and exit actions own the three lamps.
//!
//! Three external LEDs + 330R resistors on PB10 (red), PB5 (amber) and
//! PA8 (green); user button on PC13.
//! Pins and clocks live in `cookbook-boards` (`Board::init`).

#![no_std]
#![no_main]

use ch05_statig_basics_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::{Board, ButtonInput, TrafficLight, BUTTON_DEBOUNCE};
use defmt::info;
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_stm32 as _;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Ticker, Timer};
use panic_probe as _;
use static_cell::StaticCell;

type EventTx = Sender<'static, ThreadModeRawMutex, HsmEvent, 16>;
type EventRx = Receiver<'static, ThreadModeRawMutex, HsmEvent, 16>;

// Rule M2/M5: ThreadModeRawMutex: one thread-mode executor, no ISR access.
static EVENTS: StaticCell<Channel<ThreadModeRawMutex, HsmEvent, 16>> = StaticCell::new();

/// Layer 2: the timer reports a tick every 3 s. It is a producer of events.
#[embassy_executor::task]
async fn tick_producer(events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_secs(3));
    loop {
        ticker.next().await;
        let _ = events.try_send(HsmEvent::Tick);
    }
}

/// Layer 2: the button reports a press after it has settled.
#[embassy_executor::task]
async fn button_producer(mut button: ButtonInput, events: EventTx) {
    loop {
        button.wait_for_falling_edge().await;
        Timer::after(BUTTON_DEBOUNCE).await;
        if button.is_low() {
            events.send(HsmEvent::Pedestrian).await;
        }
    }
}

/// The seam: chart actions become lamp writes, in the order the chart emits
/// them.
fn dispatch_actions(acts: &[Option<&'static str>], lamps: &mut TrafficLight) {
    for &action in acts.iter().flatten() {
        match action {
            "red_on" => lamps.red.set_high(),
            "red_off" => lamps.red.set_low(),
            "amber_on" => lamps.amber.set_high(),
            "amber_off" => lamps.amber.set_low(),
            "green_on" => lamps.green.set_high(),
            "green_off" => lamps.green.set_low(),
            _ => {}
        }
    }
}

/// Layers 3 and 4: the consumer task steps the chart and hands the actions
/// it emits to `dispatch_actions`.
#[embassy_executor::task]
async fn traffic_task(events: EventRx, mut lamps: TrafficLight) {
    let mut rt = HsmRuntime::new(0);
    let (acts, n) = rt.drain_actions();
    dispatch_actions(&acts[..n], &mut lamps);
    loop {
        let event = events.receive().await;
        let (snap, acts, n, _, _) = rt.step_and_collect(event);
        dispatch_actions(&acts[..n], &mut lamps);
        info!("{} -> {}", event.as_str(), snap.leaf_state);
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let io = Board::init(spawner).await;
    info!("05-statig-basics nucleo_u545 ready");

    let events = EVENTS.init(Channel::new());

    spawner.spawn(tick_producer(events.sender()).expect("spawn tick_producer"));
    spawner.spawn(button_producer(io.button, events.sender()).expect("spawn button_producer"));
    spawner.spawn(traffic_task(events.receiver(), io.traffic_light).expect("spawn traffic_task"));
}
