//! Host tests for the AT engine: full scripted conversations with the
//! fake module — sync, reset, join-to-got-IP, and the socket lifecycle
//! (connect, the CIPSEND prompt dance, +IPD-driven pull, close), plus
//! the error paths.

use futures::executor::block_on;
use w61::at::{AtError, AtLink, Event};
use w61::fake::FakeModule;

fn link() -> (AtLink<FakeModule>, FakeModule) {
    let fake = FakeModule::default();
    (AtLink::new(fake.clone()), fake)
}

#[test]
fn sync_succeeds_on_ok() {
    let (mut at, fake) = link();
    fake.push_at("\r\nOK\r\n");
    assert!(block_on(at.sync(3)));
    // The master sent exactly "AT\r\n" on the AT lane.
    let log = fake.master_log();
    assert_eq!(&log[0][8..12], b"AT\r\n");
}

#[test]
fn sync_fails_after_attempts_when_module_errors() {
    let (mut at, fake) = link();
    for _ in 0..3 {
        fake.push_at("\r\nERROR\r\n");
    }
    assert!(!block_on(at.sync(3)));
}

#[test]
fn reset_waits_for_ready() {
    let (mut at, fake) = link();
    fake.push_at("ready\r\r\n");
    fake.push_at("\r\nOK\r\n");
    assert_eq!(block_on(at.reset()), Ok(()));
}

#[test]
fn join_runs_the_full_sequence_to_got_ip() {
    let (mut at, fake) = link();
    fake.push_at("\r\nOK\r\n"); // CWMODE=1,0
    fake.push_at("WIFI CONNECTED\r\r\n\r\nOK\r\n"); // CWJAP
    fake.push_at("+CWSTATE:3,\"ssid\",5,6\r\r\n\r\nOK\r\n"); // still connecting
    fake.push_at("+CWSTATE:2,\"ssid\",5,6\r\r\n\r\nOK\r\n"); // got IP
    assert_eq!(block_on(at.join("bench", "benchpass")), Ok(()));
    // The join command carried the credentials, ESP-AT quoted form.
    let log = fake.master_log();
    let joined = log
        .iter()
        .find(|f| {
            core::str::from_utf8(&f[8..])
                .map(|t| t.contains("AT+CWJAP=\"bench\""))
                .unwrap_or(false)
        })
        .expect("AT+CWJAP command logged");
    let text = core::str::from_utf8(&joined[8..]).expect("CWJAP frame is valid UTF-8");
    assert!(text.starts_with("AT+CWJAP=\"bench\",\"benchpass\"\r\n"));
}

#[test]
fn join_error_propagates_as_module() {
    let (mut at, fake) = link();
    fake.push_at("\r\nOK\r\n"); // CWMODE
    fake.push_at("+CWJAP:1\r\r\n\r\nERROR\r\n"); // join refused
    assert_eq!(block_on(at.join("bench", "wrong")), Err(AtError::Module));
}

#[test]
fn socket_lifecycle_connect_send_recv_close() {
    let (mut at, fake) = link();
    // connect
    fake.push_at("\r\nOK\r\n");
    assert_eq!(
        block_on(at.socket_connect(0, "10.1.1.10", 1883, false, 60)),
        Ok(())
    );
    let log = fake.master_log();
    let start = log
        .iter()
        .position(|f| f.windows(11).any(|w| w == b"AT+CIPSTART".as_slice()))
        .expect("AT+CIPSTART command logged");
    let cmd = core::str::from_utf8(&log[start][8..]).expect("CIPSTART frame is valid UTF-8");
    assert!(cmd.starts_with("AT+CIPSTART=0,\"TCP\",\"10.1.1.10\",1883,60,"));

    // send: prompt, then payload, then Recv
    fake.push_at("\r\nOK\r\n> "); // CIPSEND -> '>'
    fake.push_at("\r\nOK\r\nRecv 12\r\n"); // after payload... (script order: engine drains)
                                           // NOTE: '>' terminates the CIPSEND wait; the payload frame comes next;
                                           // then the engine drains until "Recv 12".
    assert_eq!(block_on(at.socket_send(0, b"hello-mqtt!!")), Ok(()));
    let log = fake.master_log();
    let payload_frame = &log[log.len() - 2];
    assert_eq!(&payload_frame[8..8 + 12], b"hello-mqtt!!");

    // URC + pull: the +IPD frame rides a stray OK-terminated exchange;
    // the engine only scans during commands, so a no-op drains it.
    fake.push_at("\r\n+IPD:0,16\r\r\n\r\nOK\r\n");
    block_on(at.command("AT\r\n", w61::at::T_SYS)).expect("AT command succeeds");
    let mut ev = None;
    while let Some(e) = at.poll_event() {
        if matches!(e, Event::DataAvailable { .. }) {
            ev = Some(e);
        }
    }
    assert_eq!(ev, Some(Event::DataAvailable { link: 0, len: 16 }));

    fake.push_at("+CIPRECVDATA:16,\"10.1.1.10\",1883,CONNACK-payload-16\r\n\r\nOK\r\n");
    let mut out = [0u8; 64];
    let n = block_on(at.socket_recv(0, &mut out)).expect("socket_recv succeeds");
    assert_eq!(n, 16);
    assert_eq!(&out[..7], b"CONNACK");

    // close
    fake.push_at("0,CLOSED\r\r\n\r\nOK\r\n");
    assert_eq!(block_on(at.socket_close(0)), Ok(()));
    let mut closed = false;
    while let Some(e) = at.poll_event() {
        if matches!(e, Event::SocketClosed { link: 0 }) {
            closed = true;
        }
    }
    assert!(closed);
}

#[test]
fn recv_parses_binary_payload_with_commas_and_quotes() {
    let resp = b"+CIPRECVDATA:5,\"10.1.1.10\",1883,a,b\"c\r\n\r\nOK\r\n";
    let mut out = [0u8; 8];
    assert_eq!(w61::at::copy_recvd_data(resp, &mut out), Some(5));
    assert_eq!(&out[..5], b"a,b\"c");
}

#[test]
fn send_error_path() {
    let (mut at, fake) = link();
    fake.push_at("\r\nERROR\r\n"); // CIPSEND refused (link not open)
    assert_eq!(block_on(at.socket_send(3, b"x")), Err(AtError::Module));
}

#[test]
fn recv_parses_st67w61m1_direct_len_payload_and_zero_len() {
    let resp = b"+CIPRECVDATA:4,\x20\x02\x00\x00\r\n\r\nOK\r\n";
    let mut out = [0u8; 8];
    assert_eq!(w61::at::copy_recvd_data(resp, &mut out), Some(4));
    assert_eq!(&out[..4], &[0x20, 0x02, 0x00, 0x00]);

    let empty = b"+CIPRECVDATA:0,\r\n\r\nOK\r\n";
    assert_eq!(w61::at::copy_recvd_data(empty, &mut out), Some(0));
}
