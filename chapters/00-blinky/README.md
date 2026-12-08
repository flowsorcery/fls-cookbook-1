# Chapter 00: Blinky

## Problem & Systems Force

Before layering async tasks, channels, or state machines onto a microcontroller, you need a verified toolchain, probe connection, and clock configuration on real silicon. Skipping a minimal baseline blink makes it harder to separate wiring, debugger, and startup faults from concurrency bugs later in the book.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** None yet; the single `main` loop embeds the 500 ms on / 500 ms off policy directly.
- **Layer 3 (Channels & Rungs):** None; single-task ownership of the LED `Output` handle requires no channels or mutexes.
- **Layer 2 (Producers & Workers):** Single `#[embassy_executor::main]` (`pico2w`, `nucleo_u545`) or `#[esp_rtos::main]` (`esp32s3`) async task driving `Timer::after(Duration::from_millis(500)).await`.
- **Layer 1 (BSP):** Intentionally inlined minimal HAL setup (`embassy_rp::init`, `embassy_stm32::init`, `esp_hal::init` + `esp_rtos::start`) before Chapter 08 introduces `cookbook-boards` and `.smc`.

## Invariants & Proving Tests

- **Sleep-between-toggles:** `Timer::after` yields to the Embassy time driver so the CPU rests between 500 ms transitions instead of spinning in a busy loop.
- **Board LED mapping:**
  - `pico2w`: external LED + 330R resistor on `PIN_15` (`GP15`), because the Pico 2 W onboard LED hangs off CYW43.
  - `nucleo_u545`: onboard user LED LD2 on `PA5`.
  - `esp32s3`: external LED + 330R resistor on `GPIO4`.
- **Verification scope:** Chapter 00 has no `actors/` host test crate; correctness is proved by cross-compiling each board target and observing the 1 Hz blink and `defmt` log on hardware.

## Break-It Lab

- Replace `Timer::after(Duration::from_millis(500)).await` with `embassy_time::block_for(Duration::from_millis(500))` and flash: the LED still blinks at 1 Hz, while CPU sleep stops completely—previewing why Chapter 03 replaces blocking waits with async tasks.
- Disconnect the external 330R LED wire on `pico2w`/`esp32s3` and observe RTT or `esp-println` logs: `defmt` still logs `"led on"` / `"led off"` independently of the electrical load.

## Real vs. Simulated Scope

- Runs 100% on real target hardware (`pico2w`, `nucleo_u545`, `esp32s3`) with zero simulated stubs.
- `pico2w` and `esp32s3` require an external LED + 330R resistor (`GP15` / `GPIO4`), while `nucleo_u545` drives onboard `PA5`.

## Commands

Run from `cookbook-1/chapters/00-blinky/`:

```bash
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
