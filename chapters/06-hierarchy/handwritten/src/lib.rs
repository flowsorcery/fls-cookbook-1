//! Chapter 6's hand-written modes device, kept for Appendix E of Book 1
//! ("Under the hood") and as the comparison for the compiled charts in
//! `../actors/`. It shows what a chart cannot hold in DSL v3: a value that
//! belongs to one visit of a state (`running(sample_count)`) and a draft
//! that a transition constructs (`editing(draft)`), inside superstates that
//! own family-wide transitions.
//!
//! On the board the context held the LED pin. Here it holds one level, so
//! the machine runs on the PC (`cargo test`) and needs no hardware. As in
//! the chart, the `active` superstate owns the lamp.

use statig::prelude::*;

pub const SETTINGS: usize = 4;

#[derive(Clone, Copy, Debug)]
pub enum Event {
    Start,
    Wake,
    Pause,
    Resume,
    OpenMenu,
    Close,
    Select,
    Up,
    Down,
    Confirm,
    Back,
    Cancel,
    Tick,
}

/// The context the machine borrows at dispatch time.
#[derive(Debug, Default)]
pub struct Bench {
    pub led: bool,
}

#[derive(Default)]
pub struct ModesDevice {
    pub settings: [i16; SETTINGS],
    pub cursor: usize,
}

#[state_machine(
    initial = "State::standby()",
    state(derive(Debug)),
    superstate(derive(Debug))
)]
impl ModesDevice {
    #[state(entry_action = "on_enter_standby")]
    fn standby(event: &Event, context: &mut Bench) -> Outcome<State> {
        let _ = context;
        match event {
            Event::Start | Event::Wake => Transition(State::running(0)),
            _ => Super,
        }
    }

    #[superstate(entry_action = "on_enter_active", exit_action = "on_exit_active")]
    fn active(&mut self, event: &Event) -> Outcome<State> {
        match event {
            Event::Cancel => Transition(State::standby()),
            Event::Pause => Transition(State::paused()),
            _ => Super,
        }
    }

    #[state(superstate = "active", entry_action = "on_enter_running")]
    fn running(sample_count: &mut u32, event: &Event) -> Outcome<State> {
        match event {
            Event::Tick => {
                *sample_count = sample_count.saturating_add(1);
                Handled
            }
            Event::OpenMenu => Transition(State::choosing()),
            _ => Super,
        }
    }

    #[state(superstate = "active")]
    fn paused(event: &Event) -> Outcome<State> {
        match event {
            Event::Resume => Transition(State::running(0)),
            Event::OpenMenu => Transition(State::choosing()),
            _ => Super,
        }
    }

    #[superstate(superstate = "active")]
    fn menu(event: &Event) -> Outcome<State> {
        match event {
            Event::Back | Event::Close => Transition(State::running(0)),
            _ => Super,
        }
    }

    #[state(superstate = "menu")]
    fn choosing(&mut self, event: &Event) -> Outcome<State> {
        match event {
            Event::Up => {
                self.cursor = (self.cursor + 1) % SETTINGS;
                Handled
            }
            Event::Down => {
                self.cursor = (self.cursor + SETTINGS - 1) % SETTINGS;
                Handled
            }
            Event::Select | Event::Confirm => {
                let draft = self.settings[self.cursor];
                Transition(State::editing(draft))
            }
            _ => Super,
        }
    }

    #[state(superstate = "menu", entry_action = "on_enter_editing")]
    fn editing(&mut self, draft: &mut i16, event: &Event) -> Outcome<State> {
        match event {
            Event::Up => {
                *draft += 1;
                Handled
            }
            Event::Down => {
                *draft -= 1;
                Handled
            }
            Event::Confirm => {
                self.settings[self.cursor] = *draft;
                Transition(State::choosing())
            }
            Event::Back => Transition(State::choosing()),
            _ => Super,
        }
    }

    #[action]
    fn on_enter_standby(context: &mut Bench) {
        context.led = false;
    }

