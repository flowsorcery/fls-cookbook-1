# Chapter 3: Tasks That Wait: Embassy as Your Producer Layer

## Problem & Systems Force

Running a 500 ms blink, an instant button counter, and a 1 s uptime logger inside one synchronous loop forces awkward modulo counters or missed button edges. Splitting each hardware concern into an independent `#[embassy_executor::task]` lets the executor sleep between interrupts and wake only the task whose `.await` completed.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** None; each task executes fixed periodic or edge-triggered behavior without a central state machine.
- **Layer 3 (Channels & Rungs):** None; `led`, `button`, and the uptime counter have disjoint ownership across three tasks.
- **Layer 2 (Producers & Workers):** Three concurrent tasks scheduled cooperatively on the single thread-mode executor:
  - `blink`: toggles LED every 500 ms via `Timer::after`.
  - `watch_button`: awaits `wait_for_any_edge().await` and increments `presses`.
  - `report`: logs `uptime` every 1 s via `Ticker::every`.
- **Layer 1 (BSP):** Intentionally inlined minimal HAL setup (`embassy_rp::init`, `embassy_stm32::init` with `EXTI13` IRQ binding, `esp_hal::init` + `esp_rtos::start`) before Chapter 08 introduces `cookbook-boards` and `.smc`.

## Invariants & Proving Tests

- **Non-blocking concurrency:** `blink`, `watch_button`, and `report` yield at `.await` points so none starves the others.
- **Interrupt-driven wake:** `watch_button` suspends until a hardware GPIO edge fires (`PIN_14`, `PC13`/`EXTI13`, `GPIO0`), avoiding busy-loop polling.
- **Verification scope:** Chapter 03 has no `actors/` host test crate; compile-check all three boards and verify interleaved RTT/serial logs alongside steady blinking.

## Break-It Lab

- Replace `Timer::after(Duration::from_millis(500)).await` inside `blink` with `embassy_time::block_for(Duration::from_millis(500))`: both `watch_button` and `report` freeze immediately, proving that blocking inside one async task starves the entire cooperative executor.
- Press the physical button rapidly and inspect `presses`: without software debounce, mechanical contact bounce increments `presses` multiple times per press, motivating Chapter 04's 20 ms quiet check.

## Real vs. Simulated Scope

- Runs 100% on real timers, GPIO interrupts, and LEDs across `pico2w`, `nucleo_u545`, and `esp32s3` with zero simulated components.

## Commands

Run from `cookbook-1/chapters/03-async-basics/`:

```bash
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
