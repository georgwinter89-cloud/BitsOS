//! bitsmcp (MC-8a): the MCP server as a user-space service, since wave 65 the one remote way into BitsOS
//! (CONFIG.TXT `mcp=service`). It speaks HTTP/1.1 + JSON-RPC with a bearer token inside mutual TLS (the tool
//! names, schemas and answers: `mcp_wire` is the kernel's own code), and reaches the kernel only through the gate `/dev/bitsos/mcp` (`mcp_wire::gate`): the tool list, the
//! token check (the kernel keeps the token), calls of the narrow set (hw_info, metrics, events, the journal,
//! Safe-class ktests, the start's identity) and installer requests (MC-9a: the kernel hands them to bitsinstall,
//! which asks a person or finds a standing grant; EPERM while no installer runs). Every other kernel tool
//! answers with the reason it is not offered. The kernel events of the gate put each call into the journal.
//!
//! `link`: the gate's descriptors (opened as root, before the service gives root up); `tools`: the catalog and
//! the runner over the gate; `serve`: connections, eviction and the request loop (V1's rules);
//! `filter`: the seccomp program the service runs under; `log`: lines into the kernel log. MC-8b: `cert` (self-signed
//! certificates), `keys` (the keys on the stick), `tls` (mutual TLS with pinned keys, the one-time pairing).
#![forbid(unsafe_code)]

pub mod cert;
pub mod filter;
pub mod keys;
pub mod link;
pub mod log;
pub mod serve;
pub mod tls;
pub mod tools;

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// The service's own user (system range; no home, no login): uid and gid.
pub const SERVICE_ID: (u32, u32) = (961, 961);

/// The service's locks guard lists and slots that every holder leaves whole (a push, a retain, a swap); a holder
/// that panicked said so through its panic message, so the next one takes the data as it is.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `lock` for a reader of an RwLock.
pub fn read<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(PoisonError::into_inner)
}

/// `lock` for a writer of an RwLock.
pub fn write<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(PoisonError::into_inner)
}

/// Monotonic nanoseconds since the first call (the service's clock for deadlines).
pub fn now_ns() -> u64 {
    static BASE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    BASE.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}
