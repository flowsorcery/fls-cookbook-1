# Chapter 19: Full Systems: The Architecture in Action

## Problem & Systems Force

A product is every concern of the book in one binary: a 10 ms fast tier, an I2C sensor, an ADC battery monitor, WiFi and MQTT with backoff, a USB console, trace pins and counters, a hardware watchdog, and an OTA trial boot. Putting them together fails when tasks share mutable flags, when one machine calls another, or when a transition that emits two actions dispatches only one. The crate keeps two compiled charts in one actors crate: `ch19-fullsystem` (`cookbook-1/smc/ch19-fullsystem.smct`, module `machine`) and Chapter 12's `ch12-network` (`cookbook-1/smc/ch12-network.smct`, module `network`), decouples them over typed channels, dispatches every action of one step (`step_and_collect`), and feeds the watchdog on the machine's progress.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** two compiled charts, copied into `OUT_DIR` by `actors/build.rs`: `ch19_full_system_actors::machine` (`HSM_NAME = "ch19_fullsystem"`) and `ch19_full_system_actors::network` (`"ch12_network"`). The supervisor has six leaves in two composites (`trial_boot.bring_up`, `failed`, `operational_mode::{sensing, standby, updating}`, `low_power`), eight events, ten actions and three guards (`charging`, `temp_hot`, `network_ready`), and no slots. `HsmRuntime::new(0)` starts the guards at `[true, true, false]`; `supervisor_task` writes all three before its first step (`temp_hot` false, the other two from `NETWORK_READY` and `CHARGING`). The network chart is Chapter 12's, unchanged: four actions (`wifi_reconnect`, `connect_mqtt`, `mqtt_online`, `arm_backoff`), the `attempts` guard, and `wifi_down` caught by the `WifiConnected` family. Chapter 12's hand-written `NetworkHsm` is kept in `handwritten/` for Book 1 Appendix E; no board crate depends on it.
- **Layer 3 (Channels & Rungs):**
  - Channels & signals on `pico2w` and `nucleo_u545`: `EVENTS_CELL: Channel<CriticalSectionRawMutex, AppEvent, 32>` (`QUEUE_CAP = 32`; crossed by the fast sampler on Core 1 `SWI_IRQ_1 @ P1` on the Pico 2 W and by `TIM7 @ P5` on the Nucleo: rules M3, M4, M5); `NET_EV_CELL: Channel<ThreadModeRawMutex, NetEvent, 16>`, `LED_CELL` (8), `TAP_CELL` (8), `TELEM_CH` (12), `WIFI_CMD` (4) and the signals `MQTT_GO`, `BACKOFF_ARM` and `SENSOR_MODE`, all `ThreadModeRawMutex` (rule M2). On `esp32s3` every channel and signal is `CriticalSectionRawMutex`.
  - One receiver per channel (rule L3): `supervisor_task` on `EVENTS_CELL`, `network_machine_task` on `NET_EV_CELL`, `led_worker` on `LED_CELL`, the console on `TAP_CELL`, `mqtt_task` (or the Nucleo's bridge) on `TELEM_CH`, `wifi_task` (or `w61_task`) on `WIFI_CMD`.
  - Send policy: every producer sends with `try_send`. `post_event()` counts its drops in `DROPPED_EVENTS`; the sends on `NET_EV_CELL`, `LED_CELL` and `TAP_CELL` discard the result and count nothing; `send_wifi_cmd()` drains older commands until the new one fits.
  - Machine memory, as atomics beside the channels: `NETWORK_READY`, `RADIO_ALLOWED`, `CHARGING`, `CORE1_PAUSED` (`SAMPLER_PAUSED` on `nucleo_u545`), `WDT_REFUSE`, `TRIAL_COMMITTED`, and the published facts `BATTERY_MV`, `LAST_TEMP_CENTI`, `SETPOINT_MC`, `SAMPLE_SEQ`, `QUEUE_HIGH_WATER`, `WCET_US`, `SUP_STATE_CODE` (`LINK_ONLINE` exists on `nucleo_u545` only). The retry budget is `attempts`, a local of `network_machine_task`, written back into the chart's slot after every step. Two `OfflineRing<12>` hold samples: one in `supervisor_task`, one in the MQTT task.
- **Layer 2 (Producers & Workers):** on `pico2w`, Core 1 runs `core1_fast_sampler` (10 ms, on the `SWI_IRQ_1` interrupt executor) and `core1_heartbeat` (700 ms log), and core 0 runs `sensor_task` (2 s in `Fast`, 10 s in `Slow`), `battery_task` (5 s), `button_task`, `console_task`, `network_machine_task`, `backoff_task`, `supervisor_task`, `led_worker`, `wifi_task`, `mqtt_task`, `cyw43_task`, `net_task` and `usb_task`. On `esp32s3` the same tasks, with the fast tier on the APP core and no `cyw43_task`. On `nucleo_u545` the fast tier is `fast_sampler_task` on `TIM7`, and the transport is `usb_bridge::{usb_task, cli_task, mqtt_bridge_task}` by default, or `w61_bridge::w61_task` under `--features wifi`, a build with no console.
- **Layer 1 (BSP):** `cookbook-boards` full profiles through `cookbook_boards::full`: `pico2w-full` (`init().await` returns `Core0Io` and `Core1Io`: LED `GP15`, button `GP14`, trace pins `GP17` and `GP16`, `I2C0` at 400 kHz, the battery divider on ADC0, an 8 s `Watchdog`, the `embassy-boot-rp` updater over `STATE` and `DFU`, CYW43439 WiFi with `embassy-net`, USB CDC-ACM); `nucleo-full` plus optional `nucleo-wifi` (`init()` returns `FullIo`: button `PC13`, trace pins `PB14` and `PB15`, `I2C1`, the battery on `ADC1`, an 8 s `IWDG`, the `embassy-boot-stm32` updater, two CDC-ACM ports or the W61 SPI shield); `esp32s3-full` (`init_full_with_creds(ssid, pass)`: button `GPIO0`, trace pins `GPIO6` and `GPIO5`, `I2C0`, `ADC1`, an 8 s `TIMG0` MWDT, `OtaFlash` over the ESP-IDF OTA state, `esp-radio` with `embassy-net`, USB-Serial-JTAG, and a 72 KiB `esp_alloc` heap for the radio).
- **The seam**, written in each board's `main.rs`: `supervisor_task` maps `AppEvent` to `SupEvent`, writes the guards, steps with `step_and_collect`, taps every step, hands each action to `dispatch_action` (ten arms), and feeds the watchdog; `dispatch_network_action` (four arms) turns the network chart's actions into commands and into `AppEvent::NetworkStatus` for the supervisor.

## Invariants & Proving Tests

Eight host tests in `actors/src/lib.rs` prove the two charts. Each is named with what its body asserts.

- **Vocabulary and boot:** `canonical_chart_metadata_and_initial_trial_boot` asserts that `STATES` holds the six leaves and no state named `Active` or `Network`, that `GUARDS` is `["charging", "temp_hot", "network_ready"]`, that `EVENTS` holds `trial_ok`, `boot_fail`, `ota_begin` and `ota_done`, that `ACTIONS` holds `run_self_test`, `mark_booted` and `refuse_wdt`, and that a new runtime is in `trial_boot.bring_up` and drains one action, `run_self_test`.
- **Lossless two-action commit, and the press:** `trial_boot_ok_and_sensing_standby_toggle` asserts that `TrialOk` enters `operational_mode.sensing` with `["mark_booted", "cadence_fast"]` in order, that `ButtonShort` enters `operational_mode.standby` with `["cadence_slow"]`, that `SampleReady` there leaves the state unchanged and emits nothing, and that a second `ButtonShort` returns to `sensing` with `["cadence_fast"]`.
- **Guard order on one sample:** `sample_ready_guard_priority_temp_hot_network_ready_ring_push` asserts that `SampleReady` emits `ring_push` with both guards false, `publish` with `network_ready` set, `alert_overtemp` with `temp_hot` set as well, and `publish` again once `temp_hot` is cleared.
- **Charger gate, and the update round trip:** `ota_begin_charging_guard_and_ota_done_returns_to_trial_boot` asserts that `OtaBegin` stays in `sensing` and emits nothing until `charging` is set, then enters `operational_mode.updating` with `["begin_staging"]`; that `ButtonShort` is ignored in `updating`; that `OtaDone` returns to `trial_boot.bring_up` with `["run_self_test"]`; and that `TrialOk` then commits with `["mark_booted", "cadence_fast"]`.
- **Brownout, and recovery:** `low_power_and_recovery_guards` asserts that `BatteryLow` enters `low_power` with `["ordered_teardown"]`, that `ChargerAttached` leaves the state and the actions unchanged until `charging` is set and then enters `sensing` with `["cadence_fast"]`, that `BatteryLow` from `standby` tears down the same way, and that `ButtonShort` leaves `low_power` for `sensing` with `["cadence_fast"]`, with no charger.
- **Refusal:** `boot_fail_and_trial_boot_button_abort_refuse_wdt` asserts that `BootFail` enters `failed` with `["refuse_wdt"]`, that `TrialOk` there leaves the state and emits nothing, and that `ButtonShort` from `bring_up` reaches `failed` with `["refuse_wdt"]` too.
- **Two actions, in order, from a fresh runtime:** `trial_ok_emits_mark_booted_then_cadence_fast_losslessly` asserts the boot action `run_self_test`, then `["mark_booted", "cadence_fast"]` on `TrialOk`, with the guards left at their defaults.
- **The network machine is Chapter 12's chart:** `the_network_machine_is_chapter_12s_chart` asserts `HSM_NAME == "ch12_network"` and the four actions in order; that a new runtime is `Disconnected` and drains `["wifi_reconnect"]`; that `WifiUp` emits `connect_mqtt` and enters `WifiConnected.MqttConnecting`; that `MqttUp` emits `mqtt_online` and enters `WifiConnected.MqttConnected`; and that `WifiDown` emits `wifi_reconnect` and returns to `Disconnected`.
- **The hand-written twin** has three tests in `handwritten/src/lib.rs`: `wifi_up_opens_a_session_and_mqtt_up_completes_it`, `wifi_down_is_caught_from_every_connected_state` and `each_backoff_counts_an_attempt_and_the_elapsed_timer_retries`.

No host test covers the two watchdog invariants. Both are board code, read from `supervisor_task` in each `main.rs`:

- **The feed on progress.** The consumer feeds after a step that changed the leaf or emitted an action, outside `bring_up` and `failed`, and never once `WDT_REFUSE` is set. The window is 8 s, `DEFAULT_WDT_WINDOW` in `cookbook-1/boards/`.
- **The idle keepalive.** In `standby`, `low_power` and `updating` the consumer waits on the channel and on a 2 s deadline at once, and feeds when the deadline wins, unless `WDT_REFUSE` is set. Those three leaves are quiet because their entry actions paused the producers on purpose.

## Break-It Lab

- Dispatch only `acts[0]` in the loop under `step_and_collect`, or remove `sensing : entry/ cadence_fast;` from the chart: `trial_ok` commits, but the sensor is never told `SensorMode::Fast`, and no telemetry arrives. `trial_ok_emits_mark_booted_then_cadence_fast_losslessly` shows what was dropped.
- Short-press during `bring_up` (`failed` -> `refuse_wdt`), or hold the button for 1.5 s or more (`Sabotage`: `BootFail` in `bring_up`, `WDT_REFUSE` latched in the consumer elsewhere): the feed stops and the board resets within 8 s. With no bootloader in flash, the same image returns in `bring_up`.
- Remove the idle keepalive, the `select` against `idle_deadline`, and the board resets 8 s after entering `standby`, where the sensor samples every 10 s.

## Real vs. Simulated Scope

- **Real:** two executors on two cores (`pico2w`: Core 1 through `spawn_core1`; `esp32s3`: the APP core through `esp_rtos::start_second_core`), or the `TIM7` interrupt executor on the one-core `nucleo_u545`; I2C BME280 reads raced with a 250 ms timeout; ADC battery reads with the three-strike counter; `PinScope` on `d2_supervisor` and `d3_fast`, with `WCET_US` and `QUEUE_HIGH_WATER`; the 8 s hardware watchdog; the `mark_booted` call into the board's updater; the USB console; WiFi and MQTT with `rust-mqtt` v5 (`cyw43` on `pico2w`, `esp-radio` on `esp32s3`, a USB CDC bridge or the W61 shield on `nucleo_u545`).
- **Simulated or left out:** no bootloader is built; the Pico 2 W application is linked at `0x10000000`, the start of the flash, by the crate's `memory.x`, so `mark_booted` finds no pending swap and logs, and a reset from `failed` reboots the same image. `begin_staging` writes nothing to flash. The self-test cannot fail: `SensorReady(2240)` is posted whether or not the BME280 answered, and with no chip on the bus every sample is `2240`. No producer detects a charger: `charger`, `uncharge`, `ota_begin`, `ota_done` and `boot_fail` are console commands. MQTT runs over plain TCP on port 1883, with no TLS. WiFi names and the broker host come from `FLS_WIFI_SSID`, `FLS_WIFI_PASS` and `FLS_BROKER_HOST` at build time, with bench defaults.

## Commands

Run from `cookbook-1/chapters/19-full-system/`:

```bash
(cd actors && cargo test)
(cd handwritten && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd nucleo_u545 && cargo check --features wifi)
(cd esp32s3 && cargo +esp check)
```

The console prompt is `sys> `. Its commands are `help`, `status`, `stats`, `button`, `low_power`, `charger`, `uncharge`, `ota_begin`, `ota_done`, `boot_fail`, `hot`, `cool`, `sabotage` and `reboot`; `stats` prints `wcet_us`, `hwm`, `drop` and `batt_mv`.
