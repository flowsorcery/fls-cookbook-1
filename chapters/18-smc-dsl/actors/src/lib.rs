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
    include!(concat!(env!("OUT_DIR"), "/calculator.rs"));
}

#[allow(
    dead_code,
    unused_variables,
    unused_mut,
    non_camel_case_types,
    non_snake_case,
    clippy::too_many_arguments,
    clippy::type_complexity
)]
pub mod parallel {
    include!(concat!(env!("OUT_DIR"), "/parallel.rs"));
}

#[cfg(test)]
mod tests {
    use super::machine::{HsmEvent, HsmRuntime, STATES};

    #[test]
    fn smct_machine_initializes_and_steps() {
        let mut rt = HsmRuntime::new(0);
        let snap = rt.snapshot();
        assert!(!snap.leaf_state.is_empty());
        assert!(STATES.contains(&snap.state_path) || STATES.contains(&snap.leaf_state));
        let (init_acts, init_n) = rt.drain_actions();
        assert_eq!(&init_acts[..init_n], &[]);
        if let Some(first_ev) = super::machine::EVENTS
            .first()
            .and_then(|name| HsmEvent::from_name(name))
        {
            let (after, acts, n, _, _) = rt.step_and_collect(first_ev);
            assert_eq!(after.step_count, 1);
            assert_eq!(&acts[..n], &[]);
        }
    }

    fn press(rt: &mut HsmRuntime, name: &str) -> &'static str {
        let ev = HsmEvent::from_name(name).expect("valid calculator event name");
        let (snap, acts, n, _, _) = rt.step_and_collect(ev);
        assert_eq!(&acts[..n], &[]);
        snap.state_path
    }

    #[test]
    fn one_plus_one_then_a_failed_eval() {
        let mut rt = HsmRuntime::new(0);
        let (init_acts, init_n) = rt.drain_actions();
        assert_eq!(&init_acts[..init_n], &[]);
        assert_eq!(press(&mut rt, "DIGIT_1_9"), "on.operand1.int1");
        assert_eq!(press(&mut rt, "OPER"), "on.opEntered");
        assert_eq!(press(&mut rt, "DIGIT_1_9"), "on.operand2.int2");
        rt.set_guard("eval_ok", false).expect("known eval_ok guard");
        rt.set_guard("eval_fail", true)
            .expect("known eval_fail guard");
        assert_eq!(press(&mut rt, "EQUALS"), "on.error");
    }
}

#[cfg(test)]
mod parallel_tests {
    use super::parallel::{HsmEvent, HsmRuntime, ACTIONS, EVENTS, STATES};

    /// Step the two-region chart once: the path it rests in, then the actions.
    fn step(rt: &mut HsmRuntime, name: &str) -> (&'static str, Vec<&'static str>) {
        let ev = HsmEvent::from_name(name).expect("a name in EVENTS");
        let (snap, acts, n, _, _) = rt.step_and_collect(ev);
        let names = acts[..n].iter().flatten().copied().collect();
        (snap.state_path, names)
    }

    #[test]
    fn the_regions_start_in_their_default_states() {
        let mut rt = HsmRuntime::new(0);
        assert_eq!(
            rt.snapshot().state_path,
            "logger.link.offline.sampling.idle"
        );
        let (acts, n) = rt.drain_actions();
        assert_eq!(&acts[..n], &[Some("boot")]);
    }

    #[test]
    fn one_region_moves_and_leaves_the_other_alone() {
        let mut rt = HsmRuntime::new(0);
        let _ = rt.drain_actions();
        assert_eq!(
            step(&mut rt, "link_up"),
            ("logger.link.online.sampling.idle", vec!["note_link"])
        );
        assert_eq!(
            step(&mut rt, "start"),
            (
                "logger.link.online.sampling.streaming",
                vec!["note_sampling"]
            )
        );
        assert_eq!(
            step(&mut rt, "link_down"),
            ("logger.link.offline.sampling.streaming", vec!["note_link"])
        );
        assert_eq!(
            step(&mut rt, "stop"),
            ("logger.link.offline.sampling.idle", vec!["note_sampling"])
        );
    }

    #[test]
    fn the_product_is_four_leaves_under_one_state() {
        assert_eq!(STATES.len(), 5, "one superstate and four leaves");
        // A leaf is four names deep: `logger`, `link`, a link state, a
        // sampling state.
        let leaves = STATES.iter().filter(|s| s.split('.').count() == 5);
        assert_eq!(leaves.count(), 4);
        assert_eq!(EVENTS, ["link_up", "link_down", "start", "stop"]);
        assert_eq!(ACTIONS, ["boot", "note_link", "note_sampling"]);
    }
}
