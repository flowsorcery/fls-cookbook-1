# Chapter 15: Isolation: Two Cores

## Problem & Systems Force

Sharing mutable state directly across two CPU cores causes data races and memory-ordering bugs, while designing firmware around raw core-1 spinlocks breaks portability to single-core MCUs. Isolating Core 1 behind `Channel<CriticalSectionRawMutex, _, 32>` and initializing per-core `InterruptExecutor`s inside Core 1's own closure scales cleanly across dual-core `pico2w`/`esp32s3` and collapses onto one `InterruptExecutor` on single-core `nucleo_u545`.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch15_multicore_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch11-low-power.smc` (`operational_mode::{Sensing, Publishing}`, `LowPower`), stepped via `step_and_collect()`.
- **Layer 3 (Channels & Rungs):**
  - Channels: `EVENTS_CELL` (`Channel<CriticalSectionRawMutex, AppEvent, 32>`) and `CORE1_CMD_CELL`/`DOMAIN1_CMD_CELL` (`Channel<CriticalSectionRawMutex, _, 8>`) per Rule M4/M5 (RP2350 spinlocks, ESP32-S3 cross-CPU critical section, STM32 `TIM7 @ P5` critical section); `LED_CELL` uses `ThreadModeRawMutex` on ARM and `CriticalSectionRawMutex` on `esp32s3`.
  - Overflow policy: 10 ms samples use lossy `try_send` (`DROPPED_SAMPLES` counter); `button_task` uses `send().await`.
- **Layer 2 (Producers & Workers):** `core1_fast_sampler` (`SWI_IRQ_1 @ P1` on `pico2w`, `FROM_CPU_INTR2 @ Priority2` on `esp32s3`; `domain1_sampler` on `TIM7 @ P5` for `nucleo_u545`), `core1_heartbeat` (700 ms) vs. `core0_heartbeat` (1000 ms), `button_task`, `publisher_task`, `machine_task` (Core 0 / Domain 0), and `led_worker`.
- **Layer 1 (BSP):** `cookbook-boards` `multicore` profile (`features = ["pico2w", "multicore"]`, `["nucleo_u545", "multicore"]`, `["esp32s3", "multicore"]`) via `cookbook_boards::multicore` (`pin_send` + `pin_hop`).

## Invariants & Proving Tests

- **Per-core NVIC / CPU partitioning:** Core 1 starts its own `InterruptExecutor` inside `spawn_core1` / `start_second_core` so `SWI_IRQ_1` / `FROM_CPU_INTR2` never fires on Core 0.
- **Cross-core burst tolerance & power policy:** Proved in `actors/src/lib.rs` by:
  - `rapid_cross_core_sample_burst_during_publishing_is_ignored`
  - `boot_enters_sensing_and_cycles_publishing_roundtrip`
  - `battery_low_preempts_both_sensing_and_publishing`
  - `charger_attached_recovers_low_power_to_sensing`
  - `low_power_ignores_sampling_and_publish_events`

- **The press is the chart's:** `a_press_enters_low_power_and_a_press_leaves_it` proves that one `button_short` enters `LowPower` and a second one leaves it. The consumer forwards the press and never reads the state to choose what an event means.

## Break-It Lab

- Downgrade `EVENTS_CELL` from `CriticalSectionRawMutex` to `ThreadModeRawMutex` on `pico2w` (`!Sync` across cores) or configure `SWI_IRQ_1` before `spawn_core1`: the interrupt is enabled in Core 0's NVIC bank, so the fast sampler is served from Core 0 and no log line says so.
- Press the button to toggle `LowPower`: the press is forwarded as `button_short`, the chart tears down, and `CORE1_PAUSED` / `DOMAIN1_PAUSED` pauses the 10 ms sampler (`shut_down_radios`); pressing again resumes the `700 ms` / `1000 ms` beats.

## Real vs. Simulated Scope

- Runs real dual-core execution on `pico2w` (Core 0 + Core 1) and `esp32s3` (PRO + APP), real `TIM7` preemptive Domain 1 on single-core `nucleo_u545`, and real `pin_send`/`pin_hop` GPIO logic-analyzer probes.
- `publisher_task` simulates a 400 ms radio roundtrip.

## Commands

Run from `cookbook-1/chapters/15-multicore/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
