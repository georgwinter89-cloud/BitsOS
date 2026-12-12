//! The ready list and the harvest of an epoll_wait (Linux `ep->rdllist` with `ep_events_available` and
//! `ep_send_events`, linux-7.3.1/fs/eventpoll.c:615 and :1720).
//!
//! The list's length is published beside it (`ReadyList::len`, written under its lock by every guard's drop), so
//! an epoll_wait asks "anything there?" without the lock and without switching interrupts off, as
//! `ep_events_available` reads the list head. The harvest keeps its transfer list and its per-item answers on the
//! stack (`Spill`), as Linux's `txlist` is: no heap call per epoll_wait while the list is short.

use super::{EpInner, EpItem, EventSink, EPOLLET, EPOLLONESHOT, IDLE, PRIVATE, SCAN};
use crate::poll::Events;
use crate::Errno;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicUsize, Ordering};
use ksync::{IrqSpinLock, IrqSpinLockGuard};
use uapi::errno::*;

/// `ep->rdllist` under `ep->lock` (an IRQ lock: callbacks may run in a hard interrupt), and its length.
pub(super) struct ReadyList {
    list: IrqSpinLock<VecDeque<Arc<EpItem>>>,
    len: AtomicUsize,
}

impl ReadyList {
    pub(super) const fn new() -> Self {
        ReadyList { list: IrqSpinLock::named("vfs.epoll.ready", VecDeque::new()), len: AtomicUsize::new(0) }
    }
    pub(super) fn lock(&self) -> ReadyGuard<'_> {
        ReadyGuard { g: self.list.lock(), len: &self.len }
    }
    /// Items queued, read without the lock: a callback's push is seen by the waiter's look after the wake (the
    /// guard publishes the length before the lock goes, the wake comes after it).
    pub(super) fn len(&self) -> usize {
        self.len.load(Ordering::SeqCst)
    }
}

/// The ready list while its lock is held; publishes the length when it goes.
pub(super) struct ReadyGuard<'a> {
    g: IrqSpinLockGuard<'a, VecDeque<Arc<EpItem>>>,
    len: &'a AtomicUsize,
}

impl Deref for ReadyGuard<'_> {
    type Target = VecDeque<Arc<EpItem>>;
    fn deref(&self) -> &Self::Target {
        &self.g
    }
}

impl DerefMut for ReadyGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.g
    }
}

impl Drop for ReadyGuard<'_> {
    fn drop(&mut self) {
        self.len.store(self.g.len(), Ordering::SeqCst);
    }
}

/// How many entries a harvest keeps on the stack: a buffer size, never a limit (past it the list goes on in heap
/// memory). Linux's `txlist` is a list head on the stack; 32 covers the usual harvest of a few ready files.
const ON_STACK: usize = 32;

/// A list kept in place up to `N` entries and on the heap past that.
pub(super) struct Spill<T, const N: usize> {
    head: [Option<T>; N],
    len: usize,
    more: Vec<T>,
}

impl<T, const N: usize> Spill<T, N> {
    pub(super) fn new() -> Self {
        Spill { head: [const { None }; N], len: 0, more: Vec::new() }
    }
    /// Room for `n` entries in all, made now (no spin lock may be held): false without memory.
    pub(super) fn reserve(&mut self, n: usize) -> bool {
        let extra = n.saturating_sub(N).saturating_sub(self.more.len());
        extra == 0 || self.more.try_reserve_exact(extra).is_ok()
    }
    pub(super) fn capacity(&self) -> usize {
        N + self.more.capacity()
    }
    pub(super) fn len(&self) -> usize {
        self.len
    }
    /// Adds `v` within the room there is (never allocates: spin locks may be held); false when full.
    pub(super) fn push(&mut self, v: T) -> bool {
        if self.len < N {
            self.head[self.len] = Some(v);
        } else if self.more.len() < self.more.capacity() {
            self.more.push(v);
        } else {
            return false;
        }
        self.len += 1;
        true
    }
    pub(super) fn get(&self, i: usize) -> Option<&T> {
        if i >= self.len {
            None
        } else if i < N {
            self.head[i].as_ref()
        } else {
            self.more.get(i - N)
        }
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = &T> {
        (0..self.len).filter_map(|i| self.get(i))
    }
}

impl EpInner {
    /// `ep_events_available`: something queued, or a lost wake to look at (no lock).
    pub(super) fn has_ready(&self) -> bool {
        self.ready.len() != 0 || self.lost.load(Ordering::SeqCst)
    }

