//! 06-hierarchy — Chapter 6: two compiled charts on ESP32-S3.
//! `ch06-modes` runs the modes device and its settings menu; `ch06-countdown`
//! runs a lamp that stays on for ten seconds after a press.
//!
//! External LED + 330R resistor on GPIO4 (the device is active); the green
//! traffic-light lamp on GPIO18 (the countdown); onboard BOOT button on GPIO0.
//! Pins and clocks live in `cookbook-boards` (`Board::init`).

#![no_std]
#![no_main]

use ch06_hierarchy_actors::countdown::{HsmEvent as CountdownEvent, HsmRuntime as Countdown};
use ch06_hierarchy_actors::modes::{HsmEvent as ModesEvent, HsmRuntime as Modes};
use cookbook_boards::{Board, ButtonInput, LedOutput, BUTTON_DEBOUNCE};
use defmt::info;
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{Duration, Instant, Timer};
use esp_backtrace as _;
use esp_hal as _;
use esp_println as _;
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

const SETTINGS: usize = 4;

type ModesTx = Sender<'static, CriticalSectionRawMutex, ModesEvent, 16>;
type ModesRx = Receiver<'static, CriticalSectionRawMutex, ModesEvent, 16>;
type CountdownTx = Sender<'static, CriticalSectionRawMutex, CountdownEvent, 16>;
type CountdownRx = Receiver<'static, CriticalSectionRawMutex, CountdownEvent, 16>;

// Rule M2/M5: CriticalSectionRawMutex: esp_rtos requires it here.
// Layer 3: one channel per machine.
static MODES: StaticCell<Channel<CriticalSectionRawMutex, ModesEvent, 16>> = StaticCell::new();
static COUNTDOWN: StaticCell<Channel<CriticalSectionRawMutex, CountdownEvent, 16>> =
    StaticCell::new();

/// The machine's memory, which a chart cannot hold in DSL v3: the stored
/// settings, the cursor and the draft. Only the chart's actions change it.
struct Memory {
    settings: [i16; SETTINGS],
    cursor: usize,
    draft: i16,
}

/// Layer 2: a scripted user drives the modes device, one event a second.
#[embassy_executor::task]
async fn scenario_producer(events: ModesTx) {
    let script = [
        ModesEvent::Start,
        ModesEvent::OpenMenu,
        ModesEvent::Up,
        ModesEvent::Select,
        ModesEvent::Up,
        ModesEvent::Up,
        ModesEvent::Confirm,
        ModesEvent::Select,
        ModesEvent::Down,
        ModesEvent::Back,
        ModesEvent::Close,
        ModesEvent::Pause,
        ModesEvent::Resume,
        ModesEvent::Cancel,
        ModesEvent::Wake,
        ModesEvent::Cancel,
    ];
    loop {
        for event in script {
            Timer::after(Duration::from_secs(1)).await;
            events.send(event).await;
        }
        Timer::after(Duration::from_secs(2)).await;
    }
}

/// The seam of the modes chart: each action changes the memory or the lamp.
fn dispatch(action: &str, mem: &mut Memory, led: &mut LedOutput) {
    match action {
        "led_on" => led.set_high(),
        "led_off" => led.set_low(),
        "cursor_up" => mem.cursor = (mem.cursor + 1) % SETTINGS,
        "cursor_down" => mem.cursor = (mem.cursor + SETTINGS - 1) % SETTINGS,
        "load_setting" => mem.draft = mem.settings[mem.cursor],
        "draft_up" => mem.draft += 1,
        "draft_down" => mem.draft -= 1,
        "write_setting" => {
            mem.settings[mem.cursor] = mem.draft;
            info!("[settings] {} = {}", mem.cursor, mem.draft);
        }
        _ => {}
    }
}

/// Layers 3 and 4: one consumer task per machine.
#[embassy_executor::task]
async fn modes_task(events: ModesRx, mut led: LedOutput) {
    let mut rt = Modes::new(0);
    let mut mem = Memory {
        settings: [0; SETTINGS],
        cursor: 0,
        draft: 0,
    };
    let (acts, n) = rt.drain_actions();
    for &action in acts[..n].iter().flatten() {
        dispatch(action, &mut mem, &mut led);
    }
    loop {
        let event = events.receive().await;
        let (snap, acts, n, _, _) = rt.step_and_collect(event);
        for &action in acts[..n].iter().flatten() {
            dispatch(action, &mut mem, &mut led);
        }
        info!("modes: {} -> {}", event.as_str(), snap.leaf_state);
    }
}

/// Layer 2: the button reports a press after it has settled.
#[embassy_executor::task]
async fn button_producer(mut button: ButtonInput, events: CountdownTx) {
    loop {
        button.wait_for_falling_edge().await;
        Timer::after(BUTTON_DEBOUNCE).await;
        if button.is_low() {
            events.send(CountdownEvent::ButtonPressed).await;
        }
    }
}

/// The end of the chart's own wait. A wait is measured from the moment the
/// chart enters a state that has one; an event that leaves the state
/// unchanged does not restart it.
struct Wait {
    path: &'static str,
    deadline: Option<Instant>,
}

impl Wait {
    fn new() -> Self {
        Self {
            path: "",
            deadline: None,
        }
    }

    /// Call after every step.
    fn follow(&mut self, path: &'static str, delay_us: Option<u64>) {
        if path != self.path {
            self.path = path;
            self.deadline = delay_us.map(|us| Instant::now() + Duration::from_micros(us));
        }
    }

    /// A producer's event, or `None` when the wait ends.
    async fn next(&mut self, events: &CountdownRx) -> Option<CountdownEvent> {
        let deadline = self.deadline;
        match deadline {
            Some(at) => match select(events.receive(), Timer::at(at)).await {
                Either::First(event) => Some(event),
                Either::Second(()) => {
                    self.deadline = None;
                    None
                }
            },
            None => Some(events.receive().await),
        }
    }
}

/// The seam of the countdown chart: its actions become lamp writes.
fn dispatch_lamp(acts: &[Option<&'static str>], lamp: &mut LedOutput) {
    for &action in acts.iter().flatten() {
        match action {
            "led_on" => lamp.set_high(),
            "led_off" => lamp.set_low(),
            _ => {}
        }
    }
}

#[embassy_executor::task]
async fn countdown_task(events: CountdownRx, mut lamp: LedOutput) {
    let mut rt = Countdown::new(0);
    let mut wait = Wait::new();
    let (acts, n) = rt.drain_actions();
    dispatch_lamp(&acts[..n], &mut lamp);
    let snap = rt.snapshot();
    wait.follow(snap.state_path, snap.active_delay_us);
    loop {
        let event = match wait.next(&events).await {
            Some(event) => event,
            None => CountdownEvent::__After,
        };
        let (snap, acts, n, _, _) = rt.step_and_collect(event);
        dispatch_lamp(&acts[..n], &mut lamp);
        wait.follow(snap.state_path, snap.active_delay_us);
        info!("countdown: {} -> {}", event.as_str(), snap.leaf_state);
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let io = Board::init(spawner).await;
    info!("06-hierarchy esp32s3 ready");

    let modes = MODES.init(Channel::new());
    let countdown = COUNTDOWN.init(Channel::new());

    spawner.spawn(scenario_producer(modes.sender()).expect("spawn scenario_producer"));
    spawner.spawn(modes_task(modes.receiver(), io.led).expect("spawn modes_task"));
    spawner.spawn(button_producer(io.button, countdown.sender()).expect("spawn button_producer"));
    spawner.spawn(
        countdown_task(countdown.receiver(), io.traffic_light.green).expect("spawn countdown_task"),
    );
}
