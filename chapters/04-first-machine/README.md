# Chapter 4: Thinking in Statecharts

## Problem & Systems Force

Adding a button toggle onto Chapter 03's independent `blink` task exposes a race: if two tasks mutate the LED or share flags ad hoc, the blink timer turns the LED back on right after the button turns it off. Routing `TimerElapsed` and `ButtonPressed` events through one typed `Channel` into a state machine gives one owner for policy and LED state.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** The compiled chart `smc/ch04-blinky.smc` (`Idle`, `LedOn`, `LedOff`). `actors/build.rs` stages the committed `ch04-blinky.smct` as `machine.rs`, and the board crates step it through `HsmRuntime`. The hand-written `statig` twin is kept in `handwritten/` for Book 1 Appendix E.
- **Layer 3 (Channels & Rungs):** `EVENTS: Channel<_, HsmEvent, 16>`:
  - `ThreadModeRawMutex` on `pico2w` and `nucleo_u545` (single thread-mode executor).
  - `CriticalSectionRawMutex` on `esp32s3` (`esp_rtos` requirement).
  - Overflow policy: lossy `try_send` for `TimerElapsed`; lossless `send().await` for `ButtonPressed`.
- **Layer 2 (Producers & Workers):** `timer_producer` (500 ms ticks), `button_producer` (20 ms debounce), and `blinky_task` (the consumer). The LED is the worker: the consumer turns the chart's actions into LED writes through `dispatch_actions`.
- **Layer 1 (BSP):** `cookbook-boards` (`Board::init`). No pin is named outside `boards/`.

## Invariants & Proving Tests

- **Single policy owner:** Only `blinky_task` writes the LED, and only through actions the chart emits.
- **Initial state:** `HsmRuntime::new` lands in `LedOn` and queues `set_led_high` (asserted by `started` in the `actors` tests).
- **Timer ignored in `Idle`:** `button_pauses_in_idle_and_timer_cannot_wake_it`, in `actors` (by action) and in `handwritten` (by state).
- **Toggle order:** `timer_toggles_the_led` in `actors` asserts `set_led_low` then `set_led_high`.
- **Seam names:** `actions_name_the_led_writes_the_seam_dispatches` pins the action and event names that `dispatch_actions` matches.

## Break-It Lab

- Compile a copy of `ch04-blinky.smc` with the line `Idle => LedOn : timer_elapsed;` added (the Web Compiler on `flowsorcery.com/compiler`, or `flowctl compile`), and watch the 500 ms timer wake the LED out of `Idle`.
- Switch `button_producer` from 20 ms debounced `send().await` to raw edge `try_send` and watch switch bounce double-toggle `LedOn -> Idle -> LedOn`.

## Real vs. Simulated Scope

- Runs 100% on real board timers, debounced GPIO inputs (`PIN_14`/`PC13`/`GPIO0`), and LEDs (`PIN_15`/`PA5`/`GPIO4`) across all three boards with no simulated stubs.

## Commands

Run from `cookbook-1/chapters/04-first-machine/`:

```bash
(cd actors && cargo test)
(cd handwritten && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
