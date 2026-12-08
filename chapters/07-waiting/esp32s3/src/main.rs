//! 07-waiting — Chapter 7: the compiled `ch07-handshake` chart on ESP32-S3.
//! A loopback modem answers each command in 50 ms, and not at all to `CPIN?`
//! during the first handshake, so the timeouts, the backoff and the failure
//! all show without a real modem. A press on the button starts a handshake.
//!
//! External LED + 330R resistor on GPIO4 (the modem is ready); onboard
//! BOOT button on GPIO0. Pins and clocks live in `cookbook-boards`
//! (`Board::init`).

#![no_std]
#![no_main]

use ch07_waiting_actors::machine::{HsmEvent, HsmRuntime};
use cookbook_boards::{Board, ButtonInput, LedOutput, BUTTON_DEBOUNCE};
use defmt::{info, warn};
use embassy_executor::Spawner;
use embassy_futures::select::{select, Either};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::{Channel, Receiver, Sender};
use embassy_time::{with_timeout, Duration, Instant, Ticker, Timer};
use esp_backtrace as _;
use esp_hal as _;
use esp_println as _;
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

/// What the producers report. A `Heartbeat` is a liveness signal: the
/// consumer lets it fall through (Rule R6).
#[derive(Clone, Copy)]
enum AppEvent {
    Machine(HsmEvent),
    Heartbeat,
}

/// A command for the loopback modem.
#[derive(defmt::Format, Clone, Copy)]
enum ModemCmd {
    At,
    Ate0,
    Cpin,
}

type EventTx = Sender<'static, CriticalSectionRawMutex, AppEvent, 16>;
type EventRx = Receiver<'static, CriticalSectionRawMutex, AppEvent, 16>;
type ModemTx = Sender<'static, CriticalSectionRawMutex, ModemCmd, 4>;
type ModemRx = Receiver<'static, CriticalSectionRawMutex, ModemCmd, 4>;

// Rule M2/M5: CriticalSectionRawMutex: esp_rtos requires it here.
static EVENTS: StaticCell<Channel<CriticalSectionRawMutex, AppEvent, 16>> = StaticCell::new();
static MODEM_CMD: StaticCell<Channel<CriticalSectionRawMutex, ModemCmd, 4>> = StaticCell::new();

/// Layer 2: the button reports a press once the line has been quiet for
/// 20 ms. A new edge inside the quiet window restarts the settling.
#[embassy_executor::task]
async fn button_producer(mut button: ButtonInput, events: EventTx) {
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
            events
                .send(AppEvent::Machine(HsmEvent::ButtonPressed))
                .await;
        }
    }
}

/// Layer 2: a liveness signal, one beat a second. It never waits for the
/// consumer, so a full channel drops a beat (Rule R6).
#[embassy_executor::task]
async fn heartbeat_producer(events: EventTx) {
    let mut ticker = Ticker::every(Duration::from_secs(1));
    loop {
        ticker.next().await;
        let _ = events.try_send(AppEvent::Heartbeat);
    }
}

/// The loopback modem: 50 ms to answer, and no answer to `CPIN?` during the
/// first handshake, so its three attempts fail.
async fn respond(handshakes: u32, cmd: ModemCmd) {
    match cmd {
        ModemCmd::Cpin if handshakes <= 3 => core::future::pending::<()>().await,
        _ => Timer::after(Duration::from_millis(50)).await,
    }
}

/// Layer 2: the modem worker. It races each reply against 2 s and reports
/// the outcome as an ordinary event (Recipe 7.2).
#[embassy_executor::task]
async fn modem_task(cmds: ModemRx, events: EventTx) {
    let mut handshakes: u32 = 0;
    loop {
        let cmd = cmds.receive().await;
        if matches!(cmd, ModemCmd::At) {
            handshakes = handshakes.wrapping_add(1);
        }
        let reply = respond(handshakes, cmd);
        match with_timeout(Duration::from_secs(2), reply).await {
            Ok(()) => events.send(AppEvent::Machine(HsmEvent::StepOk)).await,
            Err(_) => {
                warn!("[modem] no answer to {:?}", cmd);
                events.send(AppEvent::Machine(HsmEvent::Timeout)).await;
            }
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

/// The seam: the chart's actions become modem commands and lamp writes, and
/// they alone change the one value the chart cannot hold, the retry budget.
/// The seam counts one attempt per `send_at` and clears the budget when the
/// chart says so.
fn dispatch(
    acts: &[Option<&'static str>],
    attempts: &mut i32,
    modem: &ModemTx,
    led: &mut LedOutput,
) {
    for &action in acts.iter().flatten() {
        match action {
            "reset_attempts" => *attempts = 0,
            "send_at" => {
                *attempts += 1;
                let _ = modem.try_send(ModemCmd::At);
            }
            "send_ate0" => {
                let _ = modem.try_send(ModemCmd::Ate0);
            }
            "send_cpin" => {
                let _ = modem.try_send(ModemCmd::Cpin);
            }
            "led_on" => led.set_high(),
            "led_off" => led.set_low(),
            _ => {}
        }
    }
}

/// Layers 3 and 4: the consumer task steps the chart, hands it the budget
/// through the `attempts` slot, and dispatches every action in order.
#[embassy_executor::task]
async fn handshake_task(events: EventRx, modem: ModemTx, mut led: LedOutput) {
    let mut rt = HsmRuntime::new(0);
    let mut attempts: i32 = 0;
    let mut wait = Wait::new();
    let (acts, n) = rt.drain_actions();
    dispatch(&acts[..n], &mut attempts, &modem, &mut led);
    let snap = rt.snapshot();
    wait.follow(snap.state_path, snap.active_delay_us);
    loop {
        let event = match wait.next(&events).await {
            None => HsmEvent::__After,
            Some(AppEvent::Heartbeat) => continue,
            Some(AppEvent::Machine(event)) => event,
        };
        let (snap, acts, n, _, _) = rt.step_and_collect(event);
        dispatch(&acts[..n], &mut attempts, &modem, &mut led);
        rt.set_slot("attempts", attempts).expect("attempts slot");
        wait.follow(snap.state_path, snap.active_delay_us);
        info!(
            "{} -> {} (attempts {})",
            event.as_str(),
            snap.leaf_state,
            attempts
        );
    }
}

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let io = Board::init(spawner).await;
    info!("07-waiting esp32s3 ready");

    let events = EVENTS.init(Channel::new());
    let modem_cmd = MODEM_CMD.init(Channel::new());

    spawner.spawn(button_producer(io.button, events.sender()).expect("spawn button_producer"));
    spawner.spawn(heartbeat_producer(events.sender()).expect("spawn heartbeat_producer"));
    spawner.spawn(modem_task(modem_cmd.receiver(), events.sender()).expect("spawn modem_task"));
    spawner.spawn(
        handshake_task(events.receiver(), modem_cmd.sender(), io.led)
            .expect("spawn handshake_task"),
    );
}