    /// `ep_send_events` (the caller checked the arguments): reports up to `max` events into `sink`.
    pub(super) fn send_events(&self, sink: &mut dyn EventSink, max: usize, interrupted: &dyn Fn() -> bool) -> Result<usize, Errno> {
        if interrupted() {
            return Err(EINTR);
        }
        let items = self.items.lock();
        // ep_start_scan: every queued item (all of them after a lost wake) moves to the scan list. Room for what
        // is queued now (all items after a lost wake), made outside the ready lock; items queued after this look
        // stay on the list behind the scanned ones, where Linux's ovflist would put them too.
        let queued = self.ready.len();
        let lost_before = self.lost.load(Ordering::SeqCst);
        let room = if lost_before { queued + items.len() } else { queued } + 8;
        let mut tx: Spill<Arc<EpItem>, ON_STACK> = Spill::new();
        if !tx.reserve(room) {
            return Err(ENOMEM);
        }
        let lost_room;
        {
            let mut r = self.ready.lock();
            self.in_scan.store(true, Ordering::SeqCst);
            self.scan_gen.fetch_add(1, Ordering::SeqCst);
            // A lost wake found after the room was measured waits for the next harvest (it stays set).
            let all = self.lost.load(Ordering::SeqCst) && tx.capacity() >= r.len() + items.len();
            if all {
                self.lost.store(false, Ordering::SeqCst);
            }
            lost_room = all;
            while tx.len() < tx.capacity() {
                let Some(it) = r.pop_front() else { break };
                it.state.store(SCAN, Ordering::SeqCst);
                it.rearm.store(false, Ordering::SeqCst);
                // Within the room counted above: never refused.
                tx.push(it);
            }
            if all {
                // `all` checked that every item fits.
                for it in items.iter().filter(|it| it.state.load(Ordering::SeqCst) == IDLE) {
                    it.state.store(SCAN, Ordering::SeqCst);
                    it.rearm.store(false, Ordering::SeqCst);
                    tx.push(it.clone());
                }
            }
        }
        if lost_room {
            // Logged here, not in the callback (which may run in an interrupt handler).
            klog::event!(Warn, "vfs", "epoll.lost_room", items = items.len(); "a wake found no room on the ready list: every item is looked at");
        }
        let mut res = 0usize;
        let mut fault = false;
        let mut done = 0usize;
        // Per processed item: whether it goes back on the list after the scan (level-triggered) or leaves it.
        let mut keep: Spill<bool, ON_STACK> = Spill::new();
        if !keep.reserve(tx.len()) {
            self.done_scan(&tx, 0, &keep, false);
            drop(items);
            return Err(ENOMEM);
        }
        for it in tx.iter() {
            if res >= max {
                break;
            }
            if it.dead.load(Ordering::SeqCst) {
                keep.push(false);
                done += 1;
                continue;
            }
            let revents = it.poll();
            if revents == 0 {
                keep.push(false);
                done += 1;
                continue;
            }
            if !sink.put(revents, it.data.load(Ordering::SeqCst)) {
                fault = true;
                break;
            }
            res += 1;
            done += 1;
            let ev = it.events.load(Ordering::SeqCst);
            if ev & EPOLLONESHOT != 0 {
                it.events.store(ev & PRIVATE, Ordering::SeqCst);
                keep.push(false);
            } else {
                keep.push(ev & EPOLLET == 0);
            }
        }
        self.done_scan(&tx, done, &keep, true);
        drop(items);
        // Items taken out meanwhile may hold the last references to their files: dropped with no lock held.
        drop(tx);
        if fault && res == 0 {
            return Err(EFAULT);
        }
        Ok(res)
    }

    /// `ep_done_scan`: unprocessed items (from `done` on) go back in front, items woken during the scan behind
    /// what callbacks queued meanwhile, level-triggered ones at the end.
    fn done_scan(&self, tx: &Spill<Arc<EpItem>, ON_STACK>, done: usize, keep: &Spill<bool, ON_STACK>, wake: bool) {
        let mut r = self.ready.lock();
        for it in (done..tx.len()).rev().filter_map(|i| tx.get(i)) {
            self.requeue(&mut r, it, true);
        }
        let processed = || (0..done).filter_map(|i| Some((tx.get(i)?, *keep.get(i)?)));
        for (it, _) in processed().filter(|(it, k)| !*k && it.rearm.load(Ordering::SeqCst)) {
            self.requeue(&mut r, it, false);
        }
        for (it, k) in processed() {
            if it.state.load(Ordering::SeqCst) != SCAN {
                continue;
            }
            if k {
                self.requeue(&mut r, it, false);
            } else {
                it.state.store(IDLE, Ordering::SeqCst);
            }
        }
        self.in_scan.store(false, Ordering::SeqCst);
        self.scan_gen.fetch_add(1, Ordering::SeqCst);
        let owed = self.owed.swap(false, Ordering::SeqCst);
        let more = !r.is_empty() || self.lost.load(Ordering::SeqCst);
        drop(r);
        if more {
            if wake {
                self.wq.wake_one();
            }
            if owed {
                // Someone looked at this epoll during the scan and was told "not ready" (`readiness`).
                self.pq.wake_nested(Events::IN, 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Spill;
    use alloc::vec::Vec;

    /// The stack part fills first, then the heap part within the room `reserve` made; pushes past that room are
    /// refused, never allocated; the order is kept across the two parts.
    #[test]
    fn spill_keeps_order_and_never_grows_on_push() {
        let mut s: Spill<u32, 4> = Spill::new();
        assert!(s.reserve(3), "within the stack part: no heap");
        assert_eq!(s.capacity(), 4);
        for i in 0..4 {
            assert!(s.push(i));
        }
        assert!(!s.push(4), "full: refused, not grown");
        assert!(s.reserve(7));
        assert!(s.capacity() >= 7);
        for i in 4..7 {
            assert!(s.push(i));
        }
        assert_eq!(s.iter().copied().collect::<Vec<_>>(), (0..7).collect::<Vec<_>>());
        assert_eq!((s.get(6), s.get(7)), (Some(&6), None));
    }
}
