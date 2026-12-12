//! Plain pairings per peer address (MC-10, audit point 4). Before the first pairing a plain `bitsos/pair` holds a
//! place and a gate session while the kernel judges its token, and a wrong token holds them `AUTH_FAIL_NS` longer.
//! So one address has at most one plain pairing at a time, and after a wrong token it waits that long again before
//! its next: a host that loops wrong pairings holds at most one place about half the time, and a pairing from
//! another address finds a place and a session.

use mcp_wire::gate::AUTH_FAIL_NS;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

/// While a pairing runs its entry's time is this (it ends when the seat is given back).
const RUNNING: u64 = u64::MAX;

/// The addresses with a plain pairing running, or kept back until a time after a wrong token. Only addresses of
/// the last moments are here: an entry whose time passed goes at the next `take`.
#[derive(Default)]
pub struct Seats {
    held: Mutex<Vec<(IpAddr, u64)>>,
}

/// The one plain pairing an address may have now; given back on drop.
pub struct Seat {
    seats: Arc<Seats>,
    ip: IpAddr,
    failed: bool,
}

impl Seats {
    /// The seat for `ip`, or None while it has one or is kept back after a wrong token.
    pub fn take(self: &Arc<Self>, ip: IpAddr, now: u64) -> Option<Seat> {
        let mut held = crate::lock(&self.held);
        held.retain(|&(_, until)| until > now);
        if held.iter().any(|&(i, _)| i == ip) {
            return None;
        }
        held.push((ip, RUNNING));
        Some(Seat { seats: self.clone(), ip, failed: false })
    }
}

impl Seat {
    /// The kernel refused the pairing's token: from now the address waits `AUTH_FAIL_NS` before its next (set
    /// before the 401 goes out, so a client that read it is kept back).
    pub fn failed(&mut self) {
        let until = crate::now_ns().saturating_add(AUTH_FAIL_NS);
        let mut held = crate::lock(&self.seats.held);
        if let Some(e) = held.iter_mut().find(|(i, t)| *i == self.ip && *t == RUNNING) {
            e.1 = until;
            self.failed = true;
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        if !self.failed {
            crate::lock(&self.seats.held).retain(|&(i, until)| !(i == self.ip && until == RUNNING));
        }
    }
}
