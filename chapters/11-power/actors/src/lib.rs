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
    use super::machine::{HsmEvent, HsmRuntime, HsmSnapshot, ACTIONS, EVENTS, STATES};

    fn new_runtime() -> HsmRuntime {
        let mut rt = HsmRuntime::new(0);
        let snap = rt.snapshot();
        assert_eq!(snap.state_path, "operational_mode.Sensing");
        assert_eq!(snap.leaf_state, "Sensing");
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[Some("start_sampler")]);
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

    #[test]
    fn boot_enters_sensing_and_cycles_publishing_roundtrip() {
        let mut rt = new_runtime();

        let pub_snap = step_actions(&mut rt, HsmEvent::SampleReady, &[Some("connect_network")]);
        assert_eq!(pub_snap.state_path, "operational_mode.Publishing");
        assert_eq!(pub_snap.leaf_state, "Publishing");

        let sense_snap = step_actions(&mut rt, HsmEvent::Published, &[Some("start_sampler")]);
        assert_eq!(sense_snap.state_path, "operational_mode.Sensing");
        assert_eq!(sense_snap.leaf_state, "Sensing");
    }

    #[test]
    fn battery_low_preempts_both_sensing_and_publishing() {
        let mut rt_sense = new_runtime();
        let low_from_sense = step_actions(
            &mut rt_sense,
            HsmEvent::BatteryLow,
            &[Some("shut_down_radios")],
        );
        assert_eq!(low_from_sense.state_path, "LowPower");
        assert_eq!(low_from_sense.leaf_state, "LowPower");

        let mut rt_pub = new_runtime();
        step_actions(
            &mut rt_pub,
            HsmEvent::SampleReady,
            &[Some("connect_network")],
        );
        let low_from_pub = step_actions(
            &mut rt_pub,
            HsmEvent::BatteryLow,
            &[Some("shut_down_radios")],
        );
        assert_eq!(low_from_pub.state_path, "LowPower");
        assert_eq!(low_from_pub.leaf_state, "LowPower");
    }

    #[test]
    fn charger_attached_recovers_low_power_to_sensing() {
        let mut rt = new_runtime();
        step_actions(&mut rt, HsmEvent::BatteryLow, &[Some("shut_down_radios")]);

        let recovered = step_actions(&mut rt, HsmEvent::ChargerAttached, &[Some("start_sampler")]);
        assert_eq!(recovered.state_path, "operational_mode.Sensing");
        assert_eq!(recovered.leaf_state, "Sensing");
    }

    #[test]
    fn low_power_ignores_sampling_and_publish_events() {
        let mut rt = new_runtime();
        step_actions(&mut rt, HsmEvent::BatteryLow, &[Some("shut_down_radios")]);

        let s1 = step_actions(&mut rt, HsmEvent::SampleReady, &[]);
        assert_eq!(s1.state_path, "LowPower");
        assert_eq!(s1.leaf_state, "LowPower");

        let s2 = step_actions(&mut rt, HsmEvent::Published, &[]);
        assert_eq!(s2.state_path, "LowPower");
        assert_eq!(s2.leaf_state, "LowPower");
    }

    #[test]
    fn a_press_enters_low_power_and_a_press_leaves_it() {
        let mut rt = new_runtime();

        // The producer reports the press; the chart gives it its meaning.
        let low = step_actions(&mut rt, HsmEvent::ButtonShort, &[Some("shut_down_radios")]);
        assert_eq!(low.state_path, "LowPower");

        let back = step_actions(&mut rt, HsmEvent::ButtonShort, &[Some("start_sampler")]);
        assert_eq!(back.state_path, "operational_mode.Sensing");

        // The family catches the press from Publishing as well.
        step_actions(&mut rt, HsmEvent::SampleReady, &[Some("connect_network")]);
        let low = step_actions(&mut rt, HsmEvent::ButtonShort, &[Some("shut_down_radios")]);
        assert_eq!(low.state_path, "LowPower");
    }

    #[test]
    fn actions_and_events_name_the_seam() {
        // The declaration trap: a state declared a second time loses its
        // activities, and every consumer dispatches by these names.
        assert_eq!(
            STATES,
            &[
                "operational_mode",
                "LowPower",
                "operational_mode.Sensing",
                "operational_mode.Publishing",
            ]
        );
        assert_eq!(
            EVENTS,
            &[
                "battery_low",
                "button_short",
                "charger_attached",
                "sample_ready",
                "published",
            ]
        );
        assert_eq!(
            ACTIONS,
            &["connect_network", "shut_down_radios", "start_sampler"]
        );
    }
}