    #[action]
    fn on_enter_active(context: &mut Bench) {
        context.led = true;
    }

    #[action]
    fn on_exit_active(context: &mut Bench) {
        context.led = false;
    }

    #[action]
    fn on_enter_running(sample_count: &mut u32, context: &mut Bench) {
        // An entry action observes the count; a transition sets it.
        let _ = *sample_count;
        let _ = context;
    }

    #[action]
    fn on_enter_editing(draft: &mut i16) {
        // An entry action observes the draft; a transition sets it.
        let _ = *draft;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine with setting 1 stored as 7, on its context, past the
    /// initial entry actions.
    fn started() -> (StateMachine<ModesDevice>, Bench) {
        let mut bench = Bench::default();
        let device = ModesDevice {
            settings: [0, 7, 0, 0],
            cursor: 0,
        };
        let sm = device
            .uninitialized_state_machine()
            .init_with_context(&mut bench)
            .into();
        (sm, bench)
    }

    /// Drive the device to the menu, with the cursor on setting 1.
    fn choosing() -> (StateMachine<ModesDevice>, Bench) {
        let (mut sm, mut bench) = started();
        sm.handle_with_context(&Event::Start, &mut bench);
        sm.handle_with_context(&Event::OpenMenu, &mut bench);
        sm.handle_with_context(&Event::Up, &mut bench);
        (sm, bench)
    }

    #[test]
    fn the_sample_count_belongs_to_one_visit_of_running() {
        let (mut sm, mut bench) = started();
        sm.handle_with_context(&Event::Start, &mut bench);
        sm.handle_with_context(&Event::Tick, &mut bench);
        sm.handle_with_context(&Event::Tick, &mut bench);
        if let State::Running { sample_count, .. } = sm.state() {
            assert_eq!(*sample_count, 2);
        } else {
            panic!("expected Running");
        }
        sm.handle_with_context(&Event::Pause, &mut bench);
        sm.handle_with_context(&Event::Resume, &mut bench);
        if let State::Running { sample_count, .. } = sm.state() {
            assert_eq!(*sample_count, 0, "re-entering running starts a new count");
        } else {
            panic!("expected Running");
        }
    }

    #[test]
    fn the_lamp_follows_the_active_family_and_cancel_catches_from_menu() {
        let (mut sm, mut bench) = started();
        assert_eq!(bench.led, false);
        sm.handle_with_context(&Event::Start, &mut bench);
        assert_eq!(bench.led, true);
        sm.handle_with_context(&Event::OpenMenu, &mut bench);
        assert_eq!(bench.led, true, "the menu is inside Active");
        sm.handle_with_context(&Event::Select, &mut bench);
        assert_eq!(bench.led, true, "editing is inside Active");
        sm.handle_with_context(&Event::Cancel, &mut bench);
        assert!(matches!(sm.state(), State::Standby { .. }));
        assert_eq!(bench.led, false);
    }

    #[test]
    fn a_draft_lives_until_commit_or_discard() {
        let (mut sm, mut bench) = choosing();
        sm.handle_with_context(&Event::Select, &mut bench);
        if let State::Editing { draft, .. } = sm.state() {
            assert_eq!(*draft, 7, "the draft starts as the stored setting");
        } else {
            panic!("expected Editing");
        }
        sm.handle_with_context(&Event::Up, &mut bench);
        sm.handle_with_context(&Event::Back, &mut bench);
        assert_eq!(sm.settings[1], 7, "back discards the draft");
        sm.handle_with_context(&Event::Select, &mut bench);
        sm.handle_with_context(&Event::Up, &mut bench);
        sm.handle_with_context(&Event::Confirm, &mut bench);
        assert_eq!(sm.settings[1], 8, "confirm writes the draft");
        sm.handle_with_context(&Event::Select, &mut bench);
        sm.handle_with_context(&Event::Down, &mut bench);
        sm.handle_with_context(&Event::Cancel, &mut bench);
        assert_eq!(sm.settings[1], 8, "cancel from the deepest state discards");
    }
}
