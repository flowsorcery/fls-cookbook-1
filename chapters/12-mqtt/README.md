# Chapter 12: A Connection Has a Lifecycle

## Problem & Systems Force

Tearing down WiFi on every broker dial failure thrashes the radio, while dropping `MqttDown` via `try_send` strands `MqttConnected` permanently and unbuffered samples vanish during reconnect backoff. Separating link state from broker backoff in `ch12-network.smc` (`WifiConnected::{MqttConnecting, MqttConnected, Backoff}`), delivering `MqttDown` losslessly via `send().await`, and buffering samples in `OfflineRing<12>` makes telemetry delivery resilient to outages.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch12_mqtt_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch12-network.smc` (`Disconnected`, `WifiConnected::{MqttConnecting, MqttConnected, Backoff}` with `attempts < 3`), stepped via `step_and_collect()`.
- **Layer 3 (Channels & Rungs):**
  - Channels & signals: `EVENTS: Channel<_, HsmEvent, 16>`, `TELEM_CH: Channel<_, TelemetrySample, 12>`, `WIFI_GO`, `MQTT_GO`, `BACKOFF_ARM`, `SIMULATE_TIMEOUT`, `LED_MODE`, plus `SETPOINT_MC: AtomicI32` and `SAMPLE_SEQ: AtomicU32`.
  - Rule M5 rung: `ThreadModeRawMutex` on `pico2w`/`nucleo_u545`; `CriticalSectionRawMutex` on `esp32s3`.
  - Overflow policy: lifecycle events (`WifiUp`/`WifiDown`/`MqttUp`/`MqttDown`/`PublishTimeout`/`TimerElapsed`) use lossless `send().await`; `TELEM_CH` uses lossy `try_send`.
- **Layer 2 (Producers & Workers):** `machine_task`, `wifi_task` (`cyw43_task` + `net_task` on `pico2w`; `net_task` + `esp-radio` on `esp32s3`; `usb_task` + `cli_task` + `mqtt_bridge_task` or `--features wifi` `w61_task` on `nucleo_u545`), `mqtt_task`, `backoff_task`, `sampler_task`, `button_task`, and `led_task`.
- **Layer 1 (BSP):** `cookbook-boards` profiles `pico2w-wifi`, `nucleo-usb` (or `nucleo-wifi` via `--features wifi`), and `esp32s3-wifi`.

## Invariants & Proving Tests

- **Outage backoff without link thrashing:** While WiFi stays healthy, repeated broker dial failures cycle cleanly through `MqttConnecting <-> Backoff` (`mqtt_down_from_connecting_enters_backoff_and_retries` in `actors/src/lib.rs`) without resetting WiFi.
- **Retry guard & link preemption:** Proved in `actors/src/lib.rs` by:
  - `boot_to_mqtt_connected_happy_path`
  - `publish_timeout_guard_boundary_below_and_at_3`
  - `wifi_down_cancels_all_wifi_connected_children`
  - `disconnected_ignores_mqtt_and_timer_events`

## Break-It Lab

- Stop your MQTT broker (or point `FLS_BROKER_HOST` at an unreachable IP) and watch `mqtt_task` deliver `MqttDown` via `send().await`, cycle `MqttConnecting <-> Backoff` (`2 s`, `4 s`, `8 s`...) with WiFi still associated, and flush `OfflineRing<12>` when the broker returns.
- Hold the button `>= 1.5 s` to trigger `SIMULATE_TIMEOUT`: each `PublishTimeout` costs one `Backoff` of 2 s, because `mqtt_online` zeroes the budget at every `mqtt_up`; the `attempts >= 3` door to an immediate `connect_mqtt` opens when a test sets the slot.

## Real vs. Simulated Scope

- `pico2w` and `esp32s3` run real WiFi (`cyw43` / `esp-radio`), `embassy-net` DHCP/TCP, and `rust-mqtt` v5 (`FLS_WIFI_SSID`, `FLS_WIFI_PASS`, `FLS_BROKER_HOST`).
- `nucleo_u545` defaults to a composite USB CDC-ACM MQTT serial bridge (`Port 2 CdcStream`) and enables real `X-NUCLEO-67W61M1` SPI WiFi with `--features wifi`.

## Commands

Run from `cookbook-1/chapters/12-mqtt/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd nucleo_u545 && cargo check --features wifi)
(cd esp32s3 && cargo +esp check)
```
