#![cfg_attr(not(test), no_std)]

#[allow(
    dead_code,
    unused_variables,
    unused_mut,
    non_camel_case_types,
    non_snake_case,
    clippy::too_many_arguments,
    clippy::type_complexity
)]
pub mod machine {
    include!(concat!(env!("OUT_DIR"), "/machine.rs"));
}

#[cfg(test)]
mod tests {
    use super::machine::{self, HsmEvent, HsmRuntime};

    /// Step the chart and assert the state it lands in and the actions it
    /// emits, in order.
    fn step(
        rt: &mut HsmRuntime,
        ev: HsmEvent,
        expected_leaf: &str,
        expected_actions: &[Option<&'static str>],
    ) {
        let (snap, acts, n, _raised, raised_n) = rt.step_and_collect(ev);
        assert_eq!(snap.leaf_state, expected_leaf);
        assert_eq!(&acts[..n], expected_actions);
        assert_eq!(raised_n, 0);
    }

    /// A runtime past its initial transition, with the first action drained.
    fn started() -> HsmRuntime {
        let mut rt = HsmRuntime::new(0);
        assert_eq!(rt.snapshot().leaf_state, "LedOn");
        let (acts, n) = rt.drain_actions();
        assert_eq!(&acts[..n], &[Some("set_led_high")]);
        rt
    }

    #[test]
    fn timer_toggles_the_led() {
        let mut rt = started();
        step(
            &mut rt,
            HsmEvent::TimerElapsed,
            "LedOff",
            &[Some("set_led_low")],
        );
        step(
            &mut rt,
            HsmEvent::TimerElapsed,
            "LedOn",
            &[Some("set_led_high")],
        );
    }

    #[test]
    fn button_pauses_in_idle_and_timer_cannot_wake_it() {
        let mut rt = started();
        step(
            &mut rt,
            HsmEvent::ButtonPressed,
            "Idle",
            &[Some("set_led_low")],
        );
        step(&mut rt, HsmEvent::TimerElapsed, "Idle", &[]);
        step(
            &mut rt,
            HsmEvent::ButtonPressed,
            "LedOn",
            &[Some("set_led_high")],
        );
    }

    #[test]
    fn actions_name_the_led_writes_the_seam_dispatches() {
        assert_eq!(machine::ACTIONS, &["set_led_high", "set_led_low"]);
        assert_eq!(machine::EVENTS, &["timer_elapsed", "button_pressed"]);
    }
}
