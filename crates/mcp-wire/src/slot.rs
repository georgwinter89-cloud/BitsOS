//! A connection's place in the server, the same rule in the kernel's server and in bitsmcp: its state and since
//! when it is in it. A connection may give way (be evicted) while it is idle between requests, while it is new and
//! silent, and while a request's head is still coming (the token is not checked yet: a peer without the token must
//! not hold a place). Once the head is accepted it is busy until answered.

use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

pub const NEW: u8 = 0;
pub const IDLE: u8 = 1;
pub const HEAD: u8 = 2;
pub const BUSY: u8 = 3;
pub const EVICTED: u8 = 4;

/// Moves `state` to `to` unless the acceptor evicted the connection first (then false). On the way it stores `now`,
/// when given, as the time the connection entered its state.
pub fn enter(state: &AtomicU8, last_ns: &AtomicU64, to: u8, now: Option<u64>) -> bool {
    let mut s = state.load(Ordering::Acquire);
    loop {
        if s == EVICTED {
            return false;
        }
        if s == to {
            return true;
        }
        if let Some(n) = now {
            last_ns.store(n, Ordering::Release);
        }
        match state.compare_exchange(s, to, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(now) => s = now,
        }
    }
}
