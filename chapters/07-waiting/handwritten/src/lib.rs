//! Chapter 7's hand-written handshake, kept for Appendix E of Book 1
//! ("Under the hood") and as the comparison for the compiled chart in
//! `../actors/`. It shows what a chart cannot hold in DSL v3: the retry
//! budget and the modem's mood live on the machine, and a superstate handler
//! changes them itself.
//!
//! On the board the compiled chart runs, and the consumer keeps the chart's
//! `after 1s` wait. Here the context records each command and arms a timer,
//! so the machine runs on the PC (`cargo test`) and needs no hardware.

use statig::prelude::*;

/// What the producers report.
#[derive(Clone, Copy, Debug)]
pub enum Event {
    Start,
    StepOk,
    Timeout,
    TimerElapsed,
    ButtonPressed,
}

/// A command for the modem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModemCmd {
    At,
    Ate0,
    Cpin,
    /// A command no modem answers.
    Evil,
}

/// The context the machine borrows at dispatch time.
#[derive(Debug, Default)]
pub struct Bench {
    pub led: bool,
    /// The commands the entry actions sent, in order.
    pub out: Vec<ModemCmd>,
    /// The backoff the machine last asked for, in milliseconds.
    pub armed_ms: Option<u64>,
}

/// The machine. It holds the retry budget and the mood.
pub struct Handshake {
    pub attempts: u8,
    pub evil_mode: bool,
}

impl Default for Handshake {
    fn default() -> Self {
        Self {
            attempts: 0,
            evil_mode: true,
        }
    }
}

#[state_machine(
    initial = "State::idle()",
    state(derive(Debug)),
    superstate(derive(Debug))
)]
impl Handshake {
    #[state(entry_action = "on_enter_idle")]
    fn idle(&mut self, event: &Event, context: &mut Bench) -> Outcome<State> {
        let _ = context;
        match event {
            Event::Start | Event::ButtonPressed => {
                self.attempts = 0;
                Transition(State::sync_at())
            }
            _ => Super,
        }
    }

    #[state(entry_action = "on_enter_failed")]
    fn failed(&mut self, event: &Event) -> Outcome<State> {
        match event {
            Event::Start | Event::ButtonPressed => {
                self.attempts = 0;
                self.evil_mode = !self.evil_mode;
                Transition(State::sync_at())
            }
            _ => Super,
        }
    }

    #[state(entry_action = "on_enter_ready")]
    fn ready(&mut self, event: &Event) -> Outcome<State> {
        match event {
            Event::ButtonPressed => Transition(State::idle()),
            _ => Super,
        }
    }

    #[superstate]
    fn initializing(&mut self, event: &Event) -> Outcome<State> {
        match event {
            Event::ButtonPressed => Transition(State::idle()),
            Event::Timeout => {
                self.attempts = self.attempts.saturating_add(1);
                if self.attempts >= 3 {
                    Transition(State::failed())
                } else {
                    Transition(State::backoff())
                }
            }
            _ => Super,
        }
    }

    #[state(superstate = "initializing", entry_action = "on_enter_sync_at")]
    fn sync_at(event: &Event) -> Outcome<State> {
        match event {
            Event::StepOk => Transition(State::disable_echo()),
            _ => Super,
        }
    }

    #[state(superstate = "initializing", entry_action = "on_enter_disable_echo")]
    fn disable_echo(event: &Event) -> Outcome<State> {
        match event {
            Event::StepOk => Transition(State::check_sim()),
            _ => Super,
        }
    }

    #[state(superstate = "initializing", entry_action = "on_enter_check_sim")]
    fn check_sim(event: &Event) -> Outcome<State> {
        match event {
            Event::StepOk => Transition(State::ready()),
            _ => Super,
        }
    }

    #[state(superstate = "initializing", entry_action = "on_enter_backoff")]
    fn backoff(event: &Event) -> Outcome<State> {
        match event {
            Event::TimerElapsed => Transition(State::sync_at()),
            _ => Super,
        }
    }

    #[action]
    fn on_enter_idle(context: &mut Bench) {
        context.led = false;
    }

    #[action]
    fn on_enter_ready(context: &mut Bench) {
        context.led = true;
    }

    #[action]
    fn on_enter_failed(context: &mut Bench) {
        context.led = false;
    }

    #[action]
    fn on_enter_sync_at(context: &mut Bench) {
        context.out.push(ModemCmd::At);
    }

