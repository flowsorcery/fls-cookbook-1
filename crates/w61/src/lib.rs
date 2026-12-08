//! The ST67W611M1 coprocessor driver (X-NUCLEO-67W61M1, MB2230) for
//! EdgeLinkd's U545 board — P5b-wifi.
//!
//! The module owns the ENTIRE wifi + IP + TLS stack (an ESP-AT-derived
//! firmware: `AT+CIPSTART`, `AT+CIPSEND`, `AT+CWJ`-family join,
//! `AT+CIPSSL*`). The host's job reduces to transport: the Qualcomm
//! "spisync" SPI framing ([`spisync`]) carrying AT commands
//! ([`at`], later tasks) — everything here is ported faithfully from
//! ST's Apache-2.0 X-CUBE-ST67W61 (itself derived from QCC74xSDK and
//! Zephyr's modem framework), with the C source cited per constant and
//! per sequence so drift is auditable.
//!
//! Build shape (the edgelink-mcu precedent): embassy-shaped async over a
//! [`spisync::RawSpi`] porting seam — no chip HAL in this crate. The
//! whole driver is host-testable against a scripted fake module; the
//! board supplies only SPI + CS + the RDY handshake GPIOs.

#![no_std]
// The RawSpi porting seam uses async fn in trait — the embassy-ecosystem
// posture (single-crate consumer, no dyn dispatch); the lint's auto-trait
// concern does not apply to our usage.
#![allow(async_fn_in_trait)]

pub mod at;
#[cfg(feature = "fake")]
pub mod fake;
pub mod spisync;
