//! Chapter 19's hand-written network machine, kept for Appendix E of Book 1
//! ("Under the hood") and as the comparison for the compiled `ch12-network`
//! chart, which the board crates run (in `../actors/`, module `network`).
//! It shows what a chart cannot hold in DSL v3: the retry budget lives on the
//! machine, and a state's entry action changes it itself.
//!
//! On the board the compiled chart runs, and the consumer keeps the budget.
//! Here the machine runs on the PC (`cargo test`) and needs no hardware.

use statig::prelude::*;

/// What the producers report.
#[derive(Clone, Copy, Debug)]
pub enum NetEvent {
    WifiUp,
    WifiDown,
    MqttUp,
    MqttDown,
    PublishTimeout,
    BackoffElapsed,
}

/// The machine and its one value: the retry budget.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct NetworkHsm {
    pub attempts: u8,
}

#[state_machine(
    initial = "State::disconnected()",
    state(derive(Clone, Copy, Debug, PartialEq, Eq))
)]
impl NetworkHsm {
    #[state]
    fn disconnected(&mut self, event: &NetEvent) -> Outcome<State> {
        match event {
            NetEvent::WifiUp => {
                self.attempts = 0;
                Transition(State::mqtt_connecting())
            }
            _ => Handled,
        }
    }

    #[superstate]
    fn wifi_connected(&mut self, event: &NetEvent) -> Outcome<State> {
        match event {
            NetEvent::WifiDown => Transition(State::disconnected()),
            _ => Super,
        }
    }

    #[state(superstate = "wifi_connected")]
    fn mqtt_connecting(&mut self, event: &NetEvent) -> Outcome<State> {
        match event {
            NetEvent::MqttUp => {
                self.attempts = 0;
                Transition(State::mqtt_connected())
            }
            NetEvent::MqttDown | NetEvent::PublishTimeout => Transition(State::backoff()),
            _ => Super,
        }
    }

    #[state(superstate = "wifi_connected")]
    fn mqtt_connected(&mut self, event: &NetEvent) -> Outcome<State> {
        match event {
            NetEvent::MqttDown => Transition(State::mqtt_connecting()),
            NetEvent::PublishTimeout if self.attempts < 3 => Transition(State::backoff()),
            NetEvent::PublishTimeout => {
                self.attempts = 0;
                Transition(State::mqtt_connecting())
            }
            _ => Super,
        }
    }

    #[state(superstate = "wifi_connected", entry_action = "on_enter_backoff")]
    fn backoff(event: &NetEvent) -> Outcome<State> {
        match event {
            NetEvent::BackoffElapsed => Transition(State::mqtt_connecting()),
            _ => Super,
        }
    }

    #[action]
    fn on_enter_backoff(&mut self) {
        self.attempts = self.attempts.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_up_opens_a_session_and_mqtt_up_completes_it() {
        let hsm = NetworkHsm::default();
        let mut sm = hsm.state_machine();
        assert_eq!(*sm.state(), State::disconnected());

        sm.handle(&NetEvent::WifiUp);
        assert_eq!(*sm.state(), State::mqtt_connecting());
        sm.handle(&NetEvent::MqttUp);
        assert_eq!(*sm.state(), State::mqtt_connected());
        assert_eq!(sm.attempts, 0);
    }

    #[test]
    fn wifi_down_is_caught_from_every_connected_state() {
        // From the connecting state and from the backoff state, the family's
        // handler sends the machine back to `disconnected`.
        for through_backoff in [false, true] {
            let hsm = NetworkHsm::default();
            let mut sm = hsm.state_machine();
            sm.handle(&NetEvent::WifiUp);
            if through_backoff {
                sm.handle(&NetEvent::MqttDown);
                assert_eq!(*sm.state(), State::backoff());
            }
            sm.handle(&NetEvent::WifiDown);
            assert_eq!(*sm.state(), State::disconnected());
        }
    }

    #[test]
    fn each_backoff_counts_an_attempt_and_the_elapsed_timer_retries() {
        let hsm = NetworkHsm::default();
        let mut sm = hsm.state_machine();
        sm.handle(&NetEvent::WifiUp);

        // The entry action of `backoff` keeps the budget on the machine.
        sm.handle(&NetEvent::MqttDown);
        assert_eq!(*sm.state(), State::backoff());
        assert_eq!(sm.attempts, 1);

        sm.handle(&NetEvent::BackoffElapsed);
        assert_eq!(*sm.state(), State::mqtt_connecting());
        sm.handle(&NetEvent::MqttDown);
        assert_eq!(sm.attempts, 2);
    }
}
