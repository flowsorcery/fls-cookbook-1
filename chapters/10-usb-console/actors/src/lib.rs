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
    use super::machine::{HsmEvent, HsmRuntime, HsmSnapshot};

    fn new_runtime() -> HsmRuntime {
        let mut rt = HsmRuntime::new(0);
        let snap = rt.snapshot();
        assert_eq!(snap.state_path, "Idle");
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[]);
        rt
    }

    fn step_actions(
        rt: &mut HsmRuntime,
        ev: HsmEvent,
        expected_actions: &[Option<&'static str>],
    ) -> HsmSnapshot {
        let (snap, acts, n, _, _) = rt.step_and_collect(ev);
        assert_eq!(&acts[..n], expected_actions);
        snap
    }

    /// The start of a session from `Idle`: the budget is reset and the
    /// first command goes out.
    const SESSION_START: &[Option<&'static str>] = &[Some("reset_attempts"), Some("send_at")];

    #[test]
    fn happy_handshake_reaches_ready_with_ordered_actions() {
        let mut rt = new_runtime();

        let sync = step_actions(&mut rt, HsmEvent::Start, SESSION_START);
        assert_eq!(sync.state_path, "initializing.SyncAt");
        assert_eq!(sync.leaf_state, "SyncAt");

        let echo = step_actions(&mut rt, HsmEvent::StepOk, &[Some("send_ate0")]);
        assert_eq!(echo.state_path, "initializing.DisableEcho");
        assert_eq!(echo.leaf_state, "DisableEcho");

        let cpin = step_actions(&mut rt, HsmEvent::StepOk, &[Some("send_cpin")]);
        assert_eq!(cpin.state_path, "initializing.CheckSim");
        assert_eq!(cpin.leaf_state, "CheckSim");

        let ready = step_actions(&mut rt, HsmEvent::StepOk, &[Some("led_on")]);
        assert_eq!(ready.state_path, "Ready");
        assert_eq!(ready.leaf_state, "Ready");
    }

    #[test]
    fn retry_budget_backoff_while_attempts_stay_below_three() {
        let mut rt = new_runtime();
        step_actions(&mut rt, HsmEvent::Start, SESSION_START);

        for attempts in 0..=2 {
            rt.set_slot("attempts", attempts).expect("attempts slot");
            let backoff = step_actions(&mut rt, HsmEvent::Timeout, &[]);
            assert_eq!(backoff.state_path, "initializing.Backoff");
            assert_eq!(backoff.active_delay_us, Some(1_000_000));

            // The wait belongs to the chart; coming back is not a new session.
            let retry = step_actions(&mut rt, HsmEvent::__After, &[Some("send_at")]);
            assert_eq!(retry.state_path, "initializing.SyncAt");
        }
    }

    #[test]
    fn retry_exhaustion_at_attempts_3_enters_failed_from_any_child() {
        // SyncAt + Timeout with attempts == 3 -> Failed
        let mut rt_sync = new_runtime();
        step_actions(&mut rt_sync, HsmEvent::Start, SESSION_START);
        rt_sync.set_slot("attempts", 3).expect("attempts slot");
        let failed_sync = step_actions(&mut rt_sync, HsmEvent::Timeout, &[]);
        assert_eq!(failed_sync.state_path, "Failed");

        // DisableEcho + Timeout with attempts == 3 -> Failed
        let mut rt_echo = new_runtime();
        step_actions(&mut rt_echo, HsmEvent::Start, SESSION_START);
        step_actions(&mut rt_echo, HsmEvent::StepOk, &[Some("send_ate0")]);
        rt_echo.set_slot("attempts", 3).expect("attempts slot");
        let failed_echo = step_actions(&mut rt_echo, HsmEvent::Timeout, &[]);
        assert_eq!(failed_echo.state_path, "Failed");

        // CheckSim + Timeout with attempts == 3 -> Failed
        let mut rt_sim = new_runtime();
        step_actions(&mut rt_sim, HsmEvent::Start, SESSION_START);
        step_actions(&mut rt_sim, HsmEvent::StepOk, &[Some("send_ate0")]);
        step_actions(&mut rt_sim, HsmEvent::StepOk, &[Some("send_cpin")]);
        rt_sim.set_slot("attempts", 3).expect("attempts slot");
        let failed_sim = step_actions(&mut rt_sim, HsmEvent::Timeout, &[]);
        assert_eq!(failed_sim.state_path, "Failed");
    }

    #[test]
    fn abort_preempts_all_initializing_children_and_ready() {
        // From SyncAt
        let mut rt = new_runtime();
        step_actions(&mut rt, HsmEvent::Start, SESSION_START);
        assert_eq!(
            step_actions(&mut rt, HsmEvent::Abort, &[]).state_path,
            "Idle"
        );

        // From DisableEcho
        step_actions(&mut rt, HsmEvent::Start, SESSION_START);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("send_ate0")]);
        assert_eq!(
            step_actions(&mut rt, HsmEvent::Abort, &[]).state_path,
            "Idle"
        );

        // From CheckSim
        step_actions(&mut rt, HsmEvent::Start, SESSION_START);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("send_ate0")]);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("send_cpin")]);
        assert_eq!(
            step_actions(&mut rt, HsmEvent::Abort, &[]).state_path,
            "Idle"
        );

        // From Backoff
        step_actions(&mut rt, HsmEvent::Start, SESSION_START);
        rt.set_slot("attempts", 0).expect("attempts slot");
        step_actions(&mut rt, HsmEvent::Timeout, &[]);
        assert_eq!(
            step_actions(&mut rt, HsmEvent::Abort, &[]).state_path,
            "Idle"
        );

        // From Ready
        step_actions(&mut rt, HsmEvent::Start, SESSION_START);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("send_ate0")]);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("send_cpin")]);
        assert_eq!(
            step_actions(&mut rt, HsmEvent::StepOk, &[Some("led_on")]).state_path,
            "Ready"
        );
        let idle = step_actions(&mut rt, HsmEvent::Abort, &[Some("led_off")]);
        assert_eq!(idle.state_path, "Idle");
    }

    #[test]
    fn the_button_needs_no_one_to_read_the_state() {
        // The chart gives the press its meaning in every state, so the
        // consumer forwards it as it is.
        let mut rt = new_runtime();
        step_actions(&mut rt, HsmEvent::ButtonPressed, SESSION_START);
        step_actions(&mut rt, HsmEvent::ButtonPressed, &[]);

        rt.set_slot("attempts", 3).expect("attempts slot");
        step_actions(&mut rt, HsmEvent::ButtonPressed, SESSION_START);
        step_actions(&mut rt, HsmEvent::Timeout, &[]);
        step_actions(&mut rt, HsmEvent::ButtonPressed, SESSION_START);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("send_ate0")]);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("send_cpin")]);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("led_on")]);
        step_actions(&mut rt, HsmEvent::ButtonPressed, &[Some("led_off")]);
    }

    #[test]
    fn unhandled_events_are_noops_with_zero_actions() {
        let mut rt = new_runtime();
        let still_idle = step_actions(&mut rt, HsmEvent::StepOk, &[]);
        assert_eq!(still_idle.state_path, "Idle");
        assert_eq!(still_idle.leaf_state, "Idle");

        step_actions(&mut rt, HsmEvent::Start, SESSION_START);
        let still_sync = step_actions(&mut rt, HsmEvent::__After, &[]);
        assert_eq!(still_sync.state_path, "initializing.SyncAt");
        assert_eq!(still_sync.leaf_state, "SyncAt");
    }
}
