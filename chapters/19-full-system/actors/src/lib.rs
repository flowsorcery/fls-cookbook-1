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

/// The network machine of Chapter 12, `ch12-network`, compiled for this
/// crate too: the capstone and Chapter 12 run the same chart.
#[allow(
    dead_code,
    unused_variables,
    unused_mut,
    non_camel_case_types,
    non_snake_case,
    clippy::too_many_arguments,
    clippy::type_complexity
)]
pub mod network {
    include!(concat!(env!("OUT_DIR"), "/network.rs"));
}

#[cfg(test)]
mod tests {
    use super::machine::{HsmEvent, HsmRuntime, ACTIONS, EVENTS, GUARDS, STATES};

    fn new_runtime(charging: bool) -> HsmRuntime {
        let mut rt = HsmRuntime::new(0);
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[Some("run_self_test")]);
        // HsmContext::new initializes guards to [true, true, false] for
        // ["charging", "temp_hot", "network_ready"]; explicitly baseline them.
        rt.set_guard("temp_hot", false).expect("set temp_hot guard");
        rt.set_guard("network_ready", false)
            .expect("set network_ready guard");
        rt.set_guard("charging", charging)
            .expect("set charging guard");
        rt
    }

    #[test]
    fn canonical_chart_metadata_and_initial_trial_boot() {
        assert!(STATES.contains(&"trial_boot.bring_up"));
        assert!(STATES.contains(&"failed"));
        assert!(STATES.contains(&"operational_mode.sensing"));
        assert!(STATES.contains(&"operational_mode.standby"));
        assert!(STATES.contains(&"operational_mode.updating"));
        assert!(STATES.contains(&"low_power"));
        assert!(!STATES
            .iter()
            .any(|s| s.contains("Active") || s.contains("Network")));

        assert_eq!(GUARDS, &["charging", "temp_hot", "network_ready"]);
        assert!(EVENTS.contains(&"trial_ok"));
        assert!(EVENTS.contains(&"boot_fail"));
        assert!(EVENTS.contains(&"ota_begin"));
        assert!(EVENTS.contains(&"ota_done"));
        assert!(ACTIONS.contains(&"run_self_test"));
        assert!(ACTIONS.contains(&"mark_booted"));
        assert!(ACTIONS.contains(&"refuse_wdt"));

        let mut rt = HsmRuntime::new(0);
        let snap = rt.snapshot();
        assert_eq!(snap.state_path, "trial_boot.bring_up");
        assert_eq!(snap.leaf_state, "bring_up");
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[Some("run_self_test")]);
    }

    #[test]
    fn trial_boot_ok_and_sensing_standby_toggle() {
        let mut rt = new_runtime(true);

        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::TrialOk);
        assert_eq!(snap.state_path, "operational_mode.sensing");
        assert_eq!(snap.leaf_state, "sensing");
        assert_eq!(&acts[..n], &[Some("mark_booted"), Some("cadence_fast")]);

        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::ButtonShort);
        assert_eq!(snap.state_path, "operational_mode.standby");
        assert_eq!(snap.leaf_state, "standby");
        assert_eq!(&acts[..n], &[Some("cadence_slow")]);

        // SampleReady is ignored in standby and must not emit actions.
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::SampleReady);
        assert_eq!(snap.state_path, "operational_mode.standby");
        assert_eq!(&acts[..n], &[]);

        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::ButtonShort);
        assert_eq!(snap.state_path, "operational_mode.sensing");
        assert_eq!(snap.leaf_state, "sensing");
        assert_eq!(&acts[..n], &[Some("cadence_fast")]);
    }

    #[test]
    fn sample_ready_guard_priority_temp_hot_network_ready_ring_push() {
        let mut rt = new_runtime(false);
        let (_, acts, n, _, _) = rt.step_and_collect(HsmEvent::TrialOk);
        assert_eq!(&acts[..n], &[Some("mark_booted"), Some("cadence_fast")]);

        // temp_hot=false, network_ready=false -> offline ring_push.
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::SampleReady);
        assert_eq!(snap.state_path, "operational_mode.sensing");
        assert_eq!(&acts[..n], &[Some("ring_push")]);

        // temp_hot=false, network_ready=true -> publish.
        rt.set_guard("network_ready", true)
            .expect("enable network_ready");
        let (_, acts, n, _, _) = rt.step_and_collect(HsmEvent::SampleReady);
        assert_eq!(&acts[..n], &[Some("publish")]);

        // temp_hot=true takes precedence even when network_ready=true.
        rt.set_guard("temp_hot", true).expect("enable temp_hot");
        let (_, acts, n, _, _) = rt.step_and_collect(HsmEvent::SampleReady);
        assert_eq!(&acts[..n], &[Some("alert_overtemp")]);

        // Clearing temp_hot restores publish path.
        rt.set_guard("temp_hot", false).expect("clear temp_hot");
        let (_, acts, n, _, _) = rt.step_and_collect(HsmEvent::SampleReady);
        assert_eq!(&acts[..n], &[Some("publish")]);
    }

    #[test]
    fn ota_begin_charging_guard_and_ota_done_returns_to_trial_boot() {
        let mut rt = new_runtime(false);
        let (_, acts, n, _, _) = rt.step_and_collect(HsmEvent::TrialOk);
        assert_eq!(&acts[..n], &[Some("mark_booted"), Some("cadence_fast")]);

        // OtaBegin blocked when charging == false.
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::OtaBegin);
        assert_eq!(snap.state_path, "operational_mode.sensing");
        assert_eq!(&acts[..n], &[]);

        // OtaBegin allowed when charging == true.
        rt.set_guard("charging", true).expect("enable charging");
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::OtaBegin);
        assert_eq!(snap.state_path, "operational_mode.updating");
        assert_eq!(snap.leaf_state, "updating");
        assert_eq!(&acts[..n], &[Some("begin_staging")]);

        // ButtonShort is ignored while updating.
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::ButtonShort);
        assert_eq!(snap.state_path, "operational_mode.updating");
        assert_eq!(&acts[..n], &[]);

        // OtaDone transitions back to trial_boot.bring_up and runs self-test.
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::OtaDone);
        assert_eq!(snap.state_path, "trial_boot.bring_up");
        assert_eq!(snap.leaf_state, "bring_up");
        assert_eq!(&acts[..n], &[Some("run_self_test")]);

        // TrialOk commits the new boot.
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::TrialOk);
        assert_eq!(snap.state_path, "operational_mode.sensing");
        assert_eq!(&acts[..n], &[Some("mark_booted"), Some("cadence_fast")]);
    }

    #[test]
    fn low_power_and_recovery_guards() {
        let mut rt = new_runtime(false);
        let (_, acts, n, _, _) = rt.step_and_collect(HsmEvent::TrialOk);
        assert_eq!(&acts[..n], &[Some("mark_booted"), Some("cadence_fast")]);

        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::BatteryLow);
        assert_eq!(snap.state_path, "low_power");
        assert_eq!(snap.leaf_state, "low_power");
        assert_eq!(&acts[..n], &[Some("ordered_teardown")]);

        // ChargerAttached blocked when charging == false.
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::ChargerAttached);
        assert_eq!(snap.state_path, "low_power");
        assert_eq!(&acts[..n], &[]);

        // ChargerAttached recovers when charging == true.
        rt.set_guard("charging", true).expect("enable charging");
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::ChargerAttached);
        assert_eq!(snap.state_path, "operational_mode.sensing");
        assert_eq!(&acts[..n], &[Some("cadence_fast")]);

        // BatteryLow from standby also transitions to low_power; ButtonShort recovers.
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::ButtonShort);
        assert_eq!(snap.state_path, "operational_mode.standby");
        assert_eq!(&acts[..n], &[Some("cadence_slow")]);

        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::BatteryLow);
        assert_eq!(snap.state_path, "low_power");
        assert_eq!(&acts[..n], &[Some("ordered_teardown")]);

        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::ButtonShort);
        assert_eq!(snap.state_path, "operational_mode.sensing");
        assert_eq!(&acts[..n], &[Some("cadence_fast")]);
    }

    #[test]
    fn boot_fail_and_trial_boot_button_abort_refuse_wdt() {
        let mut rt = new_runtime(true);
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::BootFail);
        assert_eq!(snap.state_path, "failed");
        assert_eq!(snap.leaf_state, "failed");
        assert_eq!(&acts[..n], &[Some("refuse_wdt")]);

        // Failed state ignores TrialOk (cannot commit OTA after boot failure).
        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::TrialOk);
        assert_eq!(snap.state_path, "failed");
        assert_eq!(&acts[..n], &[]);

        // Operator short press during trial_boot also aborts to failed.
        let mut rt2 = new_runtime(true);
        let (snap2, acts2, n2, _, _) = rt2.step_and_collect(HsmEvent::ButtonShort);
        assert_eq!(snap2.state_path, "failed");
        assert_eq!(&acts2[..n2], &[Some("refuse_wdt")]);
    }

    #[test]
    fn trial_ok_emits_mark_booted_then_cadence_fast_losslessly() {
        let mut rt = HsmRuntime::new(0);
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[Some("run_self_test")]);

        let (snap, acts, n, _, _) = rt.step_and_collect(HsmEvent::TrialOk);
        assert_eq!(snap.leaf_state, "sensing");
        assert_eq!(&acts[..n], &[Some("mark_booted"), Some("cadence_fast")]);
    }

    /// The network machine beside the supervisor is Chapter 12's chart, and
    /// its actions name the seam the board crates dispatch.
    #[test]
    fn the_network_machine_is_chapter_12s_chart() {
        use super::network::{self as net, HsmEvent as NetEvent, HsmRuntime as NetRuntime};
        assert_eq!(net::HSM_NAME, "ch12_network");
        assert_eq!(
            net::ACTIONS,
            &[
                "arm_backoff",
                "connect_mqtt",
                "mqtt_online",
                "wifi_reconnect"
            ]
        );

        let mut rt = NetRuntime::new(0);
        assert_eq!(rt.snapshot().state_path, "Disconnected");
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[Some("wifi_reconnect")]);

        let (snap, acts, n, _, _) = rt.step_and_collect(NetEvent::WifiUp);
        assert_eq!(&acts[..n], &[Some("connect_mqtt")]);
        assert_eq!(snap.state_path, "WifiConnected.MqttConnecting");
        let (snap, acts, n, _, _) = rt.step_and_collect(NetEvent::MqttUp);
        assert_eq!(&acts[..n], &[Some("mqtt_online")]);
        assert_eq!(snap.state_path, "WifiConnected.MqttConnected");

        // A dropped link is caught by the family, from either child.
        let (snap, acts, n, _, _) = rt.step_and_collect(NetEvent::WifiDown);
        assert_eq!(&acts[..n], &[Some("wifi_reconnect")]);
        assert_eq!(snap.state_path, "Disconnected");
    }
}
