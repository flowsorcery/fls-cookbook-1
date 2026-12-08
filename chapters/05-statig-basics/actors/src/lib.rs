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
        assert_eq!(rt.snapshot().leaf_state, "Red");
        let (acts, n) = rt.drain_actions();
        assert_eq!(&acts[..n], &[Some("red_on")]);
        rt
    }

    #[test]
    fn the_cycle_turns_each_lamp_off_before_the_next_one_on() {
        let mut rt = started();
        step(
            &mut rt,
            HsmEvent::Tick,
            "Green",
            &[Some("red_off"), Some("green_on")],
        );
        step(
            &mut rt,
            HsmEvent::Tick,
            "Amber",
            &[Some("green_off"), Some("amber_on")],
        );
        step(
            &mut rt,
            HsmEvent::Tick,
            "Red",
            &[Some("amber_off"), Some("red_on")],
        );
    }

    #[test]
    fn a_pedestrian_is_honored_only_in_green() {
        let mut rt = started();
        step(&mut rt, HsmEvent::Pedestrian, "Red", &[]);
        step(
            &mut rt,
            HsmEvent::Tick,
            "Green",
            &[Some("red_off"), Some("green_on")],
        );
        step(
            &mut rt,
            HsmEvent::Pedestrian,
            "Amber",
            &[Some("green_off"), Some("amber_on")],
        );
    }

    #[test]
    fn actions_name_the_lamps_the_seam_writes() {
        assert_eq!(
            machine::ACTIONS,
            &[
                "amber_off",
                "amber_on",
                "green_off",
                "green_on",
                "red_off",
                "red_on",
            ]
        );
        assert_eq!(machine::EVENTS, &["tick", "pedestrian"]);
    }
}
