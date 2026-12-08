//! The AT command engine over the spisync AT lane — ST's
//! `W61_AT_Common` + `modem_cmd_handler` concepts, translated to one
//! async single-consumer link: send a command, drain exchanges until the
//! terminator, dispatch URCs. Plus the wifi bring-up (`w61_at_sys.c` /
//! `w61_at_wifi.c` sequences) and the AT TCP socket (`w61_at_net.c`:
//! `CIPSTART`/`CIPSEND`/`CIPRECVBUF`/`CIPCLOSE`).
//!
//! Response grammar (the ESP-AT dialect ST ships): lines end `\r\n`;
//! success terminator `\r\nOK\r\n`; failure `\r\nERROR\r\n`; the
//! send-prompt is a bare `>` `[C: MODEM_CMD_DIRECT(">", on_cmd_tx_ready)]`;
//! send completion is a `Recv <n>` line `[C: MODEM_CMD("Recv ",
//! on_cmd_recv)]`; data-available URC `+IPD:<link>,<len>[,...]`
//! `[C: MODEM_CMD_ARGS_MAX("+IPD:", on_cmd_net_data_event)]`; pulled data
//! arrives as `+CIPRECVDATA:<len>,"<ip>",<port>,` + `<len>` raw bytes
//! `[C: on_cmd_pulldata, w61_at_net.c]`.

extern crate alloc;

use alloc::collections::VecDeque;
use alloc::format;

use embassy_time::{Duration, Instant};

use crate::spisync::{Buffers, Error as WireError, RawSpi, SpisyncBus, Traffic, HEADER_LEN};

/// Command timeouts `[C: Conf/w61_driver_config.h W61_*_TIMEOUT]`.
pub const T_SYS: Duration = Duration::from_millis(2000);
pub const T_WIFI: Duration = Duration::from_millis(6000);
pub const T_NET: Duration = Duration::from_millis(6000);
/// Join can take seconds on a real AP (ST layers W61_WIFI_TIMEOUT on a
/// link-up wait; 20 s covers slow APs on the bench).
pub const T_JOIN: Duration = Duration::from_millis(20_000);
/// Reset-to-`ready` `[C: the RST/ready handshake in w61_at_sys.c]`.
pub const T_RESET: Duration = Duration::from_millis(10_000);

/// The AT accumulator: one command's whole response + one pulled socket
/// chunk's binary payload. `CIPRECVBUF` asks for at most [`RECV_CHUNK`]
/// bytes so binary never overflows the window.
pub const RECV_CHUNK: usize = 3584;
const ACC_LEN: usize = RECV_CHUNK + 512;

/// Events parsed out of the stream between/after command responses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Socket `link` has `len` bytes pullable `[C: +IPD: URC]`.
    DataAvailable { link: u8, len: u32 },
    /// Socket `link` closed by the peer (the `<n>,CLOSED` line).
    SocketClosed { link: u8 },
}

/// AT-level errors.
#[derive(Debug, PartialEq, Eq)]
pub enum AtError<E> {
    /// The wire layer failed (see [`WireError`]).
    Wire(WireError<E>),
    /// The command did not terminate in time.
    Timeout,
    /// The module answered `ERROR` (or a busy/refusal line).
    Module,
    /// The response did not fit the accumulator — a caller bug (the
    /// socket pull window makes this unreachable in protocol use).
    Overflow,
}

impl<E> From<WireError<E>> for AtError<E> {
    fn from(e: WireError<E>) -> Self {
        AtError::Wire(e)
    }
}

/// One drain step's outcome.
#[derive(PartialEq, Eq)]
enum Step {
    Done,
    More,
}

/// What ends a command `[C: the modem framework's per-cmd matchers]`.
enum Term {
    /// `\r\nOK\r\n`.
    Ok,
    /// A bare `>` — the CIPSEND data prompt.
    Prompt,
    /// A line containing this text (e.g. `ready`, `Recv `).
    Line(&'static str),
    /// Nothing — absorb-only drains (idle polls, URC collection).
    Never,
}

/// One async AT link over any [`RawSpi`].
pub struct AtLink<B: RawSpi> {
    bus: SpisyncBus<B>,
    bufs: Buffers,
    events: VecDeque<Event>,
    acc: [u8; ACC_LEN],
    acc_len: usize,
}

impl<B: RawSpi> AtLink<B> {
    pub fn new(raw: B) -> Self {
        AtLink {
            bus: SpisyncBus::new(raw),
            bufs: Buffers::new(),
            events: VecDeque::new(),
            acc: [0; ACC_LEN],
            acc_len: 0,
        }
    }

