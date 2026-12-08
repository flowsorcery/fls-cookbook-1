# Chapter 2: Embedded Systems and Microcontrollers, Gently

## Problem & Systems Force

Polling a GPIO pin in a tight `loop {}` burns 100% CPU, couples input sampling to every other branch in `main`, and drops edges whenever another operation blocks. This chapter builds that naive polled baseline intentionally so you can measure why Embassy's cooperative async scheduler is needed in Chapter 03.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** None. The un-async `if button.is_low()` branch in `polled_button` mirrors button level directly onto the LED, and Recipe 2.1's `blocking_blink` is a plain delay loop.
- **Layer 3 (Channels & Rungs):** None; a single `loop {}` owns both `Output` and `Input` handles with no cross-task communication.
- **Layer 2 (Producers & Workers):** Single `main` task running a tight synchronous poll with zero `.await` points inside the loop.
- **Layer 1 (BSP):** Intentionally inlined minimal HAL setup (`embassy_rp::init`, `embassy_stm32::init`, `esp_hal::init` + `esp_rtos::start`) before Chapter 08 introduces `cookbook-boards` and `.smc`.

## Invariants & Proving Tests

- **Immediate level tracking:** Holding the active-low button drives the LED high, and releasing it drives the LED low:
  - `pico2w`: `PIN_14` (`GP14` pull-up) drives `PIN_15` (`GP15`).
  - `nucleo_u545`: onboard `PC13` (`B1` pull-up) drives `PA5` (`LD2`).
  - `esp32s3`: onboard `GPIO0` (`BOOT` pull-up) drives `GPIO4`.
- **Zero yield baseline:** Because `loop {}` never awaits an edge or timer, no peer task spawned on the same executor could run until `main` yields.
- **Verification scope:** Chapter 02 has no `actors/` host test crate; compile-check all three boards and verify LED tracking on hardware.
- **Recipe switch:** `const RECIPE` in `main.rs` selects Recipe 2.1 (`1`) or Recipe 2.2 (`2`, the default) at compile time. Book 1 prints both functions.

## Break-It Lab

- Add a 500 ms `embassy_time::block_for` blink inside the `loop {}` of `polled_button`, alongside `if button.is_low()`, and tap the button briefly: short presses between polls vanish, demonstrating the lost-edge failure mode of superloop polling.
- Spawn a second task that logs a 1 s heartbeat: it never runs while the synchronous `loop {}` starves the executor.

## Real vs. Simulated Scope

- Runs 100% on real GPIO inputs and outputs across `pico2w`, `nucleo_u545`, and `esp32s3` with no simulated hardware.
- `pico2w` requires an external LED (`GP15`) and tactile button (`GP14`); `esp32s3` requires an external LED (`GPIO4`) paired with onboard `BOOT` (`GPIO0`).

## Commands

Run from `cookbook-1/chapters/02-gentle/`:

```bash
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
