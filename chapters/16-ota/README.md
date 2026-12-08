# Chapter 16: A Device That Updates Itself: OTA with Trial Boot

## Problem & Systems Force

Writing an unverified image straight to active flash or calling `mark_booted()` inside `main()` before self-tests pass bricks devices permanently when a bad build hangs mid-init. Pairing A/B flash slots (`embassy-boot-rp` / `embassy-boot-stm32` / `esp-bootloader-esp-idf` `OtaUpdater`) with `ch16-ota-trialboot.smc` commits `mark_booted` only on `trial_ok` and withholds WDT feeding in `failed` so the bootloader rolls back automatically. The same chart gates staging on a charger and the swap on a signed proof.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch16_ota_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch16-ota-trialboot.smc` (`trial_boot::{bring_up}`, `failed`, `running`, `updating`), stepped via `step_and_collect()`. The chart has one guard, `charger_attached`, which `machine_task` writes from the console's switch before every step.
- **Layer 3 (Channels & Rungs):**
  - Channels & atomics: `EVENTS_CELL` (`Channel<_, AppEvent, 16>`), `WORKER_CELL` (`Channel<_, WorkerCmd, 8>`), `LED_CELL` (`Channel<_, LedCmd, 8>`), `TAP_CELL` (`Channel<_, TapEntry, 8>`), plus `CHARGER_ATTACHED`, `TRIAL_CONFIRMED`, `ROLLBACK_REFUSAL`, `STAGED_BYTES`, and `MACHINE_STATE_CODE`.
  - Rule M5 rung: `ThreadModeRawMutex` on `pico2w`/`nucleo_u545`; `CriticalSectionRawMutex` on `esp32s3`.
  - Overflow policy: `button_task` uses `send().await`; worker, tap, and console producers use `try_send`.
- **Layer 2 (Producers & Workers):** `bringup_worker` (the self-test, `250 ms` a step), `button_task` (a short press is `button_short`, which the chart takes in `trial_boot`; a 1.5 s hold is `boot_fail`), `machine_task`, `led_worker`, `usb_task`/`console_task` (`stage`, `abort`, `verify`, `fail`; plus `w61_ota_task` on `nucleo_u545 --features wifi`).
- **Layer 1 (BSP):** `cookbook-boards` OTA profiles (`pico2w-ota`, `nucleo-ota` + optional `nucleo-wifi`, `esp32s3-ota`) via `cookbook_boards::ota`.

## Invariants & Proving Tests

- **Commit earned only by a passed trial:** `a_passed_trial_commits_the_image` in `actors/src/lib.rs` proves `trial_ok` emits `["mark_booted"]` and nothing in `running` commits again.
- **Failure refuses the watchdog:** `a_failed_trial_refuses_the_watchdog_and_no_event_leaves_it` proves `boot_fail` emits `refuse_wdt` and that no event leaves `failed`: the watchdog resets the board, and the bootloader rolls back. `a_press_aborts_a_trial_in_progress` proves a press in `trial_boot` does the same.
- **The charger gate and the swap:** `an_image_is_staged_only_on_a_charger` proves `ota_begin` enters `updating` and emits `begin_staging` only when the `charger_attached` guard is set; `an_update_is_abandoned_or_swapped_on_proof` proves `ota_abort` returns to `running` and `ota_done` emits `verify_and_swap` and ends on trial.
- **Seam names:** `actions_events_and_guards_name_the_seam` pins the five actions, the six events and the one guard.

## Break-It Lab

- Press the button during the 500 ms self-test, or type `fail`: `machine_task` enters `failed`, `refuse_wdt` latches `ROLLBACK_REFUSAL`, and the watchdog feed stops until the board resets.
- Type `charger off`, then `stage`: the chart ignores `ota_begin`, and nothing is written to DFU. Type `charger on` and `stage` again, then `verify`: the zeroed bench signature is rejected, the current image stays, and it runs its self-test once more.
- In `machine_task`, stop writing the `charger_attached` guard. The guard keeps its boot-time value, and `charger off` no longer stops a staging.

## Real vs. Simulated Scope

- Runs the firmware updater over `STATE` and `DFU` (`BlockingFirmwareUpdater` on `pico2w` and `nucleo_u545`, `OtaUpdater` on `esp32s3`), hardware watchdogs, and USB CDC-ACM / USB-Serial-JTAG console (`w61_ota_task` on `nucleo_u545 --features wifi`).
- No bootloader ships: each application is linked over the whole flash by its board's default memory layout, so on a board a failed trial resets into the same image, and no partition table ships for `esp32s3`. The swap and the rollback are the pattern's other half.
- `bringup_worker` simulates the self-test steps, and `stage_synthetic_image` writes a deterministic test pattern into DFU flash with a zeroed `[0u8; 64]` signature placeholder for `verify_and_mark_updated`.

## Commands

Run from `cookbook-1/chapters/16-ota/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd nucleo_u545 && cargo check --features wifi)
(cd esp32s3 && cargo +esp check)
```