    /// Drain queued events (the socket owner polls this between uses).
    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// One non-blocking receive-only exchange: whatever the module had
    /// pending lands in the accumulator and its URCs become events. The
    /// poll-style contract for idle owners (the Link adapter): never
    /// waits for the module, never disturbs an in-flight command.
    pub async fn poll_idle(&mut self) -> Result<(), AtError<B::Error>> {
        self.acc_len = 0;
        let (_, n) = self.bus.exchange(&mut self.bufs, None, false).await?;
        if n > 0 {
            self.absorb(n, &Term::Never)?;
        }
        Ok(())
    }

    // ---- the engine ---------------------------------------------------------

    /// Send `cmd` on the AT lane and drain exchanges until `term`
    /// matches. Resolves with the accumulated response bytes (everything
    /// received, minus nothing — the caller parses what it needs).
    async fn command_until(
        &mut self,
        cmd: &str,
        term: Term,
        timeout: Duration,
    ) -> Result<&[u8], AtError<B::Error>> {
        let deadline = Instant::now() + timeout;
        self.acc_len = 0;
        if !cmd.is_empty() {
            // The send transaction itself usually carries the response
            // (full-duplex): absorb before draining more.
            let n = self.send_frame(cmd.as_bytes()).await?;
            if self.absorb(n, &term)? == Step::Done {
                return Ok(&self.acc[..self.acc_len]);
            }
        }

        loop {
            // Drain further exchanges (long responses, late URC frames).
            let (_, n) = match self.bus.exchange(&mut self.bufs, None, true).await {
                Ok(r) => r,
                Err(crate::spisync::Error::Timeout("txn-ready")) if Instant::now() < deadline => {
                    continue
                }
                Err(e) => return Err(e.into()),
            };
            if n > 0 && self.absorb(n, &term)? == Step::Done {
                return Ok(&self.acc[..self.acc_len]);
            }
            if Instant::now() >= deadline {
                return Err(AtError::Timeout);
            }
        }
    }

    /// Append the exchange's payload to the accumulator, scan events,
    /// check the terminator. `Step::Done` = terminated (the response is
    /// `acc[..acc_len]`, re-borrowed by the caller).
    fn absorb(&mut self, n: usize, term: &Term) -> Result<Step, AtError<B::Error>> {
        let payload = &self.bufs.rx[HEADER_LEN..HEADER_LEN + n];
        if self.acc_len + payload.len() > ACC_LEN {
            return Err(AtError::Overflow);
        }
        let base = self.acc_len;
        self.acc[base..base + payload.len()].copy_from_slice(payload);
        self.acc_len = base + payload.len();
        let _ = self.scan_events();
        match self.check_term(term) {
            Some(true) => Ok(Step::Done),
            Some(false) => Err(AtError::Module),
            None => Ok(Step::More),
        }
    }

    /// A plain command: until `OK` (or `ERROR`).
    pub async fn command(
        &mut self,
        cmd: &str,
        timeout: Duration,
    ) -> Result<&[u8], AtError<B::Error>> {
        self.command_until(cmd, Term::Ok, timeout).await
    }

    /// Raw payload on the AT lane (the CIPSEND data phase carries no
    /// response semantics of its own). Resolves with the payload length
    /// the module sent in the same full-duplex transaction.
    async fn send_frame(&mut self, payload: &[u8]) -> Result<usize, AtError<B::Error>> {
        self.bufs.tx[HEADER_LEN..HEADER_LEN + payload.len()].copy_from_slice(payload);
        // A stalled peer keeps the payload: retry until it clears
        // `[C: the txbuf retention branch]`.
        let deadline = Instant::now() + T_SYS;
        loop {
            let (_, n) = self
                .bus
                .exchange(&mut self.bufs, Some((Traffic::AtCmd, payload.len())), false)
                .await?;
            if !self.bus.peer_rx_stalled() {
                return Ok(n);
            }
            if Instant::now() >= deadline {
                return Err(AtError::Timeout);
            }
        }
    }

