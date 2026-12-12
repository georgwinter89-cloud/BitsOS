//! W53 FS: the items a drain has popped and is dropping right now, so `expedite` can wait for them too.
//!
//! A drain pops a batch under `mm.grace` and drops it after the lock is released (so the queue lock is held only
//! to pop). Until this file, an `expedite` on another thread that came in between found the queue empty (or
//! `WAITING` already at 0) and returned while the batch was still being dropped: "freed when the call returns" was
//! false for everything another thread had popped (host test `fs5_tests::truncate_keeps_pinned_pages_alive`, red
//! under the gate's parallel tests; `invalidate_range` and `drop_caches` rely on the same promise).
//!
//! `RELEASING` counts the holders of popped, not yet dropped items (and freers that drop an item they could not
//! queue). It is raised before the items leave `WAITING`, so a reader that sees `WAITING` fall also sees the
//! holder. An expediter announces itself in `EXPEDITING` before its own drain and, after it, waits until
//! `RELEASING` is 0; plain drains that start while one is announced leave the queue alone (`try_enter`), so
//! nothing it has to wait for can start after it, the count only falls and the wait cannot be starved. The order
//! of the two announcements is the Dekker pattern (both SeqCst): either the drain sees the expediter and steps
//! back, or the expediter sees the drain and waits for it.

use core::sync::atomic::{AtomicU64, Ordering::SeqCst};

static RELEASING: AtomicU64 = AtomicU64::new(0);
static EXPEDITING: AtomicU64 = AtomicU64::new(0);

/// One holder of popped items; the count falls when it is dropped (after the items were).
pub(in crate::grace) struct Releasing(());

impl Drop for Releasing {
    fn drop(&mut self) {
        RELEASING.fetch_sub(1, SeqCst);
    }
}

/// For a holder that must drop what it has whatever waits (an expediter's own drain, a freer that could not
/// queue its item).
pub(in crate::grace) fn enter() -> Releasing {
    RELEASING.fetch_add(1, SeqCst);
    Releasing(())
}

/// For a plain drain: None while an expediter waits for the holders to finish (the drain then pops nothing;
/// the expediter drains after its wait).
pub(in crate::grace) fn try_enter() -> Option<Releasing> {
    if EXPEDITING.load(SeqCst) != 0 {
        return None;
    }
    let g = enter();
    if EXPEDITING.load(SeqCst) != 0 {
        return None;
    }
    Some(g)
}

/// Whether nobody holds popped items (read after `WAITING`).
pub(in crate::grace) fn idle() -> bool {
    RELEASING.load(SeqCst) == 0
}

/// An expediter from `announce` until dropped: plain drains step back meanwhile.
pub(in crate::grace) struct Expediting(());

impl Drop for Expediting {
    fn drop(&mut self) {
        EXPEDITING.fetch_sub(1, SeqCst);
    }
}

/// Announces an expediter before its own drain: a plain drain that starts afterwards pops nothing, so what is
/// still queued is either drained by an expediter or held by a drain that started before (`wait_idle`).
pub(in crate::grace) fn announce() -> Expediting {
    EXPEDITING.fetch_add(1, SeqCst);
    Expediting(())
}

impl Expediting {
    /// Waits until no holder is left (after the expediter's own drain). False when that took longer than
    /// `grace::WAIT_NS` (a holder that drops a large item, or the caller itself inside a drop it holds: an
    /// allocation made by a drop that `expedite`s; the caller's budget is spent then, as for a grace period).
    pub(in crate::grace) fn wait_idle(&self) -> bool {
        super::super::spin_until(idle)
    }
}
