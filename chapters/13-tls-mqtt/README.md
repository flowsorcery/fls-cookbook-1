# Chapter 13: Security as a Layer: TLS and Mutual Authentication

## Problem & Systems Force

Plaintext MQTT on port 1883 exposes telemetry and remote setpoint commands to tampering, while desktop TLS libraries expect `std` clocks, dynamic allocation, and giant 16 KiB buffers. Layering `embedded-tls` TLS 1.3 mTLS (with MFLN `Bits12`, hardware RNG entropy, and SNTP wall-clock verification) under `rust-mqtt` over the shared `embedded_io_async::{Read, Write}` seam secures the transport while keeping `ch12-network.smc` unchanged.

## Layer Topology & Mutex Rungs

- **Layer 4 (Policy):** `ch13_tls_mqtt_actors::machine::HsmRuntime` compiled from `cookbook-1/smc/ch12-network.smc` (`Disconnected`, `WifiConnected::{MqttConnecting, MqttConnected, Backoff}`), stepped via `step_and_collect()`.
- **Layer 3 (Channels & Rungs):**
  - Channels & atomics: `EVENTS: Channel<_, HsmEvent, 16>`, `TELEM_CH: Channel<_, TelemetrySample, 12>`, signals `WIFI_GO`, `MQTT_GO`, `BACKOFF_ARM`, `SIMULATE_TIMEOUT`, `LED_MODE`, plus `CLOCK_VALID`, `EPOCH_BASE_SECS`, `SYNC_UPTIME_SECS`, `SETPOINT_MC`, and `SAMPLE_SEQ`.
  - Rule M5 rung: `ThreadModeRawMutex` on `pico2w`/`nucleo_u545`; `CriticalSectionRawMutex` on `esp32s3`.
  - Overflow policy: lifecycle events use lossless `send().await`; `TELEM_CH` uses lossy `try_send`.
- **Layer 2 (Producers & Workers):** `machine_task`, `wifi_task` (join, then SNTP), `mqtt_task` (`embedded-tls` 1.3 mTLS + `rust-mqtt` v5 on port 8883; or `w61_tls_task` under `nucleo_u545 --features wifi`), `backoff_task`, `sampler_task`, `button_task`, and `led_task`.
- **Layer 1 (BSP):** `cookbook-boards` profiles `pico2w-wifi`, `nucleo-usb` (or `nucleo-wifi` via `--features wifi`), and `esp32s3-wifi`.

## Invariants & Proving Tests

- **Unchanged policy across TLS upgrade:** Identical `ch12-network.smc` reconnect invariants are proved in `actors/src/lib.rs` by:
  - `boot_to_mqtt_connected_happy_path`
  - `mqtt_down_from_connecting_enters_backoff_and_retries`
  - `publish_timeout_guard_boundary_below_and_at_3`
  - `wifi_down_cancels_all_wifi_connected_children`
  - `disconnected_ignores_mqtt_and_timer_events`
- **Certificate & time validity:** `WallClock` (`CLOCK_VALID`) supplies the time `embedded-tls` checks a certificate's validity window against (`BENCH_CA_DER`, `DEVICE_CERT_DER`, `DEVICE_KEY_DER`). While the clock is invalid that window would go unchecked, so the transport task refuses every session and reports `MqttDown` until SNTP or `time <unix>` sets the clock.

## Break-It Lab

- Leave the time host unreachable (or skip `time <unix>` on the `nucleo_u545` console): no TLS session opens; `mqtt_task` reports `MqttDown` and the machine cycles cleanly through `Backoff` without tearing down WiFi. Restore the route and the next dial checks the certificate against the clock.
- Hold the button `>= 1.5 s` to inject `PublishTimeout` 3 times and verify the TLS session drops cleanly and resets via `MqttConnecting`.

## Real vs. Simulated Scope

- `pico2w` and `esp32s3` run real hardware RNG (`RoscRng` on `pico2w`, the hardware RNG behind `EspRng` on `esp32s3`), SNTP v4 UDP clock sync, and `embedded-tls` 1.3 mTLS over WiFi (`FLS_WIFI_SSID`, `FLS_BROKER_HOST`, `FLS_BROKER_NAME`, `FLS_NTP_HOST`).
- `nucleo_u545` defaults to `embedded-tls` 1.3 mTLS over USB CDC-ACM (`time <unix>` sets the clock) and switches to W61 AT `"SSL"` sockets under `--features wifi`.

## Commands

Run from `cookbook-1/chapters/13-tls-mqtt/`:

```bash
(cd actors && cargo test)
(cd pico2w && cargo check)
(cd nucleo_u545 && cargo check)
(cd nucleo_u545 && cargo check --features wifi)
(cd esp32s3 && cargo +esp check)
```