    /// `Some(ok)` when the terminator matched, `Some(false)` on ERROR,
    /// `None` to keep draining.
    fn check_term(&self, term: &Term) -> Option<bool> {
        let acc = &self.acc[..self.acc_len];
        if find(acc, b"\r\nERROR\r\n").is_some() {
            return Some(false);
        }
        let hit = match term {
            Term::Ok => find(acc, b"\r\nOK\r\n").is_some(),
            Term::Prompt => acc.contains(&b'>'),
            Term::Line(s) => find(acc, s.as_bytes()).is_some(),
            Term::Never => false,
        };
        if hit {
            Some(true)
        } else {
            None
        }
    }

    /// Pull `+IPD:` and close events out of the accumulator.
    fn scan_events(&mut self) -> Option<AtError<B::Error>> {
        let mut i = 0;
        while let Some(pos) = find(&self.acc[i..self.acc_len], b"+IPD:") {
            let line_start = i + pos;
            let line_end = self.acc[..self.acc_len][line_start..]
                .iter()
                .position(|&b| b == b'\n')
                .map(|p| line_start + p + 1)
                .unwrap_or(self.acc_len);
            let line = core::str::from_utf8(&self.acc[line_start..line_end]).unwrap_or("");
            // +IPD:<link>,<len>[,...]
            if let Some(rest) = line.strip_prefix("+IPD:") {
                let mut it = rest.trim().split(',');
                if let (Some(l), Some(n)) = (it.next(), it.next()) {
                    if let (Ok(link), Ok(len)) = (l.trim().parse::<u8>(), n.trim().parse::<u32>()) {
                        self.events.push_back(Event::DataAvailable { link, len });
                    }
                }
            }
            i = line_end;
            if i >= self.acc_len {
                break;
            }
        }
        // "<n>,CLOSED" lines.
        let mut i = 0;
        while let Some(pos) = find(&self.acc[i..self.acc_len], b",CLOSED") {
            let line_start = self.acc[..i + pos]
                .iter()
                .rposition(|&b| b == b'\n')
                .map(|p| p + 1)
                .unwrap_or(0);
            if let Ok(line) = core::str::from_utf8(&self.acc[line_start..i + pos]) {
                if let Ok(link) = line.trim().parse::<u8>() {
                    self.events.push_back(Event::SocketClosed { link });
                }
            }
            i += pos + 7;
            if i >= self.acc_len {
                break;
            }
        }
        None
    }

    // ---- bring-up + join ------------------------------------------------------

    /// The `AT` sync probe, retried — the C's init does the same dance
    /// around the module's boot.
    pub async fn sync(&mut self, attempts: u32) -> bool {
        for _ in 0..attempts {
            if self.command("AT\r\n", T_SYS).await.is_ok() {
                return true;
            }
        }
        false
    }

    /// Full reset: `AT+RST` then wait for the `ready` line
    /// `[C: w61_at_sys.c RST + w61_at_common.c's on_cmd_ready]`.
    pub async fn reset(&mut self) -> Result<(), AtError<B::Error>> {
        self.command_until("AT+RST\r\n", Term::Line("ready"), T_RESET)
            .await
            .map(|_| ())
    }

    /// Station mode + join + wait for got-IP
    /// `[C: W61_WiFi_Station_Start + W61_WiFi_Connect + GetState]`.
    pub async fn join(&mut self, ssid: &str, pass: &str) -> Result<(), AtError<B::Error>> {
        self.command("AT+CWMODE=1,0\r\n", T_WIFI).await?;
        let cmd = format!("AT+CWJAP=\"{ssid}\",\"{pass}\"\r\n");
        self.command(&cmd, T_JOIN).await?;
        // CWJAP's OK can precede DHCP — poll to state 2 (got IP)
        // [C: W61_WIFI_STATE_STA_GOT_IP = 2, w61_at_api.h].
        let deadline = Instant::now() + T_JOIN;
        loop {
            let resp = self.command("AT+CWSTATE?\r\n", T_SYS).await?;
            if find(resp, b"+CWSTATE:2").is_some() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(AtError::Timeout);
            }
        }
    }

    // ---- the AT TCP socket ------------------------------------------------------

    /// Enable multi-connection mode (`AT+CIPMUX=1`) and passive socket
    /// receive mode (`AT+CIPRECVMODE=1`) before opening link-indexed sockets.
    pub async fn net_init(&mut self) -> Result<(), AtError<B::Error>> {
        self.command("AT+CIPMUX=1\r\n", T_NET).await?;
        self.command("AT+CIPRECVMODE=1\r\n", T_NET).await?;
        Ok(())
    }

