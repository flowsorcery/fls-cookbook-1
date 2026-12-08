# Chapter 10: A Console for Your Machine

## Problem & Systems Force

Dropping `info!` RTT logs or blocking on `Serial.read()` breaks field diagnostics when no debug probe is attached, and allocating `String` buffers in a CLI fragments SRAM. Serving a zero-heap USB CDC-ACM (or ESP32-S3 USB-Serial-JTAG) command parser as a lossy Layer 2 event producer paired with lock-free `AtomicU8` status and an event tap keeps the machine decoupled and responsive.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch10_usb_console_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch07-handshake.smc` (`Idle`, `initializing::{SyncAt, DisableEcho, CheckSim, Backoff}`, `Ready`, `Failed`), stepped via `step_and_collect()`.
- **Layer 3 (Channels & Rungs):**
  - Channels & atomics: `EVENTS_CELL` (`Channel<_, AppEvent, 16>`), `DRIVER_CMD_CELL` (`Channel<_, DriverCmd, 8>`), `LED_CELL` (`Channel<_, LedCmd, 8>`), `TAP_CELL` (`Channel<_, TapEntry, 8>`), and `CURRENT_STATE: AtomicU8`.
  - Rule M5 rung: `ThreadModeRawMutex` on `pico2w`/`nucleo_u545`; `CriticalSectionRawMutex` on `esp32s3`.
  - Overflow policy: CLI commands and `TAP_CELL` use lossy `try_send`; `button_task` uses lossless `send().await`; `DRIVER_CMD_CELL` and `LED_CELL` take `try_send` from the consumer, which drops a command when the channel is full.
- **Layer 2 (Producers & Workers):** `usb_run_task` (`pico2w`/`nucleo_u545`), `console_task`, `button_task`, `driver_task`, `machine_task`, and `led_worker`.
- **Layer 1 (BSP):** `cookbook-boards` USB profiles (`pico2w-usb`, `nucleo-usb`, `esp32s3-usb`) via `cookbook_boards::usb`.

## Invariants & Proving Tests

- **Lossy CLI backpressure & lock-free `status`:** `console_task` pushes typed `AppEvent::Machine` via `try_send` and reads `CURRENT_STATE: AtomicU8` without locking `machine_task`, while `TAP_CELL` streams `TapEntry` transitions without stalling dispatch.
- **Handshake, retry, & abort semantics:** Proved in `actors/src/lib.rs` by:
  - `happy_handshake_reaches_ready_with_ordered_actions`
  - `retry_budget_backoff_while_attempts_stay_below_three`
  - `retry_exhaustion_at_attempts_3_enters_failed_from_any_child`
  - `abort_preempts_all_initializing_children_and_ready`
  - `the_button_needs_no_one_to_read_the_state`
  - `unhandled_events_are_noops_with_zero_actions`

## Break-It Lab

- Replace the `try_send` on `EVENTS_CELL` in `console_task` with `send(...).await` while halting `machine_task`: flooding commands from the serial terminal freezes the USB CDC read/echo loop too.
- Type `start` then `timeout` three times over the serial console and verify `[tap]` lines stream `timeout -> initializing.Backoff` twice and then `timeout -> Failed`, while `status` reflects the live `AtomicU8` state code.

## Real vs. Simulated Scope

- Runs real USB CDC-ACM (`embassy-usb` on `pico2w` and `nucleo_u545` HSI48) and `UsbSerialJtag` (`esp32s3`).
- `driver_task` stands in for the modem: it logs each command the chart sends and leaves `step_ok` and `timeout` to the console, so you can exercise `start`, `step_ok`/`ok`, `timeout`, `abort`, `uptime`, and `reboot` without external hardware. The backoff is the chart's own one-second `after` wait, kept by `Wait` in the consumer task.

## Commands

Run from `cookbook-1/chapters/10-usb-console/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
