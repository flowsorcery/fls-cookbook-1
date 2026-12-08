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
pub mod modes {
    include!(concat!(env!("OUT_DIR"), "/modes.rs"));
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
pub mod countdown {
    include!(concat!(env!("OUT_DIR"), "/countdown.rs"));
}

#[cfg(test)]
mod tests {
    use super::countdown::{self, HsmEvent as CountdownEvent, HsmRuntime as Countdown};
    use super::modes::{self, HsmEvent, HsmRuntime};

    /// Step the modes chart and assert the leaf it lands in and the actions
    /// it emits, in order.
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

    /// A runtime in `Choosing`, the first state of the menu.
    fn choosing() -> HsmRuntime {
        let mut rt = HsmRuntime::new(0);
        assert_eq!(rt.snapshot().leaf_state, "Standby");
        step(&mut rt, HsmEvent::Start, "Running", &[Some("led_on")]);
        step(&mut rt, HsmEvent::OpenMenu, "Choosing", &[]);
        rt
    }

    #[test]
    fn the_active_family_owns_the_lamp() {
        let mut rt = HsmRuntime::new(0);
        let (acts, n) = rt.drain_actions();
        assert_eq!(&acts[..n], &[]);
        step(&mut rt, HsmEvent::Start, "Running", &[Some("led_on")]);
        step(&mut rt, HsmEvent::Pause, "Paused", &[]);
        step(&mut rt, HsmEvent::Resume, "Running", &[]);
        step(&mut rt, HsmEvent::Cancel, "Standby", &[Some("led_off")]);
        step(&mut rt, HsmEvent::Wake, "Running", &[Some("led_on")]);
    }

    #[test]
    fn cancel_from_the_deepest_state_runs_one_family_exit() {
        let mut rt = choosing();
        step(
            &mut rt,
            HsmEvent::Select,
            "Editing",
            &[Some("load_setting")],
        );
        step(&mut rt, HsmEvent::Cancel, "Standby", &[Some("led_off")]);
    }

    #[test]
    fn an_edit_stays_inside_the_state_and_does_not_load_again() {
        let mut rt = choosing();
        step(&mut rt, HsmEvent::Up, "Choosing", &[Some("cursor_up")]);
        step(&mut rt, HsmEvent::Down, "Choosing", &[Some("cursor_down")]);
        step(
            &mut rt,
            HsmEvent::Select,
            "Editing",
            &[Some("load_setting")],
        );
        step(&mut rt, HsmEvent::Up, "Editing", &[Some("draft_up")]);
        step(&mut rt, HsmEvent::Down, "Editing", &[Some("draft_down")]);
    }

    #[test]
    fn confirm_writes_the_draft_and_back_drops_it() {
        let mut rt = choosing();
        step(
            &mut rt,
            HsmEvent::Select,
            "Editing",
            &[Some("load_setting")],
        );
        step(&mut rt, HsmEvent::Back, "Choosing", &[]);
        step(
            &mut rt,
            HsmEvent::Select,
            "Editing",
            &[Some("load_setting")],
        );
        step(
            &mut rt,
            HsmEvent::Confirm,
            "Choosing",
            &[Some("write_setting")],
        );
        step(&mut rt, HsmEvent::Close, "Running", &[]);
    }

    #[test]
    fn actions_and_events_name_the_seam() {
        assert_eq!(
            modes::ACTIONS,
            &[
                "cursor_down",
                "cursor_up",
                "draft_down",
                "draft_up",
                "led_off",
                "led_on",
                "load_setting",
                "write_setting",
            ]
        );
        assert_eq!(
            modes::EVENTS,
            &[
                "start",
                "cancel",
                "wake",
                "pause",
                "resume",
                "open_menu",
                "close",
                "up",
                "down",
                "select",
                "back",
                "confirm",
            ]
        );
        assert!(modes::GUARDS.is_empty());
    }

    /// Step the countdown chart and also assert the wait it arms, in
    /// microseconds; `None` when the leaf has no `after` transition.
    fn step_cd(
        rt: &mut Countdown,
        ev: CountdownEvent,
        expected_leaf: &str,
        expected_delay_us: Option<u64>,
        expected_actions: &[Option<&'static str>],
    ) {
        let (snap, acts, n, _raised, raised_n) = rt.step_and_collect(ev);
        assert_eq!(snap.leaf_state, expected_leaf);
        assert_eq!(snap.active_delay_us, expected_delay_us);
        assert_eq!(&acts[..n], expected_actions);
        assert_eq!(raised_n, 0);
    }

    /// Advance the chart's own clock by `dt_us` and assert that the wait
    /// ends in `expected_leaf`.
    fn tick(rt: &mut Countdown, dt_us: u64, expected_leaf: &str) {
        let (snap, acts, n, _raised, raised_n) = rt.tick_and_collect(dt_us).expect("the wait ends");
        assert_eq!(snap.leaf_state, expected_leaf);
        assert_eq!(&acts[..n], &[Some("led_off")]);
        assert_eq!(raised_n, 0);
    }

    /// A runtime with its lamp on and ten seconds to wait.
    fn lit() -> Countdown {
        let mut rt = Countdown::new(0);
        step_cd(
            &mut rt,
            CountdownEvent::ButtonPressed,
            "Lit",
            Some(10_000_000),
            &[Some("led_on")],
        );
        rt
    }

    #[test]
    fn entering_lit_arms_the_wait_and_lights_the_lamp() {
        let mut rt = Countdown::new(0);
        let (acts, n) = rt.drain_actions();
        assert_eq!(&acts[..n], &[]);
        assert_eq!(rt.snapshot().active_delay_us, None);
        step_cd(
            &mut rt,
            CountdownEvent::ButtonPressed,
            "Lit",
            Some(10_000_000),
            &[Some("led_on")],
        );
    }

    #[test]
    fn the_wait_is_measured_from_entry() {
        let mut rt = lit();
        assert!(rt.tick_and_collect(4_000_000).is_none(), "4 s: still lit");
        tick(&mut rt, 6_000_000, "Off");
    }

    #[test]
    fn a_new_visit_starts_the_wait_again() {
        let mut rt = lit();
        tick(&mut rt, 10_000_000, "Off");
        step_cd(
            &mut rt,
            CountdownEvent::ButtonPressed,
            "Lit",
            Some(10_000_000),
            &[Some("led_on")],
        );
        assert!(rt.tick_and_collect(6_000_000).is_none(), "a new wait");
        tick(&mut rt, 4_000_000, "Off");
    }

    #[test]
    fn an_event_that_leaves_the_state_alone_does_not_restart_the_wait() {
        let mut rt = lit();
        assert!(rt.tick_and_collect(4_000_000).is_none(), "4 s: still lit");
        step_cd(
            &mut rt,
            CountdownEvent::ButtonPressed,
            "Lit",
            Some(10_000_000),
            &[],
        );
        tick(&mut rt, 6_000_000, "Off");
    }

    #[test]
    fn actions_and_events_name_the_countdown_seam() {
        assert_eq!(countdown::ACTIONS, &["led_off", "led_on"]);
        assert_eq!(countdown::EVENTS, &["button_pressed"]);
    }
}
