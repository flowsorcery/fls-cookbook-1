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
    use super::machine::{HsmEvent, HsmRuntime, HsmSnapshot, ACTIONS, EVENTS, SLOTS, STATES};

    /// Entering `Initializing` from `Idle`: the family clears the bring-up
    /// budget, then the first step is ordered.
    const ENTER_PROBING: [Option<&str>; 2] = [Some("reset_attempts"), Some("probe_who_am_i")];

    /// Entering `Active`: the family clears the fault count, then the lamp
    /// shows the mode.
    const ENTER_SENSING: [Option<&str>; 2] = [Some("reset_faults"), Some("led_solid")];

    const REPROBE: [Option<&str>; 1] = [Some("probe_who_am_i")];
    const TO_BACKOFF: [Option<&str>; 1] = [Some("arm_backoff")];
    const TO_FAULT: [Option<&str>; 1] = [Some("arm_recovery")];
    const NOTHING: [Option<&str>; 0] = [];

    fn new_runtime() -> HsmRuntime {
        let mut rt = HsmRuntime::new(0);
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[Some("led_off")]);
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

    /// The chart's two counts as `machine_task` keeps them: a reported
    /// timeout is one attempt and a reported sample error is one fault, and
    /// the chart's two reset actions clear them. The seam writes both slots
    /// before every step.
    struct Seam {
        attempts: i32,
        faults: i32,
    }

    impl Seam {
        fn new() -> Self {
            Self {
                attempts: 0,
                faults: 0,
            }
        }

        fn write(&self, rt: &mut HsmRuntime) {
            rt.set_slot("attempts", self.attempts)
                .expect("attempts slot");
            rt.set_slot("faults", self.faults).expect("faults slot");
        }

        /// Step the chart, check its actions, then apply them to the counts.
        fn step(
            &mut self,
            rt: &mut HsmRuntime,
            ev: HsmEvent,
            actions: &[Option<&'static str>],
        ) -> HsmSnapshot {
            let (snap, acts, n, _, _) = rt.step_and_collect(ev);
            assert_eq!(&acts[..n], actions);
            for &action in acts[..n].iter().flatten() {
                match action {
                    "reset_attempts" => self.attempts = 0,
                    "reset_faults" => self.faults = 0,
                    _ => {}
                }
            }
            self.write(rt);
            snap
        }

        /// A step's outcome did not arrive in time.
        fn timeout(
            &mut self,
            rt: &mut HsmRuntime,
            actions: &[Option<&'static str>],
        ) -> HsmSnapshot {
            self.attempts += 1;
            self.write(rt);
            self.step(rt, HsmEvent::Timeout, actions)
        }

        /// The sampler reported a failed reading.
        fn sample_error(
            &mut self,
            rt: &mut HsmRuntime,
            actions: &[Option<&'static str>],
        ) -> HsmSnapshot {
            self.faults += 1;
            self.write(rt);
            self.step(rt, HsmEvent::SampleErr, actions)
        }

        /// The sampler reported a good reading.
        fn sample(
            &mut self,
            rt: &mut HsmRuntime,
            temp_centi: i32,
            actions: &[Option<&'static str>],
        ) -> HsmSnapshot {
            self.faults = 0;
            rt.set_slot("temp_centi", temp_centi)
                .expect("temp_centi slot");
            self.write(rt);
            self.step(rt, HsmEvent::Sample, actions)
        }

        /// Bring the device from Idle to Active.Sensing.
        fn to_sensing(&mut self, rt: &mut HsmRuntime) {
            let path = self.step(rt, HsmEvent::Start, &ENTER_PROBING).state_path;
            assert_eq!(path, "Initializing.Probing");
            let path = self
                .step(rt, HsmEvent::StepOk, &[Some("read_calib")])
                .state_path;
            assert_eq!(path, "Initializing.Calibrating");
            let path = self
                .step(rt, HsmEvent::StepOk, &[Some("start_measure")])
                .state_path;
            assert_eq!(path, "Initializing.Configuring");
            let path = self.step(rt, HsmEvent::StepOk, &ENTER_SENSING).state_path;
            assert_eq!(path, "Active.Sensing");
        }
    }

    #[test]
    fn smct_machine_exposes_expected_ch09_metadata() {
        assert_eq!(super::machine::HSM_NAME, "ch09_sensors");
        assert_eq!(
            STATES,
            &[
                "Idle",
                "Initializing",
                "Active",
                "SensorFault",
                "Initializing.Probing",
                "Initializing.Calibrating",
                "Initializing.Configuring",
                "Initializing.Backoff",
                "Active.Sensing",
                "Active.Overtemp",
            ]
        );
        assert_eq!(
            EVENTS,
            &[
                "start",
                "button_pressed",
                "step_ok",
                "timeout",
                "abort",
                "sample_err",
                "timer_elapsed",
                "sample",
            ]
        );
        assert_eq!(SLOTS, &["attempts", "faults", "temp_centi"]);
        // The declaration trap: a state declared a second time loses the
        // first declaration's activities. The two reset actions are the
        // seam's, and a dropped one would fail the tests below.
        assert_eq!(
            ACTIONS,
            &[
                "arm_backoff",
                "arm_recovery",
                "led_fast",
                "led_off",
                "led_solid",
                "probe_who_am_i",
                "read_calib",
                "reset_attempts",
                "reset_faults",
                "start_measure",
            ]
        );

        let mut rt = HsmRuntime::new(0);
        let init = rt.snapshot();
        assert_eq!(init.state_path, "Idle");
        assert_eq!(init.leaf_state, "Idle");
        let (init_acts, n) = rt.drain_actions();
        assert_eq!(&init_acts[..n], &[Some("led_off")]);
    }

    #[test]
    fn happy_init_then_button_and_abort_return_to_idle() {
        let mut rt = new_runtime();
        let probing = step_actions(&mut rt, HsmEvent::Start, &ENTER_PROBING);
        assert_eq!(probing.state_path, "Initializing.Probing");
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("read_calib")]);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("start_measure")]);
        let sensing = step_actions(&mut rt, HsmEvent::StepOk, &ENTER_SENSING);
        assert_eq!(sensing.state_path, "Active.Sensing");

        // The button stops the device.
        let idle = step_actions(&mut rt, HsmEvent::ButtonPressed, &[Some("led_off")]);
        assert_eq!(idle.state_path, "Idle");

        // And it starts initialization from Idle as well.
        let probing = step_actions(&mut rt, HsmEvent::ButtonPressed, &ENTER_PROBING);
        assert_eq!(probing.state_path, "Initializing.Probing");

        let aborted = step_actions(&mut rt, HsmEvent::Abort, &[Some("led_off")]);
        assert_eq!(aborted.state_path, "Idle");
    }

    #[test]
    fn three_reported_timeouts_trip_the_fault_and_recovery_clears_the_budget() {
        let mut seam = Seam::new();
        let mut rt = new_runtime();
        assert_eq!(
            seam.step(&mut rt, HsmEvent::Start, &ENTER_PROBING)
                .state_path,
            "Initializing.Probing"
        );

        // The first timeout, in Probing, goes to Backoff and back to Probing.
        let backoff1 = seam.timeout(&mut rt, &TO_BACKOFF);
        assert_eq!(backoff1.state_path, "Initializing.Backoff");
        let reprobe = seam.step(&mut rt, HsmEvent::TimerElapsed, &REPROBE);
        assert_eq!(reprobe.state_path, "Initializing.Probing");

        // The second, in Calibrating, does the same.
        seam.step(&mut rt, HsmEvent::StepOk, &[Some("read_calib")]);
        let backoff2 = seam.timeout(&mut rt, &TO_BACKOFF);
        assert_eq!(backoff2.state_path, "Initializing.Backoff");
        seam.step(&mut rt, HsmEvent::TimerElapsed, &REPROBE);

        // The third, from any step, trips SensorFault.
        seam.step(&mut rt, HsmEvent::StepOk, &[Some("read_calib")]);
        seam.step(&mut rt, HsmEvent::StepOk, &[Some("start_measure")]);
        let fault = seam.timeout(&mut rt, &TO_FAULT);
        assert_eq!(fault.state_path, "SensorFault");
        assert_eq!(seam.attempts, 3);

        // Recovery enters the family again, and the budget starts over: a
        // fourth timeout goes to Backoff, not straight back to the fault.
        let recover = seam.step(&mut rt, HsmEvent::TimerElapsed, &ENTER_PROBING);
        assert_eq!(recover.state_path, "Initializing.Probing");
        assert_eq!(seam.attempts, 0);
        let backoff3 = seam.timeout(&mut rt, &TO_BACKOFF);
        assert_eq!(backoff3.state_path, "Initializing.Backoff");
    }

    #[test]
    fn active_overtemp_hysteresis_and_ignored_sample_do_not_replay_action() {
        let mut rt = new_runtime();
        step_actions(&mut rt, HsmEvent::Start, &ENTER_PROBING);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("read_calib")]);
        step_actions(&mut rt, HsmEvent::StepOk, &[Some("start_measure")]);
        step_actions(&mut rt, HsmEvent::StepOk, &ENTER_SENSING);

        // At 40.00 C (4000 centi-C) the limit (> 4000) is not crossed, and
        // the chart emits nothing.
        rt.set_slot("temp_centi", 4000).expect("temp_centi slot");
        let steady = step_actions(&mut rt, HsmEvent::Sample, &NOTHING);
        assert_eq!(steady.state_path, "Active.Sensing");

        // At 40.01 C (4001 centi-C) the chart moves to Active.Overtemp.
        rt.set_slot("temp_centi", 4001).expect("temp_centi slot");
        let hot = step_actions(&mut rt, HsmEvent::Sample, &[Some("led_fast")]);
        assert_eq!(hot.state_path, "Active.Overtemp");

        // The deadband: 39.00 C and 38.01 C stay in Overtemp, and `led_fast`
        // is not repeated.
        for deadband in [3900, 3801] {
            rt.set_slot("temp_centi", deadband)
                .expect("temp_centi slot");
            let stay = step_actions(&mut rt, HsmEvent::Sample, &NOTHING);
            assert_eq!(stay.state_path, "Active.Overtemp");
        }

        // At 38.00 C (<= 3800) the chart returns to Active.Sensing.
        rt.set_slot("temp_centi", 3800).expect("temp_centi slot");
        let cool = step_actions(&mut rt, HsmEvent::Sample, &[Some("led_solid")]);
        assert_eq!(cool.state_path, "Active.Sensing");
    }

    #[test]
    fn five_errors_in_a_row_trip_the_fault_and_a_good_reading_clears_the_count() {
        let mut seam = Seam::new();
        let mut rt = new_runtime();
        seam.to_sensing(&mut rt);

        // Four errors, a good reading, four errors: the count started over,
        // so the device keeps sensing.
        for _ in 1..=4 {
            let snap = seam.sample_error(&mut rt, &NOTHING);
            assert_eq!(snap.state_path, "Active.Sensing");
        }
        let good = seam.sample(&mut rt, 2500, &NOTHING);
        assert_eq!(good.state_path, "Active.Sensing");
        assert_eq!(seam.faults, 0);
        for _ in 1..=4 {
            let snap = seam.sample_error(&mut rt, &NOTHING);
            assert_eq!(snap.state_path, "Active.Sensing");
        }

        // The fifth error in a row trips SensorFault, and abort leaves it.
        let fault = seam.sample_error(&mut rt, &TO_FAULT);
        assert_eq!(fault.state_path, "SensorFault");
        let idle = step_actions(&mut rt, HsmEvent::Abort, &[Some("led_off")]);
        assert_eq!(idle.state_path, "Idle");
    }

    #[test]
    fn a_new_visit_does_not_inherit_the_last_visit_faults() {
        let mut seam = Seam::new();
        let mut rt = new_runtime();
        seam.to_sensing(&mut rt);

        // Leave Active one error short of the limit.
        for _ in 1..=4 {
            seam.sample_error(&mut rt, &NOTHING);
        }
        step_actions(&mut rt, HsmEvent::ButtonPressed, &[Some("led_off")]);
        assert_eq!(seam.faults, 4);

        // In Idle nothing clears the count, and nothing needs to. The next
        // visit to Active clears it on the way in, so one error there is one
        // fault, not the fifth.
        seam.to_sensing(&mut rt);
        assert_eq!(seam.faults, 0);
        let snap = seam.sample_error(&mut rt, &NOTHING);
        assert_eq!(snap.state_path, "Active.Sensing");
    }
}
