# Chapter 7: Time: Waiting Properly

## Problem & Systems Force

A handshake that awaits its reply inside a handler cannot be aborted until the reply or the timeout arrives, and a retry count kept in each step drifts apart. The compiled chart puts every retryable step under one superstate that owns the budget and catches the timeout for all of them; the backoff is a state whose wait the chart declares itself; and the producers keep the waiting.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** The compiled chart `smc/ch07-handshake.smc` (`Idle`, `Failed`, `Ready`; `initializing::{SyncAt, DisableEcho, CheckSim, Backoff}`). `actors/build.rs` stages the committed `ch07-handshake.smct` as `machine.rs`, and the board crates step it through `HsmRuntime`. The hand-written `statig` handshake is kept in `handwritten/` for Book 1 Appendix E.
- **Layer 3 (Channels & Rungs):** `EVENTS: Channel<_, AppEvent, 16>` and `MODEM_CMD: Channel<_, ModemCmd, 4>`:
  - `ThreadModeRawMutex` on `pico2w` and `nucleo_u545`; `CriticalSectionRawMutex` on `esp32s3`.
  - Overflow policy: lossless `send().await` for a press and for the modem's outcomes; lossy `try_send` for a heartbeat and for a command to an idle modem.
- **Layer 2 (Producers & Workers):** `button_producer` (a 20 ms quiet window, restarted on any edge), `heartbeat_producer` (one beat a second), `modem_task` (races each reply against 2 s), and `handshake_task` (the consumer).
- **Layer 1 (BSP):** `cookbook-boards` (`Board::init`). No pin is named outside `boards/`.

## Invariants & Proving Tests

- **The budget belongs to the family:** `timeouts_retry_twice_then_fail` in `actors`. Entering `initializing` emits `reset_attempts`, each `send_at` is one attempt, and the third timeout ends in `Failed`.
- **The wait is the chart's:** `the_wait_is_measured_from_entry_not_from_the_last_event` and `a_late_after_outside_backoff_changes_nothing`.
- **The button works everywhere without reading the state:** `the_button_aborts_from_any_step_and_restarts_from_failed` and `abort_works_like_the_button`.
- **Seam names:** `actions_guards_and_slots_name_the_seam` pins the six actions, the two guards and the `attempts` slot.
- **The hand-written twin:** four tests in `handwritten`, among them `three_timeouts_fail_and_a_press_restarts_in_the_other_mood`.

## Break-It Lab

- In `handshake_task`, stop calling `rt.set_slot("attempts", attempts)`. The guards then read a slot nobody sets, and `Failed` is never reached.
- Replace the two calls to `wait.follow` with a fresh `Timer::after` on every event. The one-second heartbeat then restarts the one-second backoff after every beat, and the retry is postponed again and again.
- Lower the `2 s` in `modem_task` below `50 ms`: `AT` and `ATE0` time out too, and the handshake fails at its first step, in about a quarter of the time.

## Real vs. Simulated Scope

- Runs on real Embassy timers, the quiet-window button debounce and LED GPIO on all three boards (`GP15`/`GP14`, `PA5`/`PC13`, `GPIO4`/`GPIO0`). A press starts the handshake from `Idle`; nothing starts by itself.
- `modem_task` stands in for a modem: `respond` answers each command in 50 ms and never answers `CPIN?` during the first handshake, so its three attempts each time out, two backoffs show, and it ends in `Failed`. The handshake a press starts next is answered, so `Ready` shows too.

## Commands

Run from `cookbook-1/chapters/07-waiting/`:

```bash
(cd actors && cargo test)
(cd handwritten && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
