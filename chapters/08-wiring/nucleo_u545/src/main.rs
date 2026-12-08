//! Chapter 8: Wiring Tasks Together — Channels and Sharing — Nucleo-U545RE.
//!
//! Demonstrates:
//! - Recipe 8.1: Multiple producers feeding a typed `EVENTS` spine via `Sender`/`Receiver`
//! - Recipe 8.2: Decoupled machine (`ch08_wiring_actors`) + driver worker via command channel
//! - Recipe 8.3: Channel-to-owner `led_worker` (`LedCmd`) + `send` vs `try_send` backpressure
//!
//! Hardware pins and clocks are isolated in `cookbook-boards` (`Board::init`).

#![no_std]
#![no_main]

use ch08_wiring_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::{Board, ButtonInput, LedOutput, BUTTON_DEBOUNCE};
use defmt::{info, warn};
use defmt_rtt as _;
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_stm32 as _;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{with_timeout, Duration, Instant, Ticker, Timer};
use panic_probe as _;
use static_cell::StaticCell;

#[derive(defmt::Format, Clone, Copy)]
enum AppEvent {
    Start,
    StepOk,
    Timeout,
    ButtonPressed,
    Heartbeat,
}

#[derive(defmt::Format, Clone, Copy)]
enum DriverCmd {
    SendAt,
    SendAte0,
    SendCpin,
}

#[derive(defmt::Format, Clone, Copy)]
enum LedCmd {
    Off,
    Solid,
    BlinkFast,
}

type EventTx = Sender<'static, ThreadModeRawMutex, AppEvent, 16>;
type EventRx = Receiver<'static, ThreadModeRawMutex, AppEvent, 16>;
type DriverCmdTx = Sender<'static, ThreadModeRawMutex, DriverCmd, 8>;
type DriverCmdRx = Receiver<'static, ThreadModeRawMutex, DriverCmd, 8>;
type LedCmdTx = Sender<'static, ThreadModeRawMutex, LedCmd, 8>;
type LedCmdRx = Receiver<'static, ThreadModeRawMutex, LedCmd, 8>;

// Rule M2/M5: ThreadModeRawMutex — all tasks share the single thread-mode executor (no ISR/multicore access).
static EVENTS_CELL: StaticCell<Channel<ThreadModeRawMutex, AppEvent, 16>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to driver worker.
static DRIVER_CMD_CELL: StaticCell<Channel<ThreadModeRawMutex, DriverCmd, 8>> = StaticCell::new();
// Rule M2/M5: ThreadModeRawMutex — single thread-mode executor channel to LED worker.
static LED_CMD_CELL: StaticCell<Channel<ThreadModeRawMutex, LedCmd, 8>> = StaticCell::new();

#[embassy_executor::task]
async fn button_task(mut button: ButtonInput, events: EventTx) {
    loop {
        button.wait_for_falling_edge().await;
        loop {
            let quiet = Timer::after(BUTTON_DEBOUNCE);
            match select(quiet, button.wait_for_any_edge()).await {
                Either::First(_) => break,
                Either::Second(_) => continue,
            }
        }
        if button.is_low() {
            // Commands / user input must not be lost -> lossless send().await.
            events.send(AppEvent::ButtonPressed).await;
        }
    }
}

#[embassy_executor::task]
async fn heartbeat_task(events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_secs(1));
    loop {
        ticker.next().await;
        // Heartbeats are meaningful only while fresh -> lossy try_send.
        let _ = events.try_send(AppEvent::Heartbeat);
    }
}

#[embassy_executor::task]
async fn kickoff_task(events: EventTx) {
    Timer::after(Duration::from_millis(300)).await;
    events.send(AppEvent::Start).await;
}

#[embassy_executor::task]
async fn driver_task(cmds: DriverCmdRx, events: EventTx) {
    let mut cycle: u8 = 0;
    loop {
        match cmds.receive().await {
            DriverCmd::SendAt | DriverCmd::SendAte0 => {
                Timer::after(Duration::from_millis(40)).await;
                events.send(AppEvent::StepOk).await;
            }
            DriverCmd::SendCpin => {
                cycle = cycle.wrapping_add(1);
                let sim_hang = cycle % 4 == 1;
                let work = async {
                    if sim_hang {
                        core::future::pending::<()>().await;
                    } else {
                        Timer::after(Duration::from_millis(40)).await;
                    }
                };
                match with_timeout(Duration::from_millis(750), work).await {
                    Ok(()) => events.send(AppEvent::StepOk).await,
                    Err(_) => events.send(AppEvent::Timeout).await,
                }
            }
        }
    }
}

