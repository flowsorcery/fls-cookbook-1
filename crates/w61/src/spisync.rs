//! The spisync SPI framing — a faithful port of ST's `spi_iface.c`
//! (X-CUBE-ST67W61 `Driver/W61_bus/`, Apache-2.0, derived from Qualcomm's
//! QCC74xSDK `examples/stm32_spi_host`). Cite-tags `[C: ...]` name the
//! source construct each piece mirrors.
//!
//! # The wire protocol
//!
//! Every exchange is ONE transaction under CS:
//!
//! 1. **(optional) TXN_RDY** — wait for the module's RDY line rising edge
//!    (it has something for us) `[C: spi_xfer_one, SPI_EVT_TXN_RDY]`.
//! 2. **FIRST_PART** — one full-duplex transfer of
//!    `align4(8 + master_payload)`: we clock out our 8-byte header (+ our
//!    payload if any, and only a bare header if the module told us its RX
//!    is stalled); simultaneously the module clocks out ITS header (+ the
//!    start of ITS payload if it fits).
//! 3. Validate the module header (magic `0x55AA`), absorb its
//!    `rx_stall` flow-control bit.
//! 4. **SECOND_PART** — if the module's payload is longer than the first
//!    transfer carried, clock out the remainder (receive-only).
//! 5. **HDR_ACK** — wait for the RDY line's FALLING edge (the module
//!    acknowledged processing our header); while RDY stays high, keep
//!    waiting `[C: spi_xfer_one tail]`.
//!
//! The header `[C: struct spi_header]`, packed 8 bytes:
//! `magic:u16=0x55AA | len:u16 | version:2|rx_stall:1|flags:5 | type:u8 |
//! rsvd:u16`.

use core::future::Future;
use embassy_futures::select::{select, Either};
use embassy_time::{Duration, Timer};

/// Maximum SPI transfer payload `[C: W61_MAX_SPI_XFER = 6000,
/// w61_driver_config.h]`.
pub const MTU: usize = 6000;

/// Header magic `[C: SPI_HEADER_MAGIC_CODE]`.
pub const HEADER_MAGIC: u16 = 0x55AA;

/// Header size in bytes (the packed C struct).
pub const HEADER_LEN: usize = 8;

/// Timeouts `[C: spi_port.h SPI_WAIT_*_TIMEOUT_MS]`.
pub const WAIT_TXN_RDY: Duration = Duration::from_millis(2000);
pub const WAIT_XFER: Duration = Duration::from_millis(500);
pub const WAIT_HDR_ACK: Duration = Duration::from_millis(100);

/// The message's traffic lane `[C: spi_msg_ctrl_t]`. The AT command lane
/// is the one this driver speaks; the network lanes exist for future
/// offload paths.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Traffic {
    /// AT commands `[C: SPI_MSG_CTRL_TRAFFIC_AT_CMD = 0]`.
    AtCmd = 0,
    /// Station-network data `[C: SPI_MSG_CTRL_TRAFFIC_NETWORK_STA]`.
    NetSta = 1,
    /// Soft-AP network data `[C: SPI_MSG_CTRL_TRAFFIC_NETWORK_AP]`.
    NetAp = 2,
    /// BLE HCI `[C: SPI_MSG_CTRL_TRAFFIC_HCI]`.
    Hci = 3,
    /// OpenThread `[C: SPI_MSG_CTRL_TRAFFIC_OT]`.
    Ot = 4,
}

impl Traffic {
    fn from_raw(v: u8) -> Option<Self> {
        match v {
            0 => Some(Traffic::AtCmd),
            1 => Some(Traffic::NetSta),
            2 => Some(Traffic::NetAp),
            3 => Some(Traffic::Hci),
            4 => Some(Traffic::Ot),
            _ => None,
        }
    }
}

/// The 8-byte spisync header, encode/decode `[C: struct spi_header +
/// SPI_HEADER_INIT]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Payload length that follows this header.
    pub len: u16,
    /// The traffic lane.
    pub traffic: Traffic,
    /// Peer RX is stalled (flow control: stop sending until it clears).
    pub rx_stall: bool,
}

