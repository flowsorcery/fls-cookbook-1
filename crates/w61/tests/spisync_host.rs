//! Host tests for the spisync wire layer: the scripted fake module (the
//! module side of the protocol) drives the bus through real exchanges —
//! byte-exact assertions on both legs of every transaction.

use futures::executor::block_on;
use w61::fake::FakeModule;
use w61::spisync::{Buffers, Error, Header, RawSpi, SpisyncBus, Traffic, HEADER_LEN, MTU};

struct Rig {
    bus: SpisyncBus<FakeModule>,
    fake: FakeModule,
    bufs: Buffers,
}

impl Rig {
    fn new() -> Self {
        let fake = FakeModule::default();
        Rig {
            bus: SpisyncBus::new(fake.clone()),
            fake,
            bufs: Buffers::new(),
        }
    }

    fn log(&self) -> Vec<Vec<u8>> {
        self.fake.master_log()
    }
}

// ---- header codec ---------------------------------------------------------

#[test]
fn header_roundtrips_and_rejects_bad_magic() {
    let h = Header {
        len: 1234,
        traffic: Traffic::AtCmd,
        rx_stall: true,
    };
    let enc = h.encode();
    assert_eq!(enc[0..2], 0x55AA_u16.to_le_bytes());
    assert_eq!(Header::decode(&enc), Some(h));
    let mut bad = enc;
    bad[0] ^= 0xFF;
    assert_eq!(Header::decode(&bad), None);
    // The empty shape [C: SPI_HEADER_INIT(&mh, 0, 0)].
    assert_eq!(Header::EMPTY.encode()[..4], [0xAA, 0x55, 0, 0]);
}

// ---- transactions ---------------------------------------------------------

#[test]
fn simple_at_exchange_clocks_header_plus_payload() {
    let mut rig = Rig::new();
    rig.fake.push(Traffic::AtCmd, b"+W61:1.3.0\r\nOK\r\n");
    let cmd: &[u8] = b"AT\r\n";
    rig.bufs.tx[HEADER_LEN..HEADER_LEN + cmd.len()].copy_from_slice(cmd);
    let (lane, n) = block_on(rig.bus.exchange(
        &mut rig.bufs,
        Some((Traffic::AtCmd, cmd.len())),
        true,
    ))
    .expect("simple AT exchange succeeds");
    assert_eq!((lane, n), (Traffic::AtCmd, 16));
    assert_eq!(
        &rig.bufs.rx[HEADER_LEN..HEADER_LEN + n],
        b"+W61:1.3.0\r\nOK\r\n"
    );
    // The master clocked header + payload, 4-aligned, in the first
    // transfer; the module's 16-byte reply overflows the master's short
    // window (12 clocks), so the tail crosses in a receive-only second
    // leg — exactly the C's SECOND_PART.
    let log = rig.log();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0].len(), (HEADER_LEN + cmd.len() + 3) & !3);
    assert_eq!(
        &log[0][..HEADER_LEN],
        &Header {
            len: 4,
            traffic: Traffic::AtCmd,
            rx_stall: false
        }
        .encode()
    );
    assert_eq!(&log[0][HEADER_LEN..HEADER_LEN + 4], b"AT\r\n");
    assert_eq!(log[1].len(), 0); // receive-only clocks
}

#[test]
fn receive_only_exchange_sends_a_bare_header() {
    let mut rig = Rig::new();
    rig.fake.push(Traffic::AtCmd, b"OK\r\n");
    let (lane, n) = block_on(rig.bus.exchange(&mut rig.bufs, None, true))
        .expect("receive-only exchange succeeds");
    assert_eq!((lane, n), (Traffic::AtCmd, 4));
    assert_eq!(&rig.bufs.rx[HEADER_LEN..HEADER_LEN + 4], b"OK\r\n");
    let log = rig.log();
    assert_eq!(log[0].len(), HEADER_LEN); // bare header only
    assert_eq!(&log[0][..2], 0x55AA_u16.to_le_bytes());
}

#[test]
fn overlong_module_payload_crosses_in_the_second_part() {
    let mut rig = Rig::new();
    let payload: Vec<u8> = (0..300u16).map(|i| (i % 251) as u8).collect();
    rig.fake.push(Traffic::AtCmd, &payload);
    // Tiny master payload: first leg = align4(8 + 2) = 12 clocks, so the
    // module's 300 bytes continue in the second leg.
    rig.bufs.tx[HEADER_LEN..HEADER_LEN + 2].copy_from_slice(b"hi");
    let (lane, n) = block_on(
        rig.bus
            .exchange(&mut rig.bufs, Some((Traffic::AtCmd, 2)), true),
    )
    .expect("overlong module exchange succeeds");
    assert_eq!((lane, n), (Traffic::AtCmd, 300));
    assert_eq!(&rig.bufs.rx[HEADER_LEN..HEADER_LEN + 300], &payload[..]);
    let log = rig.log();
    assert_eq!(log.len(), 2);
    assert_eq!(log[1].len(), 0); // tx side empty in leg 2
}

#[test]
fn peer_rx_stall_suppresses_the_master_payload() {
    let mut rig = Rig::new();
    // First exchange: the module advertises rx_stall.
    rig.fake.push_at_stall("OK\r\n");
    let _ =
        block_on(rig.bus.exchange(&mut rig.bufs, None, true)).expect("stalled exchange succeeds");
    assert!(rig.bus.peer_rx_stalled());

    // Second exchange: sending under stall clocks a BARE header — the
    // payload stays home [C: the rx_stall branch of spi_xfer_one].
    rig.fake.push(Traffic::AtCmd, b"OK\r\n");
    let cmd: &[u8] = b"AT+GMR\r\n";
    rig.bufs.tx[HEADER_LEN..HEADER_LEN + cmd.len()].copy_from_slice(cmd);
    let _ = block_on(
        rig.bus
            .exchange(&mut rig.bufs, Some((Traffic::AtCmd, cmd.len())), true),
    )
    .expect("subsequent exchange succeeds");
    let log = rig.log();
    let stall_xfer = &log[log.len() - 2];
    assert_eq!(stall_xfer.len(), HEADER_LEN); // no payload clocked
    assert!(!rig.bus.peer_rx_stalled()); // cleared by the module's latest header
}

#[test]
fn oversized_master_payload_is_refused_not_truncated() {
    let mut rig = Rig::new();
    let r = block_on(
        rig.bus
            .exchange(&mut rig.bufs, Some((Traffic::AtCmd, MTU + 1)), false),
    );
    assert_eq!(r, Err(Error::Oversized));
}

#[test]
fn bad_module_magic_surfaces_as_bad_header() {
    struct BadMagic;
    impl RawSpi for BadMagic {
        type Error = ();
        async fn txrx(&mut self, _tx: &[u8], rx: &mut [u8]) -> Result<(), ()> {
            rx.fill(0xEE); // garbage, no magic
            Ok(())
        }
        async fn wait_rdy(&mut self) -> Result<(), ()> {
            Ok(())
        }
        async fn wait_hdr_ack(&mut self) -> Result<(), ()> {
            Ok(())
        }
        fn is_ready(&self) -> bool {
            false
        }
        fn set_cs(&mut self, _on: bool) {}
    }
    let mut bus = SpisyncBus::new(BadMagic);
    let mut bufs = Buffers::new();
    assert_eq!(
        block_on(bus.exchange(&mut bufs, None, false)),
        Err(Error::BadHeader)
    );
}
