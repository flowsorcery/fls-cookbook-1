//! The host-only scripted module — the module side of spisync for tests
//! (the nodes-io `fake` precedent: never shipped in firmware, enabled by
//! the `fake` feature as a dev-dependency).

// The fake is host-only: link std explicitly under the no_std crate.
extern crate std;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::vec::Vec;

use crate::spisync::{Header, RawSpi, Traffic, HEADER_LEN};

/// One scripted module transmission.
#[derive(Clone)]
pub struct Frame {
    pub traffic: Traffic,
    pub payload: Vec<u8>,
    pub rx_stall: bool,
}

#[derive(Default)]
struct Inner {
    script: VecDeque<Frame>,
    master_log: Vec<Vec<u8>>,
    /// which txrx call inside the CURRENT transaction (0 = first part)
    leg: usize,
}

impl Inner {
    fn push(&mut self, traffic: Traffic, payload: &[u8], rx_stall: bool) {
        self.script.push_back(Frame {
            traffic,
            payload: payload.to_vec(),
            rx_stall,
        });
    }
}

/// The shared fake: the bus owns one handle; the test holds the other to
/// script and inspect.
#[derive(Clone, Default)]
pub struct FakeModule {
    inner: Rc<RefCell<Inner>>,
}

impl FakeModule {
    /// Queue one module frame (AT text on the AT lane by default).
    pub fn push(&self, traffic: Traffic, payload: &[u8]) {
        self.inner.borrow_mut().push(traffic, payload, false);
    }

    /// Queue one AT-lane text frame (the common case).
    pub fn push_at(&self, text: &str) {
        self.push(Traffic::AtCmd, text.as_bytes());
    }

    /// Queue an AT-lane frame that also advertises RX-stall.
    pub fn push_at_stall(&self, text: &str) {
        self.inner
            .borrow_mut()
            .push(Traffic::AtCmd, text.as_bytes(), true);
    }

    /// Everything the master clocked out, one entry per txrx call.
    pub fn master_log(&self) -> Vec<Vec<u8>> {
        self.inner.borrow().master_log.clone()
    }
}

impl RawSpi for FakeModule {
    type Error = ();

    async fn txrx(&mut self, tx: &[u8], rx: &mut [u8]) -> Result<(), ()> {
        let mut me = self.inner.borrow_mut();
        me.master_log.push(tx.to_vec());
        // A poll with nothing scripted answers an EMPTY AT frame — what
        // the real module does when it has nothing to say.
        let frame = me.script.front().cloned().unwrap_or(Frame {
            traffic: Traffic::AtCmd,
            payload: Vec::new(),
            rx_stall: false,
        });
        // Where this leg's window begins in the module's message: leg 0
        // at 0; leg 1 right after the master's first transfer length.
        let start = if me.leg == 0 {
            0
        } else {
            me.master_log[me.master_log.len() - 2].len()
        };
        let hdr = Header {
            len: frame.payload.len() as u16,
            traffic: frame.traffic,
            rx_stall: frame.rx_stall,
        };
        for abs in 0..HEADER_LEN + frame.payload.len() {
            let byte = if abs < HEADER_LEN {
                hdr.encode()[abs]
            } else {
                frame.payload[abs - HEADER_LEN]
            };
            if abs >= start && abs - start < rx.len() {
                rx[abs - start] = byte;
            }
        }
        me.leg += 1;
        if start + rx.len() >= HEADER_LEN + frame.payload.len() {
            me.script.pop_front();
            me.leg = 0;
        }
        Ok(())
    }

    async fn wait_rdy(&mut self) -> Result<(), ()> {
        Ok(()) // scripted data is always ready
    }

    async fn wait_hdr_ack(&mut self) -> Result<(), ()> {
        Ok(()) // the fake acks immediately
    }

    fn is_ready(&self) -> bool {
        false
    }

    fn set_cs(&mut self, _on: bool) {}
}
