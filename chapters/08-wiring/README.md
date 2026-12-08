# Chapter 8: Systems of Machines: Decomposition and Communication

## Problem & Systems Force

Once firmware grows past one task, embedding pin numbers, raw-mutex guesses, or inline driver awaits inside state machine handlers binds pure policy to specific silicon and blocks concurrent events. Extracting policy into a host-testable `actors/` crate (`smc/ch07-handshake.smc` -> `.smct`), isolating hardware in `cookbook-boards`, and communicating strictly over typed `Sender`/`Receiver` handles decouples policy from both I/O and target silicon.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch08_wiring_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch07-handshake.smc` (`Idle`, `Initializing::{SyncAt, DisableEcho, CheckSim, Backoff}`, `Ready`, `Failed`), stepped losslessly via `step_and_collect()`.
- **Layer 3 (Channels & Rungs):**
  - Channels: `EVENTS_CELL` (`Channel<_, AppEvent, 16>`), `DRIVER_CMD_CELL` (`Channel<_, DriverCmd, 8>`), and `LED_CMD_CELL` (`Channel<_, LedCmd, 8>`).
  - Rule M5 rung: `ThreadModeRawMutex` on `pico2w`/`nucleo_u545` (single thread-mode executor); `CriticalSectionRawMutex` on `esp32s3` (`esp_rtos`).
  - Overflow policy: `EVENTS` uses lossless `send().await` for `Start`/`ButtonPressed`/`StepOk`/`Timeout` and lossy `try_send` for `Heartbeat`; command/LED channels use `try_send`.
- **Layer 2 (Producers & Workers):** `button_task`, `heartbeat_task`, `kickoff_task`, `driver_task`, `machine_task`, and `led_worker`.
- **Layer 1 (BSP):** `cookbook-boards` base profiles (`features = ["pico2w"]`, `["nucleo_u545"]`, `["esp32s3"]`) via `Board::init(spawner)`.

## Invariants & Proving Tests

- **BSP boundary & pure Layer 4:** Zero pin names live outside `cookbook-1/boards/`; `ch08_wiring-actors` compiles `#![cfg_attr(not(test), no_std)]` on host.
- **Ordered handshake & retry budget:** Proved in `actors/src/lib.rs` by:
  - `happy_handshake_reaches_ready_with_ordered_actions`
  - `retry_budget_backoff_while_attempts_stay_below_three`
  - `retry_exhaustion_at_attempts_3_enters_failed_from_any_child`
- **Preemption & noop safety:** Proved in `actors/src/lib.rs` by `abort_preempts_all_initializing_children_and_ready`, `the_button_needs_no_one_to_read_the_state`, and `unhandled_events_are_noops_with_zero_actions`.

## Break-It Lab

- Replace `EVENTS` backpressure on `StepOk`/`Timeout` with `try_send` while shrinking `EVENTS_CELL` capacity from `16` to `1`: bursting `Heartbeat` fills the queue and drops driver completion events, wedging `Initializing`.
- Break `set_slot("attempts", ...)` in `machine_task` and verify the `attempts < 3` guard fails to transition to `Failed` on the third timeout.

## Real vs. Simulated Scope

- Runs real `Board::init`, GPIO button debounce (`BUTTON_DEBOUNCE`), LED patterns, and Embassy timers on all three boards.
- `driver_task` simulates AT/modem command replies (`40 ms`, and a hang on `SendCpin` for the first handshake and every fourth after it, which the `750 ms` timeout catches) instead of talking to an external UART modem. The backoff is the chart's own one-second `after` wait, kept by `Wait` in the consumer task.

## Commands

Run from `cookbook-1/chapters/08-wiring/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
