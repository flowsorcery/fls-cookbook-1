# `fls-cookbook-1` — Embedded Rust with Embassy, Volume 1 Companion Repository

[![fls-cookbook-1 CI](https://github.com/flowsorcery/fls-cookbook-1/actions/workflows/ci.yml/badge.svg)](https://github.com/flowsorcery/fls-cookbook-1/actions/workflows/ci.yml)

Runnable source code for [***Embedded Rust with Embassy: A Practical Cookbook for Event-Driven Firmware and State Machines***](https://flowsorcery.com/book). Every chapter recipe in the book lives here, verified across all three boards and host unit tests (`scripts/verify-all.sh`).

- **Start a New Project:** [fls-starter](https://github.com/flowsorcery/fls-starter)
- **Free Tutorials & Guides:** [flowsorcery.com/tutorials](https://flowsorcery.com/tutorials) · [flowsorcery.com/guides](https://flowsorcery.com/guides)
- **Browser Tools:** [Studio](https://flowsorcery.com/studio) · [Web Compiler](https://flowsorcery.com/compiler) · [Workbench](https://flowsorcery.com/workbench) · [flowctl CLI](https://github.com/flowsorcery/flowctl)

## Supported Boards

| Board | MCU | HAL | Notes |
| :--- | :--- | :--- | :--- |
| Raspberry Pi Pico 2 W | RP2350 (dual Cortex-M33) + CYW43 WiFi | `embassy-rp` + `cyw43` | Onboard LED is on the WiFi chip; GPIO recipes use an external LED via `boards/` |
| ESP32-S3 DevKitC-1 | ESP32-S3 (dual Xtensa LX7) | `esp-hal` (`embassy` feature) | Flash/debug over built-in USB-Serial-JTAG with `probe-rs` |
| ST Nucleo-U545RE-Q | STM32U545RE (Cortex-M33) | `embassy-stm32` | Ultra-low-power line; user LED PA5, button PC13, optional `X-NUCLEO-67W61M1` WiFi |

## Repository Layout

```text
chapters/00-blinky, 02-gentle .. 19-full-system/
                                        one runnable crate per board + host-testable actors/ (Ch 4–19)
boards/                                 `cookbook-boards`: compile-time BSP & Board::init() (Chapters 4–8)
crates/w61/                             host-testable SPI-sync AT driver for X-NUCLEO-67W61M1 WiFi
smc/                                    the book's 12 statecharts (.smc sources + --log defmt .smct modules)
docs/                                   SMC DSL v3 specification + book reconciliation reference
scripts/verify-all.sh                   automated formatting, host-test, and cross-target verification script
```

## Building & Testing Recipes

```bash
# Run cargo fmt --check, all host tests, and all embedded board checks
./scripts/verify-all.sh

# Build/flash a specific recipe on hardware
cd chapters/00-blinky/pico2w        # or esp32s3 / nucleo_u545
cargo run --release
```

For `pico2w`, if no SWD debug probe is attached, `cargo build` / `cargo run` automatically builds a `.uf2` image alongside the ELF via `picotool`, and `cargo run` flashes it if the board is in `BOOTSEL` mode.

## Statechart `.smc` & `.smct` Workflow

Chapters `04`–`07` each run their compiled charts through an `actors/` crate and keep the hand-written `statig` machine in a host-only `handwritten/` crate, so you can read the generated idioms next to hand-written Rust. Chapter `03` keeps a host-only `handwritten/` crate as well, a hand-written future, a waker and an executor that Book 1's Appendix E reads. From **Chapter 8 (`08-wiring`)** through `19-full-system` the compiled chart (`.smc` → `.smct`, `actors/` + `HsmRuntime::step()` + lossless action dispatch) is the source of truth, as it is from Chapter 4. Chapter 18 (`18-smc-dsl`) dives into advanced DSL v3 primitives, compiler internals, and `flowctl`.

`smc/` contains all **12** `.smc` statecharts featured in the book alongside their pre-compiled `.smct` Rust modules (compiled with `--log defmt`, gating `defmt::info!`/`defmt::warn!` behind `#[cfg(feature = "embassy")]` so `actors/` stays dependency-pure on host). Every `chapters/*/actors/build.rs` stages its pre-compiled `.smct` module offline into `$OUT_DIR/machine.rs` with zero external compiler dependencies and zero network calls during `cargo build` or `cargo test`.

To modify a `.smc` chart:
1. Open [flowsorcery.com](https://flowsorcery.com) — edit in [FlowSorcery Studio](https://flowsorcery.com/studio), paste into the free [Web Compiler](https://flowsorcery.com/compiler) (`defmt` log macro), or simulate hardware in [FlowSorcery Workbench](https://flowsorcery.com/workbench). Download the updated `.smct` file into `smc/`.
2. Or run `flowctl compile <chart.smc> --out <chart.smct>` with `FLS_API_KEY`, then rebuild offline with `cargo build` or `cargo test`.

### Chapter-to-`.smc` Map

| Chapters | Chart in `smc/` | Notes |
| :--- | :--- | :--- |
| `04-first-machine` | `ch04-blinky.smc` | Compiled chart in `actors/` with host tests; the hand-written blink and button machine is kept in `handwritten/` |
| `05-statig-basics` | `ch05-traffic-light.smc` | Compiled chart in `actors/` with host tests; entry and exit actions own the lamps. The hand-written machine and its introspection callbacks are kept in `handwritten/` |
| `06-hierarchy` | `ch06-modes.smc`, `ch06-countdown.smc` | Compiled charts in `actors/` with host tests; a superstate's entry and exit actions, internal transitions and a self-resetting wait. The hand-written device with its state-local data is kept in `handwritten/` |
| `07-waiting` | `ch07-handshake.smc` | Compiled chart in `actors/` with host tests; the retry budget belongs to a superstate and the backoff is the chart's own wait. The hand-written handshake is kept in `handwritten/` |
| `08-wiring`, `10-usb-console` | `ch07-handshake.smc` | `actors/`, `HsmRuntime`, and the `HsmEvent::from_name()` CLI |
| `09-sensors` | `ch09-sensors.smc` | Compiled chart in `actors/` with host tests: three bring-up retries, a five-error fault boundary and over-temperature hysteresis; the chart says when each count starts over |
| `11-power`, `14-watchdogs`, `15-multicore` | `ch11-low-power.smc` | Battery states, hardware watchdogs, and cross-core dispatch; the chart takes a press into and out of `LowPower` |
| `12-mqtt`, `13-tls-mqtt` | `ch12-network.smc` | WiFi and MQTT reconnects, and TLS under the same chart; `19-full-system` runs it too |
| `16-ota`, `17-profiling` | `ch16-ota-trialboot.smc` | Trial boot, staging gated on a charger and a swap on proof, the shape `ch19-fullsystem.smc` uses; under profiling load in Chapter 17 |
| `18-smc-dsl` | `calculator.smc`, `parallel.smc` | The calculator the boards run, with host tests; `parallel.smc` is one machine with two regions, compiled to four leaves, with three host tests of its own. Book 1's Chapter 18 reads both |
| `19-full-system` | `ch19-fullsystem.smc`, `ch12-network.smc` | Complete `trial_boot` / `operational_mode` / `[network_ready]` / `[charging]` capstone, beside the network machine of Chapter 12; the hand-written network machine is kept in `handwritten/` |

## Code Style & Quality Gates

All crates in `fls-cookbook-1` follow best-effort **Google Rust Style Guide** alignment:
- Every `unsafe` block and `unsafe fn` carries an explicit `// SAFETY: ...` comment stating the upheld invariant.
- Explicit imports everywhere (no wildcard `defmt` or message glob imports; the only allowed wildcards are `use statig::prelude::*;` in hand-written `statig` code (the `handwritten/` crates of Chapters 4–7 and the three board crates of Chapter 19) and in the generated modules under `smc/`, and inline `use super::*;` inside `mod bsp` / `#[cfg(test)]`).
- `.expect("...")`, `?`, or compile-time `const` expressions instead of bare unwrap calls.
- Standard `rustfmt` formatting (`cargo fmt --check` enforced on all packages by `scripts/verify-all.sh`) and narrow `#[allow(...)]` attributes instead of blanket `clippy::all`.
- Zero unfinished placeholder comments outside vendored dependencies.

## Contributing

Spotted a bug or want to test on a new hardware revision? Contributions are welcome! Please run `./scripts/verify-all.sh` to verify formatting, host tests, and cross-target builds before submitting a pull request.

## License

Dual-licensed under **MIT OR Apache-2.0**. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
