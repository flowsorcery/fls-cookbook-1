# Chapter 17: Observe and Measure

## Problem & Systems Force

Guessing worst-case execution time (WCET) or queue capacity without instrumentation hides priority inversions and silent `try_send` drops until a device stalls in the field. Adding RAII `PinScope` GPIO pulses per job (`d0_isr` on the button's raw edges, `d1_fast` on each 10 ms post, `d2_machine` on each dispatch of `machine_task`, `d3_telemetry` on the five-second report), queue high-water marks, `EVENTS_DROPPED`, and a 20 ms `STARVE_MODE` fault toggle exposes exact latency budgets without heap allocation.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch17_profiling_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch16-ota-trialboot.smc` (`trial_boot::{bring_up}`, `failed`, `running`, `updating`), stepped via `step_and_collect()`. It is Chapter 16's chart under load: `machine_task` drives it with a fixed script, one chart event a second, whatever the state.
- **Layer 3 (Channels & Rungs):**
  - Channels & atomics: `EVENTS_CELL: Channel<CriticalSectionRawMutex, AppEvent, 32>` (`QUEUE_CAP = 32`; Rule M3/M5 crossed by `fast_producer_task` on `InterruptExecutor` via lossy `try_send`), `LED_CELL: Channel<_, LedCmd, 8>` (`ThreadModeRawMutex` on ARM, `CriticalSectionRawMutex` on `esp32s3`), plus lock-free atomics `EVENTS_DROPPED`, `QUEUE_HIGH_WATER`, `WCET_US`, `DISPATCH_COUNT`, `STARVE_MODE`, and `STATE_CODE`.
  - Overflow policy: `post()` uses `try_send` and increments `EVENTS_DROPPED` on full queue so `InterruptExecutor` never blocks.
- **Layer 2 (Producers & Workers):** `fast_producer_task` (`SWI_IRQ_0 @ P1` / `TIM7 @ P5` / `FROM_CPU_INTR1 @ Priority2`), `button_task` (a settled press posts `ToggleStarve`, which flips `STARVE_MODE`), `machine_task` (the script: `trial_ok`, `ota_begin`, `ota_abort`, `ota_begin`, `ota_done`; it drops the chart's actions, as it has no hardware to command), `led_worker`, `usb_task` (ARM), and `console_task`.
- **Layer 1 (BSP):** `cookbook-boards` trace profiles (`pico2w-trace`, `nucleo-trace`, `esp32s3-trace`) via `cookbook_boards::trace`.

## Invariants & Proving Tests

- **Non-blocking `PinScope` telemetry:** `d1_fast` wraps the fast producer's post on each 10 ms tick, `d2_machine` wraps each dispatch of `machine_task` from the queue-depth read to the counters' update, the 20 ms stall included, and `EVENTS_DROPPED` / `QUEUE_HIGH_WATER` record overflow instead of stalling `InterruptExecutor`.
- **Pure Layer 4 transition bounds:** Proved in `actors/src/lib.rs` by:
  - `actions_events_and_guards_name_the_seam`
  - `a_passed_trial_commits_the_image`
  - `a_failed_trial_refuses_the_watchdog_and_no_event_leaves_it`
  - `a_press_aborts_a_trial_in_progress`
  - `an_image_is_staged_only_on_a_charger`
  - `an_update_is_abandoned_or_swapped_on_proof`

## Break-It Lab

- Short-press the button (or run `starve` on the USB console) to enable `STARVE_MODE`, injecting a 20 ms stall inside `machine_task`: `WCET_US` jumps past 20 ms (`20_000` µs), `QUEUE_HIGH_WATER` climbs toward `32`, and `EVENTS_DROPPED` increments while `d1_fast` keeps pulsing every 10 ms.
- Run `cargo size --release` (`opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`) and compare `.text`/`.rodata` against dev builds.

## Real vs. Simulated Scope

- Runs real `InterruptExecutor` preemption, RAII `PinScope` hardware GPIO waveforms, USB CDC-ACM / USB-Serial-JTAG console telemetry, and `Instant` microsecond WCET measurements on all three boards.
- The 20 ms stall sits in `machine_task`, before the chart is stepped; it is an intentional synthetic stress toggle (`STARVE_MODE`).

## Commands

Run from `cookbook-1/chapters/17-profiling/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
