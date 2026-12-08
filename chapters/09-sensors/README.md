# Chapter 9: Producers That Tell the Truth: Sensors on I2C and SPI

## Problem & Systems Force

A missing or wedged I2C/SPI peripheral can hang an async bus call indefinitely or corrupt transactions when two SPI devices share one bus at different clock speeds and modes. Wrapping I2C transfers in `with_timeout`, sharing SPI via `SpiDeviceWithConfig`, and translating bus timeouts into `Timeout`/`SampleError` events lets a pure HSM enforce bounded retries, hysteresis, and `SensorFault` recovery. The producer owns how to observe; the chart owns what a reading means.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch09_sensors_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch09-sensors.smc` (`Idle`, `Initializing::{Probing, Calibrating, Configuring, Backoff}`, `Active::{Sensing, Overtemp}`, `SensorFault`), stepped via `step_and_collect()`. Entering `Initializing` emits `reset_attempts` and entering `Active` emits `reset_faults`: the chart says when each count starts over.
- **Layer 3 (Channels & Rungs):**
  - Channels: `CMD_CELL` (`Channel<_, SensorCmd, 8>`) and `LED_CELL` (`Channel<_, LedCmd, 8>`), fed by `EVENTS_CELL` (`Channel<_, AppEvent, 16>`).
  - Rule M5 rung: `ThreadModeRawMutex` on `pico2w`/`nucleo_u545`; `CriticalSectionRawMutex` on `esp32s3`.
  - Overflow policy: lifecycle events (`Start`/`StepOk`/`Timeout`/`TimerElapsed`/`ButtonPressed`) use `send().await`; periodic `Sample(i32)`/`SampleError` use lossy `try_send`.
- **Layer 2 (Producers & Workers):** `button_task`, `kickoff_task`, `i2c_sensor_task` (BME280), `spi_bus_task` (W25Q flash 24 MHz Mode 0 + LIS3DH accel 4 MHz Mode 3), `machine_task` (the consumer; it counts attempts and faults from the producers' reports), and `led_worker`.
- **Layer 1 (BSP):** `cookbook-boards` `sensors` profile (`features = ["pico2w", "sensors"]`, `["nucleo_u545", "sensors"]`, `["esp32s3", "sensors"]`) via `cookbook_boards::sensors`.

## Invariants & Proving Tests

- **The chart owns the two counts:** `three_reported_timeouts_trip_the_fault_and_recovery_clears_the_budget` in `actors/src/lib.rs` runs the consumer's rule with the chart (each reported timeout is one attempt) and shows that recovery emits `reset_attempts`, so a fourth timeout goes to `Backoff` and not straight back to `SensorFault`. `a_new_visit_does_not_inherit_the_last_visit_faults` shows the same for `reset_faults`: an earlier visit's errors do not count against the next one.
- **Five errors in a row:** `five_errors_in_a_row_trip_the_fault_and_a_good_reading_clears_the_count` sends four errors, a good reading and four more, and the device keeps sensing; the fifth error in a row emits `arm_recovery`.
- **Overtemp hysteresis:** `active_overtemp_hysteresis_and_ignored_sample_do_not_replay_action` proves that a reading above 40.00 C emits `led_fast` once, that the deadband down to 38.00 C emits nothing, and that 38.00 C restores `led_solid`.
- **Metadata & happy path:** `smct_machine_exposes_expected_ch09_metadata` pins the ten actions (the two reset actions among them) and the three slots; `happy_init_then_button_and_abort_return_to_idle` proves the button starts and stops the device from `Idle` and `Active`.
- **No consumer reads the state:** `machine_task` maps every report to the chart's event with the same name. It never compares a state path to decide what an event means.

## Break-It Lab

- Leave the BME280 unwired (or pull SDA/SCL) and watch `i2c_sensor_task` hit 500 ms `with_timeout` three times, enter `SensorFault`, and retry via 5 s `arm_recovery` instead of hanging forever.
- In `machine_task`, delete the `"reset_attempts" => attempts = 0` arm. Recovery from `SensorFault` then keeps a full budget, and the next timeout goes straight back to the fault.
- Remove the `500 ms` `with_timeout` wrapper in `i2c_sensor_task`: pulling SDA low stalls the I2C driver task permanently so `SensorFault` never fires.

## Real vs. Simulated Scope

- Runs real async/DMA `I2C` (`BME280` at `0x76`) and shared `SPI` (`SpiDeviceWithConfig` for `W25Q` + `LIS3DH`) on all three boards.
- Without wired external sensors, real hardware timeouts deterministically drive the `Initializing -> SensorFault` recovery path.

## Commands

Run from `cookbook-1/chapters/09-sensors/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd esp32s3 && cargo +esp check)
```
