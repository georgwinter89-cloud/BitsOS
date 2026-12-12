//! One hash bucket (Linux `struct futex_hash_bucket`, cache-line aligned as there, kernel/futex/futex.h:151): its
//! waiters under a spin lock, and how many waiters it has or are on their way in (`futex_hb_waiters_pending`,
//! futex.h:345-367), so a FUTEX_WAKE with nobody waiting skips the lock (waitwake.c:201-203).
//!
//! The count against lost wake-ups (Linux's ordering comment, waitwake.c:83-84): a waiter raises it before it takes
//! the lock and reads the word, with a full fence between (`arrive`); a waker reads it after its store to the word,
//! with a full fence between (`pending`). Either the waker sees the waiter counted, or the waiter's read of the
//! word sees the waker's store and does not sleep. A waiter that does not queue after all lowers it again
//! (`Arrival`'s drop); every entry taken off lowers it under the lock (`left`). A requeue raises the target's count
//! before it locks both buckets and moves entries over (requeue.c:87/475), so a wake on the target never skips
//! waiters on their way there.

use super::FEntry;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering, fence};
use ksync::{SpinLock, SpinLockGuard};

#[repr(align(64))]
pub(crate) struct Bucket {
    waiters: AtomicUsize,
    q: SpinLock<Vec<FEntry>>,
}

impl Bucket {
    pub(crate) fn new() -> Bucket {
        Bucket { waiters: AtomicUsize::new(0), q: SpinLock::named("futex.bucket", Vec::new()) }
    }
    pub(crate) fn lock(&self) -> SpinLockGuard<'_, Vec<FEntry>> {
        self.q.lock()
    }
    pub(crate) fn try_lock(&self) -> Option<SpinLockGuard<'_, Vec<FEntry>>> {
        self.q.try_lock()
    }
    /// A waiter (or a requeue's waiters) on its way in: counted before the lock and the word's read
    /// (`futex_q_lock`: `futex_hb_waiters_inc` with its barrier).
    pub(crate) fn arrive(&self) -> Arrival<'_> {
        self.waiters.fetch_add(1, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        Arrival { b: self, queued: false }
    }
    /// `n` entries were moved in by a requeue (both locks held; the requeue's own `arrive` covers the moment).
    pub(crate) fn came(&self, n: usize) {
        self.waiters.fetch_add(n, Ordering::SeqCst);
    }
    /// `n` entries were taken off (woken, moved away, or taken off by their own waiter).
    pub(crate) fn left(&self, n: usize) {
        self.waiters.fetch_sub(n, Ordering::Release);
    }
    /// `futex_hb_waiters_pending`: after the caller's store to the word, whether anyone waits or is on the way.
    pub(crate) fn pending(&self) -> bool {
        fence(Ordering::SeqCst);
        self.waiters.load(Ordering::SeqCst) != 0
    }
}

/// A waiter between `arrive` and its entry in the bucket: when it does not queue after all (a changed word, a
/// fault, no room yet), the drop takes it off the count again (`futex_q_unlock`).
pub(crate) struct Arrival<'a> {
    b: &'a Bucket,
    queued: bool,
}

impl Arrival<'_> {
    /// Its entry is in the bucket: the count is the entry's from now on.
    pub(crate) fn queued(&mut self) {
        self.queued = true;
    }
}

impl Drop for Arrival<'_> {
    fn drop(&mut self) {
        if !self.queued {
            self.b.left(1);
        }
    }
}