impl Header {
    /// An empty header — the "nothing to say, but the exchange must
    /// happen" shape `[C: SPI_HEADER_INIT(&mh, 0, 0)]`.
    pub const EMPTY: Header = Header {
        len: 0,
        traffic: Traffic::AtCmd,
        rx_stall: false,
    };

    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut b = [0u8; HEADER_LEN];
        b[0..2].copy_from_slice(&HEADER_MAGIC.to_le_bytes());
        b[2..4].copy_from_slice(&self.len.to_le_bytes());
        b[4] = u8::from(self.rx_stall); // version=0, flags=0 [C: SPI_HEADER_INIT]
        b[5] = self.traffic as u8;
        // b[6..8] rsvd = 0
        b
    }

    /// `None` = bad magic or unknown lane (the C logs + counts `hdr_err`;
    /// we surface it).
    pub fn decode(b: &[u8; HEADER_LEN]) -> Option<Header> {
        if u16::from_le_bytes([b[0], b[1]]) != HEADER_MAGIC {
            return None;
        }
        Some(Header {
            len: u16::from_le_bytes([b[2], b[3]]),
            rx_stall: b[4] & 1 != 0,
            traffic: Traffic::from_raw(b[5])?,
        })
    }
}

/// Transfer-size alignment `[C: SPI_BUF_ALIGN_MASK = 0x3]` — every
/// transaction is rounded up to a 4-byte boundary.
const ALIGN_MASK: usize = 3;

fn align4(n: usize) -> usize {
    (n + ALIGN_MASK) & !ALIGN_MASK
}

/// The porting seam — what a board supplies `[C: spi_port.h]`. One SPI
/// master, one CS line, and the module's RDY handshake line (EXTI:
/// rising = data ready, falling = header ack — `[C: the U575 projects'
/// HAL_GPIO_EXTI callbacks]`).
pub trait RawSpi {
    type Error: core::fmt::Debug;

    /// Full-duplex transfer: exactly `rx.len()` clocks, `tx` may be
    /// shorter (fill bytes out) `[C: spi_txrx / spi_rx]`. CS is held by
    /// the caller (the transaction scope).
    async fn txrx(&mut self, tx: &[u8], rx: &mut [u8]) -> Result<(), Self::Error>;

    /// Wait for the RDY line's RISING edge (module has data)
    /// `[C: SPI_EVT_TXN_RDY via spi_on_txn_data_ready]`.
    async fn wait_rdy(&mut self) -> Result<(), Self::Error>;

    /// Wait for the RDY line's FALLING edge (module ack'd our header)
    /// `[C: SPI_EVT_HDR_ACKED via spi_on_header_ack]`.
    async fn wait_hdr_ack(&mut self) -> Result<(), Self::Error>;

    /// Current RDY line level `[C: spi_port_is_ready]`.
    fn is_ready(&self) -> bool;

    /// Chip select `[C: spi_port_set_cs]`.
    fn set_cs(&mut self, on: bool);
}

/// Spisync errors.
#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// The board's SPI/IO layer failed.
    Io(E),
    /// The module's header failed validation `[C: hdr_err]`.
    BadHeader,
    /// A handshake wait expired `[C: wait_*_timeouts]`.
    Timeout(&'static str),
    /// A payload cannot fit the MTU (caller bug — refuse, never truncate).
    Oversized,
}

/// The transaction scratch — one TX and one RX window of MTU+header,
/// exactly the C engine's per-transfer allocations `[C: spi_get_txbuf +
/// spi_buffer_alloc(SPI_XFER_MTU_BYTES + sizeof(header))]`. The caller
/// parks this in a static (~12 KiB); payloads ride at `[HEADER_LEN..]`.
pub struct Buffers {
    pub tx: [u8; MTU + HEADER_LEN],
    pub rx: [u8; MTU + HEADER_LEN],
}

impl Buffers {
    pub fn new() -> Self {
        Buffers {
            tx: [0; MTU + HEADER_LEN],
            rx: [0; MTU + HEADER_LEN],
        }
    }
}

impl Default for Buffers {
    fn default() -> Self {
        Self::new()
    }
}

/// One spisync endpoint over a [`RawSpi`]: runs the transaction protocol
/// of `spi_xfer_one` with the engine's rx_stall memory.
pub struct SpisyncBus<B: RawSpi> {
    raw: B,
    /// The module's last advertised RX-stall `[C: engine->rx_stall]`.
    peer_rx_stall: bool,
}

impl<B: RawSpi> SpisyncBus<B> {
    pub fn new(raw: B) -> Self {
        Self {
            raw,
            peer_rx_stall: false,
        }
    }

    /// The module's last advertised RX-stall — when set, the caller must
    /// NOT consider its TX consumed and should retry `[C: the txbuf
    /// retention branch in spi_xfer_one]`.
    pub fn peer_rx_stalled(&self) -> bool {
        self.peer_rx_stall
    }

