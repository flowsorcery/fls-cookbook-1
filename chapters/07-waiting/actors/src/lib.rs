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

    /// The seam's share of the retry budget. The chart cannot hold a count
    /// in DSL v3, so it emits `send_at` once per attempt and
    /// `reset_attempts` when the family is entered; the seam keeps the
    /// count in the `attempts` slot that the guards read.
    fn dispatch(rt: &mut HsmRuntime, attempts: &mut i32, acts: &[Option<&'static str>]) {
        for &action in acts.iter().flatten() {
            match action {
                "reset_attempts" => *attempts = 0,
                "send_at" => *attempts += 1,
                _ => {}
            }
        }
        rt.set_slot("attempts", *attempts)
            .expect("the chart declares the attempts slot");
    }

    /// Step the chart, assert the leaf and the actions, then run the seam.
    fn step(
        rt: &mut HsmRuntime,
        attempts: &mut i32,
        ev: HsmEvent,
        expected_leaf: &str,
        expected_actions: &[Option<&'static str>],
    ) {
        let (snap, acts, n, _raised, raised_n) = rt.step_and_collect(ev);
        assert_eq!(snap.leaf_state, expected_leaf);
        assert_eq!(&acts[..n], expected_actions);
        assert_eq!(raised_n, 0);
        dispatch(rt, attempts, &acts[..n]);
    }

    /// A runtime in `SyncAt` with one attempt spent.
    fn syncing() -> (HsmRuntime, i32) {
        let mut rt = HsmRuntime::new(0);
        assert_eq!(rt.snapshot().leaf_state, "Idle");
        let (acts, n) = rt.drain_actions();
        let mut attempts = 0;
        dispatch(&mut rt, &mut attempts, &acts[..n]);
        step(
            &mut rt,
            &mut attempts,
            HsmEvent::Start,
            "SyncAt",
            &[Some("reset_attempts"), Some("send_at")],
        );
        assert_eq!(attempts, 1);
        (rt, attempts)
    }

    /// Drive `SyncAt` to `Ready`.
    fn to_ready(rt: &mut HsmRuntime, attempts: &mut i32) {
        step(
            rt,
            attempts,
            HsmEvent::StepOk,
            "DisableEcho",
            &[Some("send_ate0")],
        );
        step(
            rt,
            attempts,
            HsmEvent::StepOk,
            "CheckSim",
            &[Some("send_cpin")],
        );
        step(rt, attempts, HsmEvent::StepOk, "Ready", &[Some("led_on")]);
    }

    /// One failed attempt: a timeout, then the chart's own one-second wait.
    fn fail_once(rt: &mut HsmRuntime, attempts: &mut i32) {
        step(rt, attempts, HsmEvent::Timeout, "Backoff", &[]);
        assert_eq!(rt.snapshot().active_delay_us, Some(1_000_000));
        assert!(
            rt.tick_and_collect(999_000).is_none(),
            "999 ms: still waiting"
        );
        step(
            rt,
            attempts,
            HsmEvent::__After,
            "SyncAt",
            &[Some("send_at")],
        );
    }

    #[test]
    fn a_happy_handshake_sends_three_commands_and_lights_the_lamp() {
        let (mut rt, mut attempts) = syncing();
        to_ready(&mut rt, &mut attempts);
        assert_eq!(attempts, 1);
        assert_eq!(rt.snapshot().active_delay_us, None);
    }

    #[test]
    fn timeouts_retry_twice_then_fail() {
        let (mut rt, mut attempts) = syncing();
        fail_once(&mut rt, &mut attempts);
        assert_eq!(attempts, 2);
        fail_once(&mut rt, &mut attempts);
        assert_eq!(attempts, 3);
        step(&mut rt, &mut attempts, HsmEvent::Timeout, "Failed", &[]);
    }

    #[test]
    fn the_wait_is_measured_from_entry_not_from_the_last_event() {
        let (mut rt, mut attempts) = syncing();
        step(&mut rt, &mut attempts, HsmEvent::Timeout, "Backoff", &[]);
        assert!(
            rt.tick_and_collect(400_000).is_none(),
            "400 ms: still waiting"
        );
        step(&mut rt, &mut attempts, HsmEvent::StepOk, "Backoff", &[]);
        assert!(
            rt.tick_and_collect(599_000).is_none(),
            "999 ms: still waiting"
        );
        let (snap, acts, n, _, _) = rt
            .tick_and_collect(1_000)
            .expect("the wait ends one second after entry");
        assert_eq!(snap.leaf_state, "SyncAt");
        assert_eq!(&acts[..n], &[Some("send_at")]);
    }

    #[test]
    fn the_button_aborts_from_any_step_and_restarts_from_failed() {
        let (mut rt, mut attempts) = syncing();
        step(&mut rt, &mut attempts, HsmEvent::ButtonPressed, "Idle", &[]);
        step(
            &mut rt,
            &mut attempts,
            HsmEvent::Start,
            "SyncAt",
            &[Some("reset_attempts"), Some("send_at")],
        );
        to_ready(&mut rt, &mut attempts);
        step(
            &mut rt,
            &mut attempts,
            HsmEvent::ButtonPressed,
            "Idle",
            &[Some("led_off")],
        );
        step(
            &mut rt,
            &mut attempts,
            HsmEvent::Start,
            "SyncAt",
            &[Some("reset_attempts"), Some("send_at")],
        );
        fail_once(&mut rt, &mut attempts);
        fail_once(&mut rt, &mut attempts);
        step(&mut rt, &mut attempts, HsmEvent::Timeout, "Failed", &[]);
        step(
            &mut rt,
            &mut attempts,
            HsmEvent::ButtonPressed,
            "SyncAt",
            &[Some("reset_attempts"), Some("send_at")],
        );
        assert_eq!(attempts, 1, "a restart begins a new budget");
        step(&mut rt, &mut attempts, HsmEvent::Timeout, "Backoff", &[]);
        step(&mut rt, &mut attempts, HsmEvent::ButtonPressed, "Idle", &[]);
    }

    #[test]
    fn abort_works_like_the_button() {
        let (mut rt, mut attempts) = syncing();
        step(
            &mut rt,
            &mut attempts,
            HsmEvent::StepOk,
            "DisableEcho",
            &[Some("send_ate0")],
        );
        step(&mut rt, &mut attempts, HsmEvent::Abort, "Idle", &[]);
        step(
            &mut rt,
            &mut attempts,
            HsmEvent::Start,
            "SyncAt",
            &[Some("reset_attempts"), Some("send_at")],
        );
        to_ready(&mut rt, &mut attempts);
        step(
            &mut rt,
            &mut attempts,
            HsmEvent::Abort,
            "Idle",
            &[Some("led_off")],
        );
    }

    #[test]
    fn a_late_after_outside_backoff_changes_nothing() {
        let (mut rt, mut attempts) = syncing();
        step(&mut rt, &mut attempts, HsmEvent::__After, "SyncAt", &[]);
    }

    #[test]
    fn actions_guards_and_slots_name_the_seam() {
        assert_eq!(
            machine::ACTIONS,
            &[
                "led_off",
                "led_on",
                "reset_attempts",
                "send_at",
                "send_ate0",
                "send_cpin",
            ]
        );
        assert_eq!(
            machine::EVENTS,
            &["start", "step_ok", "timeout", "abort", "button_pressed"]
        );
        assert_eq!(machine::GUARDS, &["attempts >= 3", "attempts < 3"]);
        assert_eq!(machine::SLOTS, &["attempts"]);
    }
}
