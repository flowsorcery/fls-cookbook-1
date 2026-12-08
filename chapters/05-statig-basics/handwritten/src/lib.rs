//! Chapter 5's hand-written traffic light, kept for Appendix E of Book 1
//! ("Under the hood") and as the comparison for the compiled chart in
//! `../actors/`. It shows, written by hand, what the compiler generates:
//! entry and exit actions, a guard on machine data, the four introspection
//! callbacks, and a context that carries the outputs.
//!
//! On the board the context held three pins. Here it holds three levels and
//! a log, so the machine runs on the PC (`cargo test`) and needs no hardware.

use statig::prelude::*;

/// What the producers report: a timer tick or a pedestrian request.
#[derive(Clone, Copy, Debug)]
pub enum Event {
    Tick,
    PedestrianRequested,
}

/// Three lamps, each on or off.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Lamps {
    pub red: bool,
    pub amber: bool,
    pub green: bool,
}

/// The context the machine borrows at dispatch time.
#[derive(Debug, Default)]
pub struct Bench {
    pub lamps: Lamps,
    /// One line per dispatch and per transition, as the four callbacks write it.
    pub log: Vec<String>,
}

impl Bench {
    fn set(&mut self, lamp: &str, on: bool) {
        match lamp {
            "red" => self.lamps.red = on,
            "amber" => self.lamps.amber = on,
            "green" => self.lamps.green = on,
            _ => {}
        }
        self.log
            .push(format!("{lamp} {}", if on { "on" } else { "off" }));
    }

    fn note(&mut self, line: String) {
        self.log.push(line);
    }
}

/// The machine. It holds policy only: one flag that a handler reads.
#[derive(Default)]
pub struct TrafficLight {
    pub pedestrian_waiting: bool,
}

#[state_machine(
    initial = "State::red()",
    before_dispatch = "Self::before_dispatch",
    after_dispatch = "Self::after_dispatch",
    before_transition = "Self::before_transition",
    after_transition = "Self::after_transition",
    state(derive(Debug)),
    superstate(derive(Debug))
)]
impl TrafficLight {
    #[state(entry_action = "on_enter_red", exit_action = "on_exit_red")]
    fn red(&mut self, event: &Event, context: &mut Bench) -> Outcome<State> {
        let _ = context;
        match event {
            Event::Tick => Transition(State::green()),
            _ => Super,
        }
    }

    #[state(entry_action = "on_enter_green", exit_action = "on_exit_green")]
    fn green(&mut self, event: &Event) -> Outcome<State> {
        match event {
            Event::PedestrianRequested if !self.pedestrian_waiting => {
                self.pedestrian_waiting = true;
                Transition(State::amber())
            }
            Event::Tick => {
                self.pedestrian_waiting = false;
                Transition(State::amber())
            }
            _ => Super,
        }
    }

    #[state(entry_action = "on_enter_amber", exit_action = "on_exit_amber")]
    fn amber(&mut self, event: &Event) -> Outcome<State> {
        match event {
            Event::Tick => {
                self.pedestrian_waiting = false;
                Transition(State::red())
            }
            _ => Super,
        }
    }

    #[action]
    fn on_enter_red(context: &mut Bench) {
        context.set("red", true);
        context.set("amber", false);
        context.set("green", false);
    }

    #[action]
    fn on_exit_red(context: &mut Bench) {
        context.set("red", false);
    }

    #[action]
    fn on_enter_green(context: &mut Bench) {
        context.set("green", true);
        context.set("red", false);
        context.set("amber", false);
    }

    #[action]
    fn on_exit_green(context: &mut Bench) {
        context.set("green", false);
    }

    #[action]
    fn on_enter_amber(context: &mut Bench) {
        context.set("amber", true);
        context.set("red", false);
        context.set("green", false);
    }

    #[action]
    fn on_exit_amber(context: &mut Bench) {
        context.set("amber", false);
    }
}

impl TrafficLight {
    fn before_dispatch(
        &mut self,
        state: StateOrSuperstate<State, Superstate>,
        event: &Event,
        context: &mut Bench,
    ) {
        context.note(format!("dispatch {event:?} in {state:?}"));
    }

    /// Runs before the exit action, so `state` is still the state that
    /// handled the event.
    fn after_dispatch(
        &mut self,
        state: StateOrSuperstate<State, Superstate>,
        event: &Event,
        context: &mut Bench,
    ) {
        context.note(format!("dispatched {event:?} in {state:?}"));
    }

    /// `statig` 0.4 calls this before the state changes and passes the
    /// state being entered first, the reverse of `after_transition`.
    fn before_transition(&mut self, new_state: &State, state: &State, context: &mut Bench) {
        context.note(format!("transition {state:?} -> {new_state:?}"));
    }

    fn after_transition(&mut self, state: &State, new_state: &State, context: &mut Bench) {
        context.note(format!("settled {state:?} -> {new_state:?}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine on its context, past the initial entry actions.
    fn started() -> (StateMachine<TrafficLight>, Bench) {
        let mut bench = Bench::default();
        let sm = TrafficLight::default()
            .uninitialized_state_machine()
            .init_with_context(&mut bench)
            .into();
        (sm, bench)
    }

    #[test]
    fn starts_in_red_with_only_the_red_lamp_on() {
        let (_sm, bench) = started();
        assert_eq!(
            bench.lamps,
            Lamps {
                red: true,
                amber: false,
                green: false
            }
        );
    }

    #[test]
    fn a_transition_runs_the_exit_action_before_the_entry_action() {
        let (mut sm, mut bench) = started();
        sm.handle_with_context(&Event::Tick, &mut bench);
        assert_eq!(bench.lamps.red, false);
        assert_eq!(bench.lamps.green, true);
        assert_eq!(bench.lamps.amber, false);
        sm.handle_with_context(&Event::Tick, &mut bench);
        assert_eq!(bench.lamps.green, false);
        assert_eq!(bench.lamps.amber, true);
    }

    #[test]
    fn the_callbacks_log_every_dispatch_and_transition() {
        let (mut sm, mut bench) = started();
        sm.handle_with_context(&Event::Tick, &mut bench);
        assert!(bench.log.iter().any(|l| l == "dispatch Tick in State(Red)"));
        assert!(bench.log.iter().any(|l| l == "transition Red -> Green"));
        assert!(bench.log.iter().any(|l| l == "settled Red -> Green"));
        // `after_dispatch` runs before the exit action, so it names the old state.
        assert!(bench
            .log
            .iter()
            .any(|l| l == "dispatched Tick in State(Red)"));
    }

    #[test]
    fn a_pedestrian_is_honored_only_in_green() {
        let (mut sm, mut bench) = started();
        sm.handle_with_context(&Event::PedestrianRequested, &mut bench);
        assert!(matches!(sm.state(), State::Red { .. }));
        sm.handle_with_context(&Event::Tick, &mut bench);
        sm.handle_with_context(&Event::PedestrianRequested, &mut bench);
        assert!(matches!(sm.state(), State::Amber { .. }));
        assert_eq!(sm.pedestrian_waiting, true);
        sm.handle_with_context(&Event::Tick, &mut bench);
        assert_eq!(sm.pedestrian_waiting, false);
    }
}