    /// One transaction `[C: spi_xfer_one under spi_do_xfer's CS scope]`.
    ///
    /// `send = Some((lane, len))` transmits `bufs.tx[HEADER_LEN..HEADER_
    /// LEN+len]` on that lane (the header is written at `tx[0..8]`);
    /// `None` is a receive-only exchange `[C: the bare-header master]`.
    /// The module's payload lands at `bufs.rx[HEADER_LEN..HEADER_LEN+n]`
    /// and the result names its lane and `n`.
    pub async fn exchange(
        &mut self,
        bufs: &mut Buffers,
        send: Option<(Traffic, usize)>,
        wait_rdy: bool,
    ) -> Result<(Traffic, usize), Error<B::Error>> {
        let tx_len = send.map_or(0, |(_, l)| l);
        if tx_len > MTU {
            return Err(Error::Oversized);
        }

        // (1) optional TXN_RDY wait [C: SPI_EVT_TXN_RDY branch]
        if wait_rdy {
            match timed(WAIT_TXN_RDY, self.raw.wait_rdy()).await {
                Ok(r) => r.map_err(Error::Io)?,
                Err(()) => return Err(Error::Timeout("txn-ready")),
            }
        }

        self.raw.set_cs(true);
        let r = self.exchange_inner(bufs, send, tx_len).await;
        self.raw.set_cs(false);
        r
    }

    async fn exchange_inner(
        &mut self,
        bufs: &mut Buffers,
        send: Option<(Traffic, usize)>,
        tx_len: usize,
    ) -> Result<(Traffic, usize), Error<B::Error>> {
        // (2) FIRST_PART [C: the master-header arm of spi_xfer_one]:
        //     header + payload when sending and unstalled; a bare header
        //     otherwise.
        let mhdr = match send {
            Some((traffic, _)) => Header {
                len: tx_len as u16,
                traffic,
                rx_stall: false,
            },
            None => Header::EMPTY,
        };
        bufs.tx[..HEADER_LEN].copy_from_slice(&mhdr.encode());
        let first_len = if send.is_some() && !self.peer_rx_stall {
            align4(HEADER_LEN + tx_len)
        } else {
            HEADER_LEN
        };
        timed(
            WAIT_XFER,
            self.raw
                .txrx(&bufs.tx[..first_len], &mut bufs.rx[..first_len]),
        )
        .await
        .map_err(|_| Error::Timeout("first transfer"))?
        .map_err(Error::Io)?;

        // (3) validate + absorb flow control [C: spi_header_validate +
        //     the rx_stall tracking]
        let shdr_bytes: &[u8; HEADER_LEN] = bufs.rx[..HEADER_LEN]
            .try_into()
            .map_err(|_| Error::BadHeader)?;
        let shdr = Header::decode(shdr_bytes).ok_or(Error::BadHeader)?;
        self.peer_rx_stall = shdr.rx_stall;
        if shdr.len as usize > MTU {
            return Err(Error::BadHeader); // a sane peer never exceeds the MTU
        }

        // (4) SECOND_PART: the module's overlong tail [C: the remain
        //     branch — receive-only clocks for the remainder]
        let first_payload = first_len.saturating_sub(HEADER_LEN).min(shdr.len as usize);
        if HEADER_LEN + shdr.len as usize > first_len {
            let remain = align4(HEADER_LEN + shdr.len as usize - first_len);
            let dst = &mut bufs.rx[HEADER_LEN + first_payload..HEADER_LEN + first_payload + remain];
            timed(WAIT_XFER, self.raw.txrx(&[], dst))
                .await
                .map_err(|_| Error::Timeout("second transfer"))?
                .map_err(Error::Io)?;
        }

        // (5) HDR_ACK, while RDY stays high [C: the while loop at the
        //     tail of spi_xfer_one]
        loop {
            match timed(WAIT_HDR_ACK, self.raw.wait_hdr_ack()).await {
                Ok(Ok(())) => break,
                Ok(Err(e)) => return Err(Error::Io(e)),
                Err(()) => {
                    if !self.raw.is_ready() {
                        break;
                    }
                }
            }
        }

        Ok((shdr.traffic, shdr.len as usize))
    }
}

/// `select(op, timer)` — embassy-futures' Either, the upstream shape of
/// every `spi_wait_event` timeout in the C.
async fn timed<F: Future<Output = Result<T, E>>, T, E>(
    d: Duration,
    f: F,
) -> Result<Result<T, E>, ()> {
    match select(f, Timer::after(d)).await {
        Either::First(r) => Ok(r),
        Either::Second(()) => Err(()),
    }
}
