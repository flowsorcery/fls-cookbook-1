//! Chapter 4's hand-written blink machine, kept for Appendix E of Book 1
//! ("Under the hood") and as the comparison for the compiled chart in
//! `../actors/`. The board crates no longer use this code: each runs
//! `smc/ch04-blinky.smc` through `ch04_first_machine-actors`.
//!
//! This crate runs on the PC (`cargo test`) and needs no hardware.

#![cfg_attr(not(test), no_std)]

use statig::prelude::*;

/// What the producers report: a timer tick or a button press.
#[derive(Clone, Copy, Debug)]
pub enum Event {
    TimerElapsed,
    ButtonPressed,
}

/// The blink machine. It holds no hardware and no clock: it is pure policy.
#[derive(Default)]
pub struct Blinky;

#[state_machine(initial = "State::led_on()", state(derive(Debug)))]
impl Blinky {
    #[state]
    fn idle(event: &Event) -> Outcome<State> {
        match event {
            Event::ButtonPressed => Transition(State::led_on()),
            _ => Super,
        }
    }

    #[state]
    fn led_on(event: &Event) -> Outcome<State> {
        match event {
            Event::TimerElapsed => Transition(State::led_off()),
            Event::ButtonPressed => Transition(State::idle()),
        }
    }

    #[state]
    fn led_off(event: &Event) -> Outcome<State> {
        match event {
            Event::TimerElapsed => Transition(State::led_on()),
            Event::ButtonPressed => Transition(State::idle()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_in_led_on() {
        let sm = Blinky::default().state_machine();
        assert!(matches!(sm.state(), State::LedOn { .. }));
    }

    #[test]
    fn timer_toggles_the_led() {
        let mut sm = Blinky::default().state_machine();
        sm.handle(&Event::TimerElapsed);
        assert!(matches!(sm.state(), State::LedOff { .. }));
        sm.handle(&Event::TimerElapsed);
        assert!(matches!(sm.state(), State::LedOn { .. }));
    }

    #[test]
    fn button_pauses_in_idle_and_timer_cannot_wake_it() {
        let mut sm = Blinky::default().state_machine();
        sm.handle(&Event::ButtonPressed);
        assert!(matches!(sm.state(), State::Idle { .. }));
        sm.handle(&Event::TimerElapsed);
        assert!(matches!(sm.state(), State::Idle { .. }));
        sm.handle(&Event::ButtonPressed);
        assert!(matches!(sm.state(), State::LedOn { .. }));
    }
}
