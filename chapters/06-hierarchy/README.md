# Chapter 6: Hierarchy and Data

## Problem & Systems Force

A settings menu written as flat states repeats `cancel` in every leaf, and one forgotten arm traps the user in a nested state. Grouping the leaves under superstates puts each shared transition in one place: the `Active` family owns `cancel` and the lamp, and the `Menu` family owns the way back. The data the chart cannot hold (the settings, the cursor and the draft) lives in the seam and changes only through the chart's actions.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** Two compiled charts. `smc/ch06-modes.smc` (`Standby`; `Active::{Running, Paused, Menu::{Choosing, Editing}}`) and `smc/ch06-countdown.smc` (`Off`, `Lit`). `actors/build.rs` stages both committed `.smct` files, as `modes.rs` and `countdown.rs`, and the board crates step them through `HsmRuntime`. The hand-written `statig` device, with its state-local data, is kept in `handwritten/` for Book 1 Appendix E.
- **Layer 3 (Channels & Rungs):** One channel per machine: `MODES: Channel<_, modes::HsmEvent, 16>` and `COUNTDOWN: Channel<_, countdown::HsmEvent, 16>`.
  - `ThreadModeRawMutex` on `pico2w` and `nucleo_u545`; `CriticalSectionRawMutex` on `esp32s3`.
  - Overflow policy: lossless `send().await` on both channels.
- **Layer 2 (Producers & Workers):** `scenario_producer` (a scripted user, one event a second), `button_producer` (20 ms settle), `modes_task` and `countdown_task` (one consumer per machine).
- **Layer 1 (BSP):** `cookbook-boards` (`Board::init`). No pin is named outside `boards/`.

## Invariants & Proving Tests

- **The family owns the lamp:** `the_active_family_owns_the_lamp` and `cancel_from_the_deepest_state_runs_one_family_exit` in `actors`: the `Active` entry and exit actions run once per crossing, for every child.
- **An internal move stays inside the state:** `an_edit_stays_inside_the_state_and_does_not_load_again` pins that `up` and `down` emit their own action and do not run `load_setting` again.
- **Commit on confirm, discard on anything else:** `confirm_writes_the_draft_and_back_drops_it`.
- **The wait restarts with each visit:** in `actors`, `the_wait_is_measured_from_entry`, `a_new_visit_starts_the_wait_again` and `an_event_that_leaves_the_state_alone_does_not_restart_the_wait` drive the runtime's own clock.
- **The hand-written twin:** three tests in `handwritten`, among them `the_sample_count_belongs_to_one_visit_of_running`.

## Break-It Lab

- In a copy of `ch06-modes.smc` (the Web Compiler on `flowsorcery.com/compiler`), move `Active => Standby : cancel;` under `Running` alone, then send `pause` and `cancel`: from `Paused` the press is no longer handled, and the device stays where it is.
- In `countdown_task`, replace the two calls to `wait.follow` with a fresh `Timer::after` on every event. The wait then restarts after any event, and the lamp can stay on far longer than ten seconds.

## Real vs. Simulated Scope

- Runs on real board timers, debounced GPIO inputs and lamps: the status LED (`GP15`/`PA5`/`GPIO4`) shows the device active; the green traffic-light lamp (`GP8`/`PA8`/`GPIO18`) is the countdown's lamp; the button is `GP14`/`PC13`/`GPIO0`.
- `scenario_producer` feeds a 16-event script in place of an external keypad.

## Commands

Run from `cookbook-1/chapters/06-hierarchy/`:

```bash
(cd actors && cargo test)
(cd handwritten && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
