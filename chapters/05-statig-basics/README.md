# Chapter 5: Behavior: States, Events, and Actions

## Problem & Systems Force

A traffic light whose lamps are written by whichever task last looked at the state ends with two lamps on at a change and with every new shortcut remembering every lamp it leaves behind. One compiled chart owns the sequence, and its entry and exit actions own the lamps: a lamp goes off on the exit path, whichever transition leaves it, and the next one goes on after it.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** The compiled chart `smc/ch05-traffic-light.smc` (`Red`, `Green`, `Amber`), each state with one entry action and one exit action. `actors/build.rs` stages the committed `ch05-traffic-light.smct` as `machine.rs`, and the board crates step it through `HsmRuntime`. The hand-written `statig` twin is kept in `handwritten/` for Book 1 Appendix E.
- **Layer 3 (Channels & Rungs):** `EVENTS: Channel<_, HsmEvent, 16>`:
  - `ThreadModeRawMutex` on `pico2w` and `nucleo_u545` (single thread-mode executor).
  - `CriticalSectionRawMutex` on `esp32s3` (`esp_rtos` requirement).
  - Overflow policy: lossy `try_send` for a tick; lossless `send().await` for a press.
- **Layer 2 (Producers & Workers):** `tick_producer` (3 s ticks), `button_producer` (20 ms settle), and `traffic_task` (the consumer). The three lamps are the workers: the consumer turns the chart's actions into lamp writes through `dispatch_actions`.
- **Layer 1 (BSP):** `cookbook-boards` (`Board::init`), which hands the crate `BoardPeripherals::traffic_light`. No pin is named outside `boards/`.

## Invariants & Proving Tests

- **Exit before entry:** a transition emits the exit action of the state it leaves and then the entry action of the state it enters, pinned by `the_cycle_turns_each_lamp_off_before_the_next_one_on` in `actors`.
- **One lamp at a time:** nothing but `dispatch_actions` writes a lamp, and only the chart's actions name a write.
- **The shortcut exists in `Green` only:** `a_pedestrian_is_honored_only_in_green` in `actors` and in `handwritten`.
- **Seam names:** `actions_name_the_lamps_the_seam_writes` pins the six action names that `dispatch_actions` matches.
- **The hand-written twin:** four tests in `handwritten`, among them `the_callbacks_log_every_dispatch_and_transition`.

## Break-It Lab

- In a copy of `ch05-traffic-light.smc` (the Web Compiler on `flowsorcery.com/compiler`, or `flowctl compile`), take the exit action off `Amber`. When the light next returns to `Red`, `Amber` stays on beside it: no exit action turned it off.
- In the same copy, write the exit action on a second line under the state instead of the same line. The compiler takes the later declaration as the whole state, the entry action is gone, and `Amber` never lights.

## Real vs. Simulated Scope

- Runs on real board timers, debounced GPIO inputs and three lamps per board: `pico2w` `GP6`/`GP7`/`GP8` with the button on `GP14`; `nucleo_u545` `PB10`/`PB5`/`PA8` with `PC13`; `esp32s3` `GPIO16`/`GPIO17`/`GPIO18` with `GPIO0`. No simulated stubs.

## Commands

Run from `cookbook-1/chapters/05-statig-basics/`:

```bash
(cd actors && cargo test)
(cd handwritten && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
