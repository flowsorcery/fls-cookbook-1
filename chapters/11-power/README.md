# Chapter 11: Low Power Is a State

## Problem & Systems Force

Polling a battery divider once without averaging or hysteresis trips false brownout shutdowns on load spikes, while shutting down peripherals inline from an ADC task leaves radios half-active or misses `Publishing -> LowPower` races. Debouncing 12-bit ADC readings in Layer 2 and modeling `LowPower` as a state in `ch11-low-power.smc` guarantees ordered teardown (`shut_down_radios`) from any active substate.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch11_power_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch11-low-power.smc` (`operational_mode::{Sensing, Publishing}`, `LowPower`), stepped via `step_and_collect()`.
- **Layer 3 (Channels & Rungs):**
  - Channels & atomics: `EVENTS_CELL` (`Channel<_, AppEvent, 16>`), `SAMPLER_CELL` (`Channel<_, SamplerCmd, 8>`), `PUBLISH_CELL` (`Channel<_, PublishCmd, 8>`), `LED_CELL` (`Channel<_, LedCmd, 8>`), and `BATTERY_MV: AtomicU16`.
  - Rule M5 rung: `ThreadModeRawMutex` on `pico2w`/`nucleo_u545`; `CriticalSectionRawMutex` on `esp32s3`.
  - Overflow policy: `button_task` uses `send().await` for `BatteryLow`/`ButtonShort`; `sampler_task` and `publisher_task` use `try_send`.
- **Layer 2 (Producers & Workers):** `battery_task` (4-sample average + 3-strike debounce), `button_task` (1.5 s hold -> `BatteryLow`, short press -> `ButtonShort`, which the chart takes into and out of `LowPower`), `sampler_task`, `publisher_task`, `machine_task`, and `led_worker`.
- **Layer 1 (BSP):** `cookbook-boards` `power` profile (`features = ["pico2w", "power"]`, `["nucleo_u545", "power"]`, `["esp32s3", "power"]`) via `cookbook_boards::power` (`quiesce_for_sleep` / `wake_from_sleep`).

## Invariants & Proving Tests

- **Ordered teardown from any child:** `battery_low_preempts_both_sensing_and_publishing` in `actors/src/lib.rs` proves `BatteryLow` transitions both `Sensing` and `Publishing` to `LowPower` with `["shut_down_radios"]`.
- **Recovery & sleep silence:** Proved in `actors/src/lib.rs` by:
  - `boot_enters_sensing_and_cycles_publishing_roundtrip`
  - `charger_attached_recovers_low_power_to_sensing`
  - `low_power_ignores_sampling_and_publish_events`
- **The press is the chart's:** `a_press_enters_low_power_and_a_press_leaves_it` proves that one `button_short` tears the device down from either active state and that a second one starts the sampler again. The consumer forwards the press and never reads the state to choose what it means.
- **Seam names:** `actions_and_events_name_the_seam` pins the three actions and the five events.

## Break-It Lab

- Remove the 3-strike debounce in `battery_task`: one sample below `EMPTY_MV` then reports `BatteryLow` at once, and a floating battery pin on a bare dev board does it on boot.
- Hold the board button for `>= 1.5 s` to inject `BatteryLow`, confirm `sampler_task` powers down (`SetPower(false)`) and `led_worker` goes `Off`, then press again: the chart takes `button_short` out of `LowPower` and `Sensing` returns.

## Real vs. Simulated Scope

- Runs real 12-bit/calibrated `ADC` battery-divider reads and BSP light-sleep hooks (`quiesce_for_sleep`) on all three boards.
- `publisher_task` simulates a 250 ms radio publish window rather than opening a WiFi socket.

## Commands

Run from `cookbook-1/chapters/11-power/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