    #[action]
    fn on_enter_disable_echo(context: &mut Bench) {
        context.out.push(ModemCmd::Ate0);
    }

    #[action]
    fn on_enter_check_sim(&mut self, context: &mut Bench) {
        let cmd = if self.evil_mode {
            ModemCmd::Evil
        } else {
            ModemCmd::Cpin
        };
        context.out.push(cmd);
    }

    #[action]
    fn on_enter_backoff(&mut self, context: &mut Bench) {
        context.armed_ms = Some(1_000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine on its context, past the initial entry actions.
    fn started(evil_mode: bool) -> (StateMachine<Handshake>, Bench) {
        let mut bench = Bench::default();
        let device = Handshake {
            attempts: 0,
            evil_mode,
        };
        let sm = device
            .uninitialized_state_machine()
            .init_with_context(&mut bench)
            .into();
        (sm, bench)
    }

    /// Send a command and let the modem answer.
    fn answer(sm: &mut StateMachine<Handshake>, bench: &mut Bench) {
        sm.handle_with_context(&Event::StepOk, bench);
    }

    #[test]
    fn a_happy_handshake_sends_three_commands_and_lights_the_lamp() {
        let (mut sm, mut bench) = started(false);
        sm.handle_with_context(&Event::Start, &mut bench);
        answer(&mut sm, &mut bench);
        answer(&mut sm, &mut bench);
        answer(&mut sm, &mut bench);
        assert_eq!(bench.out, [ModemCmd::At, ModemCmd::Ate0, ModemCmd::Cpin]);
        assert_eq!(bench.led, true);
        assert!(matches!(sm.state(), State::Ready { .. }));
    }

    #[test]
    fn three_timeouts_fail_and_a_press_restarts_in_the_other_mood() {
        let (mut sm, mut bench) = started(true);
        sm.handle_with_context(&Event::Start, &mut bench);
        for attempt in 1..=2u8 {
            sm.handle_with_context(&Event::StepOk, &mut bench);
            sm.handle_with_context(&Event::StepOk, &mut bench);
            sm.handle_with_context(&Event::Timeout, &mut bench);
            assert_eq!(sm.attempts, attempt);
            assert_eq!(bench.armed_ms, Some(1_000));
            sm.handle_with_context(&Event::TimerElapsed, &mut bench);
        }
        sm.handle_with_context(&Event::StepOk, &mut bench);
        sm.handle_with_context(&Event::StepOk, &mut bench);
        sm.handle_with_context(&Event::Timeout, &mut bench);
        assert!(matches!(sm.state(), State::Failed { .. }));
        assert_eq!(bench.led, false);

        sm.handle_with_context(&Event::ButtonPressed, &mut bench);
        answer(&mut sm, &mut bench);
        answer(&mut sm, &mut bench);
        assert_eq!(bench.out.last(), Some(&ModemCmd::Cpin));
        assert_eq!(sm.attempts, 0);
    }

    #[test]
    fn a_press_aborts_from_any_step() {
        let (mut sm, mut bench) = started(false);
        sm.handle_with_context(&Event::Start, &mut bench);
        sm.handle_with_context(&Event::ButtonPressed, &mut bench);
        assert!(matches!(sm.state(), State::Idle { .. }));
        sm.handle_with_context(&Event::Start, &mut bench);
        sm.handle_with_context(&Event::StepOk, &mut bench);
        sm.handle_with_context(&Event::ButtonPressed, &mut bench);
        assert!(matches!(sm.state(), State::Idle { .. }));
        sm.handle_with_context(&Event::Start, &mut bench);
        sm.handle_with_context(&Event::Timeout, &mut bench);
        sm.handle_with_context(&Event::ButtonPressed, &mut bench);
        assert!(matches!(sm.state(), State::Idle { .. }));
    }

    #[test]
    fn the_superstate_catches_a_timeout_from_every_step() {
        for step_oks in 0..3 {
            let (mut sm, mut bench) = started(false);
            sm.handle_with_context(&Event::Start, &mut bench);
            for _ in 0..step_oks {
                sm.handle_with_context(&Event::StepOk, &mut bench);
            }
            sm.handle_with_context(&Event::Timeout, &mut bench);
            assert!(matches!(sm.state(), State::Backoff { .. }));
            assert_eq!(sm.attempts, 1);
        }
    }
}
