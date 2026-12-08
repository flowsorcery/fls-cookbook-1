# Chapter 14: Supervision: Watchdogs and Priority Tiers

## Problem & Systems Force

Feeding a hardware watchdog inside a 10 ms timer or interrupt executor lets a wedged thread-mode state machine keep petting the timer forever, while running fast sampling on the thread executor risks deadline misses under slow workers. Pairing a hardware 8 s watchdog (`Watchdog` / `IWDG` / `TIMG0` MWDT) with Rule W1 forward-progress feeding and an `InterruptExecutor` tier isolates fast sampling and guarantees reboot on policy stalls.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch14_watchdogs_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch11-low-power.smc` (`operational_mode::{Sensing, Publishing}`, `LowPower`), stepped via `step_and_collect()`.
- **Layer 3 (Channels & Rungs):**
  - Channels & signals: `EVENTS_CELL: Channel<CriticalSectionRawMutex, AppEvent, 32>` (Rule M3/M5: crossed by `fast_sampler` on `InterruptExecutor`), `PUBLISH_GO: Signal<_, ()>`, `LED_CELL: Channel<_, LedCmd, 8>` (`ThreadModeRawMutex` on ARM, `CriticalSectionRawMutex` on `esp32s3`), plus `SAMPLER_ACTIVE`, `SABOTAGE`, and `DROPPED_SAMPLES`.
  - Overflow policy: `fast_sampler` uses lossy `try_send`; `button_task` and `publisher_task` use lossless `send().await`.
- **Layer 2 (Producers & Workers):** `fast_sampler` (`SWI_IRQ_0 @ P1` on `pico2w`, `TIM7 @ P5` on `nucleo_u545`, `FROM_CPU_INTR1 @ Priority2` on `esp32s3`), `button_task`, `publisher_task`, `machine_task`, and `led_worker`.
- **Layer 1 (BSP):** `cookbook-boards` `wdt` profile (`features = ["pico2w", "wdt"]`, `["nucleo_u545", "wdt"]`, `["esp32s3", "wdt"]`) via `cookbook_boards::wdt`.

## Invariants & Proving Tests

- **Rule W1 forward-progress WDT feeding:** `machine_task` feeds `wdt.feed(bsp::WDT_WINDOW)` only when `step_and_collect` changes `leaf_state` or emits actions (`n > 0`) and `!SABOTAGE`. The consumer reads the leaf twice: `snap.leaf_state != last_leaf` is the progress measure, and the keepalive arm is keyed on `LowPower`, because only the chart knows that its quiet is intended and STM32U545 `IWDG` cannot pause once started. The fast tier's reports reach the chart whatever the state; the chart ignores them outside `Sensing`.
- **No-progress guard & roundtrip:** Proved in `actors/src/lib.rs` by:
  - `ignored_published_in_sensing_produces_no_progress` (out-of-phase `Published` yields `n == 0` and zero state change, never feeding WDT)
  - `boot_enters_sensing_and_cycles_publishing_roundtrip`
  - `battery_low_preempts_both_sensing_and_publishing`
  - `charger_attached_recovers_low_power_to_sensing`
  - `low_power_ignores_sampling_and_publish_events`

- **The press is the chart's:** `a_press_enters_low_power_and_a_press_leaves_it` proves that one `button_short` enters `LowPower` and a second one leaves it. The consumer forwards the press and never reads the state to choose what an event means.

## Break-It Lab

- A short press is forwarded as `button_short` and the chart enters `LowPower`; a second one leaves it.
- Hold the physical button for `>= 1.5 s` to latch `SABOTAGE`: `machine_task` stops feeding WDT and within `8 s` the chip resets and logs `reset_reason` + `scratch0` forensics at boot.
- Move `wdt.feed(...)` onto the `AppEvent::FastSample` match arm instead of `progressed`: stalling `publisher_task` no longer triggers a watchdog reset because the 10 ms `InterruptExecutor` keeps petting hardware.

## Real vs. Simulated Scope

- Runs real hardware watchdogs (`WDT_WINDOW = 8 s`), boot reset-cause forensics (`scratch0` / `RCC.csr()` / `.noinit`), and `InterruptExecutor` preemption on all three boards.
- `publisher_task` simulates a 400 ms network publish roundtrip.

## Commands

Run from `cookbook-1/chapters/14-watchdogs/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
