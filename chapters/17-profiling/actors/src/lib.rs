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
    use super::machine::{HsmEvent, HsmRuntime, HsmSnapshot, ACTIONS, EVENTS, GUARDS, STATES};

    fn new_runtime() -> HsmRuntime {
        let mut rt = HsmRuntime::new(0);
        let snap = rt.snapshot();
        assert_eq!(snap.state_path, "trial_boot.bring_up");
        assert_eq!(snap.leaf_state, "bring_up");
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[Some("run_self_test")]);
        // The bench default: a charger is attached, as the console's switch
        // says until someone types `charger off`.
        rt.set_guard("charger_attached", true)
            .expect("charger_attached guard");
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

    /// A passed trial: the image is committed and the device runs.
    fn to_running(rt: &mut HsmRuntime) {
        let running = step_actions(rt, HsmEvent::TrialOk, &[Some("mark_booted")]);
        assert_eq!(running.state_path, "running");
    }

    /// From `running` into `updating`, with the image staged.
    fn to_updating(rt: &mut HsmRuntime) {
        let updating = step_actions(rt, HsmEvent::OtaBegin, &[Some("begin_staging")]);
        assert_eq!(updating.state_path, "updating");
    }

    #[test]
    fn actions_events_and_guards_name_the_seam() {
        assert_eq!(super::machine::HSM_NAME, "ch16_ota_trialboot");
        assert_eq!(
            STATES,
            &[
                "trial_boot",
                "failed",
                "running",
                "updating",
                "trial_boot.bring_up"
            ]
        );
        assert_eq!(
            EVENTS,
            &[
                "button_short",
                "trial_ok",
                "ota_begin",
                "ota_abort",
                "ota_done",
                "boot_fail",
            ]
        );
        assert_eq!(GUARDS, &["charger_attached"]);
        // The declaration trap: a state declared a second time loses the
        // first declaration's activities. The five actions are the seam's.
        assert_eq!(
            ACTIONS,
            &[
                "begin_staging",
                "mark_booted",
                "refuse_wdt",
                "run_self_test",
                "verify_and_swap",
            ]
        );
    }

    #[test]
    fn a_passed_trial_commits_the_image() {
        let mut rt = new_runtime();

        // The commit is the transition's action, earned by `trial_ok` alone.
        to_running(&mut rt);

        // Nothing in `running` commits again.
        let still = step_actions(&mut rt, HsmEvent::TrialOk, &[]);
        assert_eq!(still.state_path, "running");
    }

    #[test]
    fn a_failed_trial_refuses_the_watchdog_and_no_event_leaves_it() {
        let mut rt = new_runtime();
        let failed = step_actions(&mut rt, HsmEvent::BootFail, &[Some("refuse_wdt")]);
        assert_eq!(failed.state_path, "failed");

        // Neither the success report, the button nor an update can leave
        // `failed`. The watchdog resets the board, and embassy-boot rolls
        // back to the image that was running before.
        step_actions(&mut rt, HsmEvent::TrialOk, &[]);
        step_actions(&mut rt, HsmEvent::ButtonShort, &[]);
        step_actions(&mut rt, HsmEvent::OtaBegin, &[]);
        assert_eq!(rt.snapshot().state_path, "failed");
    }

    #[test]
    fn a_press_aborts_a_trial_in_progress() {
        let mut rt = new_runtime();
        let failed = step_actions(&mut rt, HsmEvent::ButtonShort, &[Some("refuse_wdt")]);
        assert_eq!(failed.state_path, "failed");
    }

    #[test]
    fn an_image_is_staged_only_on_a_charger() {
        let mut rt = new_runtime();
        to_running(&mut rt);

        // Without a charger the chart ignores the request, and nothing is
        // staged.
        rt.set_guard("charger_attached", false)
            .expect("charger_attached guard");
        let still = step_actions(&mut rt, HsmEvent::OtaBegin, &[]);
        assert_eq!(still.state_path, "running");

        // With one, the chart enters `updating` and orders the staging.
        rt.set_guard("charger_attached", true)
            .expect("charger_attached guard");
        to_updating(&mut rt);
    }

    #[test]
    fn an_update_is_abandoned_or_swapped_on_proof() {
        let mut rt = new_runtime();
        to_running(&mut rt);
        to_updating(&mut rt);

        // Abandoned: back to running, and nothing staged is swapped.
        let running = step_actions(&mut rt, HsmEvent::OtaAbort, &[]);
        assert_eq!(running.state_path, "running");

        // Swapped: the proof is verified, and an update ends where the device
        // began, on trial.
        to_updating(&mut rt);
        let trial = step_actions(
            &mut rt,
            HsmEvent::OtaDone,
            &[Some("verify_and_swap"), Some("run_self_test")],
        );
        assert_eq!(trial.state_path, "trial_boot.bring_up");
    }
}