    /// Query station IP configuration (`AT+CIPSTA?`) for diagnostics.
    pub async fn ip_info(&mut self) -> Result<&[u8], AtError<B::Error>> {
        self.command("AT+CIPSTA?\r\n", T_SYS).await
    }

    /// Open client socket `link` `[C: W61_Net_StartClientConnection —
    /// AT+CIPSTART=<link>,"TCP"|"SSL","<host>",<port>,<keepalive>,,<t>]`.
    pub async fn socket_connect(
        &mut self,
        link: u8,
        host: &str,
        port: u16,
        tls: bool,
        keepalive_s: u16,
    ) -> Result<(), AtError<B::Error>> {
        let proto = if tls { "SSL" } else { "TCP" };
        let t_ms = T_NET.as_millis() as u16;
        let cmd =
            format!("AT+CIPSTART={link},\"{proto}\",\"{host}\",{port},{keepalive_s},,{t_ms}\r\n");
        self.command(&cmd, T_NET).await.map(|_| ())
    }

    /// Send `data` on `link` — the CIPSEND prompt dance
    /// `[C: W61_AT_Common_SendData: cmd → '>' → raw → "Recv <n>"]`. The
    /// payload transaction often carries the `Recv` reply full-duplex;
    /// only drain further when it did not.
    pub async fn socket_send(&mut self, link: u8, data: &[u8]) -> Result<(), AtError<B::Error>> {
        let cmd = format!("AT+CIPSEND={link},{}\r\n", data.len());
        self.command_until(&cmd, Term::Prompt, T_NET).await?;
        let n = self.send_frame(data).await?;
        self.acc_len = 0;
        if self.absorb(n, &Term::Line("Recv "))? == Step::Done {
            return Ok(());
        }
        self.command_until("", Term::Line("Recv "), T_NET)
            .await
            .map(|_| ())
    }

    /// Pull pending bytes on `link` into `out` (0 when nothing pending).
    /// Poll [`Event::DataAvailable`] between sends to know when to call.
    pub async fn socket_recv(
        &mut self,
        link: u8,
        out: &mut [u8],
    ) -> Result<usize, AtError<B::Error>> {
        let want = out.len().min(RECV_CHUNK);
        let cmd = format!("AT+CIPRECVDATA={link},{want}\r\n");
        let resp = self.command(&cmd, T_NET).await?;
        copy_recvd_data(resp, out).ok_or(AtError::Module)
    }

    /// Close `link` `[C: AT+CIPCLOSE=<link>]`.
    pub async fn socket_close(&mut self, link: u8) -> Result<(), AtError<B::Error>> {
        let cmd = format!("AT+CIPCLOSE={link}\r\n");
        self.command(&cmd, T_NET).await.map(|_| ())
    }
}

/// Extract the binary payload from a `+CIPRECVDATA:<len>,<payload>` (real
/// ST67W61M1) or `+CIPRECVDATA:<len>,"<ip>",<port>,<payload>` response
/// into `out`. Public for tests and diagnostics (pure).
pub fn copy_recvd_data(resp: &[u8], out: &mut [u8]) -> Option<usize> {
    let start = find(resp, b"+CIPRECVDATA:")? + b"+CIPRECVDATA:".len();
    let rest = &resp[start..];
    let comma1 = rest.iter().position(|&b| b == b',')?;
    let len: usize = core::str::from_utf8(&rest[..comma1])
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let after_len = comma1 + 1;
    let idx = if rest.get(after_len) == Some(&b'"') {
        // Optional `"<ip>",<port>,` prefix (ESP-AT / host-test form).
        if let Some(q_end) = rest[after_len + 1..].iter().position(|&b| b == b'"') {
            let after_ip = after_len + 1 + q_end + 1;
            if rest.get(after_ip) == Some(&b',') {
                if let Some(c_port) = rest[after_ip + 1..].iter().position(|&b| b == b',') {
                    let cand = after_ip + 1 + c_port + 1;
                    if cand + len <= rest.len() {
                        cand
                    } else {
                        after_len
                    }
                } else {
                    after_len
                }
            } else {
                after_len
            }
        } else {
            after_len
        }
    } else {
        after_len
    };
    let payload = &rest[idx..idx + len.min(rest.len().saturating_sub(idx))];
    let n = payload.len().min(out.len());
    out[..n].copy_from_slice(&payload[..n]);
    Some(n)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}
