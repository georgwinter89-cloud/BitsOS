//! The system's commit as MM installs it in the kernel (`vfs::pool::Commit`), held to a limit the test sets: the
//! tmpfs pools' system level without the kernel. Each test binary is a process of its own, so the limit is its own.

use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

struct Room;

static ROOM: Room = Room;
static LIMIT: AtomicU64 = AtomicU64::new(u64::MAX);
static INSTALLED: Once = Once::new();

impl vfs::pool::Commit for Room {
    fn charge(&self, n: u64) -> bool {
        vfs::pool::system_used().saturating_add(n) <= LIMIT.load(Ordering::SeqCst)
    }
    fn uncharge(&self, _n: u64) {}
}

/// The pages tmpfs data and metadata may hold from now on (None: no limit).
pub fn set_limit(pages: Option<u64>) {
    INSTALLED.call_once(|| vfs::pool::set_commit(&ROOM));
    LIMIT.store(pages.unwrap_or(u64::MAX), Ordering::SeqCst);
}