/// The end of the chart's own wait, its one-second backoff. A wait is
/// measured from the moment the chart enters the state that has it.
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
    async fn next(&mut self, events: &EventRx) -> Option<AppEvent> {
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

fn dispatch_action(action: &str, driver_cmd: &DriverCmdTx) {
    match action {
        "send_at" => {
            let _ = driver_cmd.try_send(DriverCmd::SendAt);
        }
        "send_ate0" => {
            let _ = driver_cmd.try_send(DriverCmd::SendAte0);
        }
        "send_cpin" => {
            let _ = driver_cmd.try_send(DriverCmd::SendCpin);
        }
        _ => {}
    }
}

#[embassy_executor::task]
async fn machine_task(events: EventRx, driver_cmd: DriverCmdTx, led_cmd: LedCmdTx) {
    let mut rt = HsmRuntime::new(0);
    let mut attempts: i32 = 0;
    let mut wait = Wait::new();
    let initial = rt.snapshot();
    let mut last_leaf = initial.leaf_state;
    info!("[machine] initial state: {}", last_leaf);
    let (init_acts, n) = rt.drain_actions();
    for &action in init_acts[..n].iter().flatten() {
        dispatch_action(action, &driver_cmd);
    }
    wait.follow(initial.state_path, initial.active_delay_us);

    loop {
        // The chart gives the button its meaning in each state, so the
        // consumer forwards the press as it is (Recipe 8.1).
        let ev = match wait.next(&events).await {
            None => HsmEvent::__After,
            Some(AppEvent::Heartbeat) => continue,
            Some(AppEvent::Start) => HsmEvent::Start,
            Some(AppEvent::StepOk) => HsmEvent::StepOk,
            Some(AppEvent::Timeout) => HsmEvent::Timeout,
            Some(AppEvent::ButtonPressed) => HsmEvent::ButtonPressed,
        };

        let (snap, acts, n, _, _) = rt.step_and_collect(ev);
        wait.follow(snap.state_path, snap.active_delay_us);
        if snap.leaf_state != last_leaf {
            info!("[machine] {} -> {}", last_leaf, snap.leaf_state);
            last_leaf = snap.leaf_state;
            // The bench lamp shows progress (Recipe 8.3): the LED worker
            // owns the pin, and the consumer sends it the mode.
            let led = match last_leaf {
                "Idle" => LedCmd::Off,
                "Ready" => LedCmd::Solid,
                "Failed" => {
                    warn!("[machine] handshake failed after {} attempts", attempts);
                    LedCmd::BlinkFast
                }
                _ => LedCmd::BlinkFast,
            };
            let _ = led_cmd.try_send(led);
        }

        // The retry budget is the seam's to keep (Recipe 7.3).
        for &action in acts[..n].iter().flatten() {
            match action {
                "reset_attempts" => attempts = 0,
                "send_at" => attempts += 1,
                _ => {}
            }
            dispatch_action(action, &driver_cmd);
        }
        rt.set_slot("attempts", attempts).expect("attempts slot");
    }
}

#[embassy_executor::task]
async fn led_worker(cmds: LedCmdRx, mut led: LedOutput) {
    let mut mode = LedCmd::Off;
    let mut ticker = Ticker::every(Duration::from_millis(120));
    loop {
        match mode {
            LedCmd::Off => {
                led.set_low();
                mode = cmds.receive().await;
            }
            LedCmd::Solid => {
                led.set_high();
                mode = cmds.receive().await;
            }
            LedCmd::BlinkFast => match select(ticker.next(), cmds.receive()).await {
                Either::First(_) => led.toggle(),
                Either::Second(next_mode) => mode = next_mode,
            },
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    let io = Board::init(spawner).await;
    info!("08-wiring nucleo_u545 ready");

    let events = EVENTS_CELL.init(Channel::new());
    let driver_cmd = DRIVER_CMD_CELL.init(Channel::new());
    let led_cmd = LED_CMD_CELL.init(Channel::new());

    spawner.spawn(button_task(io.button, events.sender()).expect("spawn button_task"));
    spawner.spawn(heartbeat_task(events.sender()).expect("spawn heartbeat_task"));
    spawner.spawn(kickoff_task(events.sender()).expect("spawn kickoff_task"));
    spawner.spawn(driver_task(driver_cmd.receiver(), events.sender()).expect("spawn driver_task"));
    spawner.spawn(
        machine_task(events.receiver(), driver_cmd.sender(), led_cmd.sender())
            .expect("spawn machine_task"),
    );
    spawner.spawn(led_worker(led_cmd.receiver(), io.led).expect("spawn led_worker"));
}
