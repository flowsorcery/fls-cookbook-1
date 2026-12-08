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
        assert_eq!(snap.state_path, "Disconnected");
        assert_eq!(snap.leaf_state, "Disconnected");
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[Some("wifi_reconnect")]);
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
    fn boot_to_mqtt_connected_happy_path() {
        let mut rt = new_runtime();

        let connecting = step_actions(&mut rt, HsmEvent::WifiUp, &[Some("connect_mqtt")]);
        assert_eq!(connecting.state_path, "WifiConnected.MqttConnecting");
        assert_eq!(connecting.leaf_state, "MqttConnecting");

        let connected = step_actions(&mut rt, HsmEvent::MqttUp, &[Some("mqtt_online")]);
        assert_eq!(connected.state_path, "WifiConnected.MqttConnected");
        assert_eq!(connected.leaf_state, "MqttConnected");
    }

    #[test]
    fn mqtt_down_from_connecting_enters_backoff_and_retries() {
        let mut rt = new_runtime();
        step_actions(&mut rt, HsmEvent::WifiUp, &[Some("connect_mqtt")]);

        let backoff = step_actions(&mut rt, HsmEvent::MqttDown, &[Some("arm_backoff")]);
        assert_eq!(backoff.state_path, "WifiConnected.Backoff");
        assert_eq!(backoff.leaf_state, "Backoff");

        let retry = step_actions(&mut rt, HsmEvent::TimerElapsed, &[Some("connect_mqtt")]);
        assert_eq!(retry.state_path, "WifiConnected.MqttConnecting");
        assert_eq!(retry.leaf_state, "MqttConnecting");
    }

    #[test]
    fn publish_timeout_guard_boundary_below_and_at_3() {
        let mut rt = new_runtime();
        step_actions(&mut rt, HsmEvent::WifiUp, &[Some("connect_mqtt")]);
        step_actions(&mut rt, HsmEvent::MqttUp, &[Some("mqtt_online")]);

        rt.set_slot("attempts", 2).expect("attempts slot");
        let backoff = step_actions(&mut rt, HsmEvent::PublishTimeout, &[Some("arm_backoff")]);
        assert_eq!(backoff.state_path, "WifiConnected.Backoff");

        step_actions(&mut rt, HsmEvent::TimerElapsed, &[Some("connect_mqtt")]);
        step_actions(&mut rt, HsmEvent::MqttUp, &[Some("mqtt_online")]);

        rt.set_slot("attempts", 3).expect("attempts slot");
        let reconnect = step_actions(&mut rt, HsmEvent::PublishTimeout, &[Some("connect_mqtt")]);
        assert_eq!(reconnect.state_path, "WifiConnected.MqttConnecting");
    }

    #[test]
    fn wifi_down_cancels_all_wifi_connected_children() {
        // From MqttConnecting
        let mut rt = new_runtime();
        step_actions(&mut rt, HsmEvent::WifiUp, &[Some("connect_mqtt")]);
        let d1 = step_actions(&mut rt, HsmEvent::WifiDown, &[Some("wifi_reconnect")]);
        assert_eq!(d1.state_path, "Disconnected");

        // From MqttConnected
        step_actions(&mut rt, HsmEvent::WifiUp, &[Some("connect_mqtt")]);
        step_actions(&mut rt, HsmEvent::MqttUp, &[Some("mqtt_online")]);
        let d2 = step_actions(&mut rt, HsmEvent::WifiDown, &[Some("wifi_reconnect")]);
        assert_eq!(d2.state_path, "Disconnected");

        // From Backoff
        step_actions(&mut rt, HsmEvent::WifiUp, &[Some("connect_mqtt")]);
        step_actions(&mut rt, HsmEvent::MqttDown, &[Some("arm_backoff")]);
        let d3 = step_actions(&mut rt, HsmEvent::WifiDown, &[Some("wifi_reconnect")]);
        assert_eq!(d3.state_path, "Disconnected");
    }

    #[test]
    fn disconnected_ignores_mqtt_and_timer_events() {
        let mut rt = new_runtime();

        for ev in [
            HsmEvent::MqttUp,
            HsmEvent::MqttDown,
            HsmEvent::PublishTimeout,
            HsmEvent::TimerElapsed,
        ] {
            let snap = step_actions(&mut rt, ev, &[]);
            assert_eq!(snap.state_path, "Disconnected");
            assert_eq!(snap.leaf_state, "Disconnected");
        }
    }
}
