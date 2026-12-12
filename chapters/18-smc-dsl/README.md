# Chapter 18: The Design Method and the FlowSorcery Toolset

## Problem & Systems Force

Hand-translating a nested chart into Rust `statig` code drifts from its diagram and hides a typo until runtime, and a diagram nobody tests drifts the same way. `cookbook-1/chapters/18-smc-dsl/` follows the book's design loop (Think, Model, Try, Generate) on two charts in one `actors` crate: `calculator.smc`, a hierarchical pocket calculator that the three boards run behind a USB console, and `parallel.smc`, one machine with two regions that the host tests alone drive.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch18_smc_dsl_actors::machine`, compiled from `cookbook-1/smc/calculator.smc` (`STATES` of 17 names, `EVENTS` of 8, the guards `key == minus`, `eval_ok` and `eval_fail`, no actions and no slots), stepped via `step_and_collect()`. Beside it `ch18_smc_dsl_actors::parallel`, compiled from `cookbook-1/smc/parallel.smc`: two regions, `link` and `sampling`, that `smc-statig` writes as the cross-product of their states, five names in `STATES` (four leaves under `logger`), the events `link_up`, `link_down`, `start` and `stop`, and the actions `boot`, `note_link` and `note_sampling`. No board runs it.
- **Layer 3 (Channels & Rungs):**
  - Channels & atomics: `EVENTS_CELL: Channel<_, AppEvent, 32>`, `LED_CELL: Channel<_, LedCmd, 8>`, `TAP_CELL: Channel<_, TapEntry, 16>`, plus `LAST_RESULT`, `LAST_STEP_COUNT` and `LAST_STATE_IDX`.
  - Rule M2 rung: `ThreadModeRawMutex` on `pico2w` and `nucleo_u545`; `CriticalSectionRawMutex` on all three channels on `esp32s3`.
  - Overflow policy: `startup_tour_task`, `button_task` and the console's expression keys use `send().await`; the console's `fault`, `guard` and named-event commands, and `TAP_CELL` and `LED_CELL`, use `try_send`.
- **Layer 2 (Producers & Workers):** `startup_tour_task` (`6 * 7 =`, then `C`, at boot), `button_task` (a settled press sends `DemoStep`; a 1.5 s hold sends `FaultScenario`), `machine_task` (owns `CalcAlu` and the `HsmRuntime`; maps each `AppEvent` to the chart's event, writes the guards before the step, taps every step of its own loop and picks the LED mode from the state path), `led_worker`, `usb_task` (the two ARM boards) and `console_task`.
- **Layer 1 (BSP):** `cookbook-boards` USB profiles (`pico2w-usb`, `nucleo-usb`, `esp32s3-usb`) via `cookbook_boards::usb`.

## Invariants & Proving Tests

Five host tests in `actors/src/lib.rs`; each is named with what its body asserts.

- `smct_machine_initializes_and_steps`: a fresh calculator runtime rests in a state `STATES` names with no entry action to drain, and the first event of `EVENTS` makes `step_count` one.
- `one_plus_one_then_a_failed_eval`: `1`, `+`, `1` walk to `on.operand2.int2`; with `eval_ok` false and `eval_fail` true, `EQUALS` enters `on.error`.
- `the_regions_start_in_their_default_states`: a fresh parallel runtime rests in `logger.link.offline.sampling.idle` and drains one action, `boot`.
- `one_region_moves_and_leaves_the_other_alone`: `link_up`, `start`, `link_down` and `stop` each move one coordinate and leave the other where it was, each with its transition's action.
- `the_product_is_four_leaves_under_one_state`: `STATES` holds five names, four of them leaves; `EVENTS` and `ACTIONS` hold four and three.

## Break-It Lab

- Send `7/0=` over the USB console (or hold the button for 1.5 s or more) and watch `CalcAlu::eval` set `eval_ok` false and `eval_fail` true, driving the chart into `on.error` until `C` resets it.
- Rename `"key == minus"` to `"minus"` in `machine_task`: `set_guard` returns `Err` and unary negation stops reaching `on.operand1.negated1`.
- Compile a copy of `smc/parallel.smc` with `offline : entry/ note_link;` and the two transition actions removed: `ACTIONS` no longer holds `note_link`, because an entry action on a state inside a region does not reach the product.
- Delete the two `set_guard` lines from `one_plus_one_then_a_failed_eval`: the test fails on `on.ready.result`, since a fresh context starts `eval_ok` true.

## Real vs. Simulated Scope

- Runs the real `smc-statig`-generated `calculator` module on all three boards, with the `CalcAlu` integer evaluator, the button, the LEDs and a USB console (CDC-ACM on the ARM boards, USB-Serial-JTAG on the ESP32-S3).
- `parallel.smc` is compiled and tested on the host only. The calculator's arithmetic lives in each board's `main.rs`, outside the crate the host tests build, so the tests set its verdicts by hand.
- No chart in the repository uses history, choice, `defer`, raised events or a `bind` block; Book 1's Chapter 18 describes them from Appendix C of the book. The specification has one text, at <https://flowsorcery.com/smc-dsl>; `docs/smc-dsl-spec-v3.md` says so.

## Commands

Run from `cookbook-1/chapters/18-smc-dsl/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```

The console prompt is `calc> `. Its commands are `help`, `status`, `states`, `events`, `guard <name> <0|1>`, `fault`, a DSL event name, or an expression such as `12+34=`.
