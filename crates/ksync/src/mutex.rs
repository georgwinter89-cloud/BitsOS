//! The sleeping mutex: spins briefly, then sleeps on a wait queue (R5: anything that may wait uses this). It
//! records its owner (the thread id) for the `locks` tool, the checker and debugging; the guard is `!Send`, so
//! the owner is also the one that releases it. B4: KernelRt/Interactive threads waiting for a lock a program
//! or a disk path may hold use `lock_timeout`.
//!
//! SC-7b priority passing (B4): a thread that goes to sleep for a held mutex records itself with the scheduler
//! (`SchedHooks::pi_wait`), which lends the waiter's class to the holder (and along a chain of holders that wait
//! themselves) while it holds. `pi` counts the recorded waiters: only while it is not 0 do acquiring and
//! releasing threads report to the scheduler (`pi_acquired`, `pi_released`), so the uncontended path costs one
//! SeqCst load. Owner word and `pi` are SeqCst on both sides: a waiter that reads the owner after counting itself
//! either sees a new holder's store, or that holder sees the count and reports itself. A release wakes the most
//! urgent sleeper (`WaitQueue::wake_best`).
//!
//! W67 (the Steam jam): a waiter still sleeping after `HOLD_SLICE_NS` names the holder once per slice (`hold`):
//! its thread, what it does now (the scheduler's `holder_state`), where it took the lock (`site`, the caller of
//! `lock`, kept by `#[track_caller]`) and how long it has held it at least (since this waiter first saw it as the
//! owner; no clock is read on any acquisition, RV-15). The waiter stays queued in its place across the slices
//! (`WaitQueue::wait_sliced`): a slice ends no wait and makes none longer.

use crate::lockdep::LockKind;
use crate::raw::{Acq, Meta, wait_since, wait_start};
use crate::spin::NotSend;
use crate::wait::WaitQueue;
use crate::raw::{Holder, LongWait};
use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::panic::Location;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering};

/// Spins before sleeping (the holder is likely to be done soon; a sleep costs two switches).
const SPINS_BEFORE_SLEEP: u32 = 64;
const NO_OWNER: u64 = u64::MAX;
/// INT-W7: the longest a waiter spins on a running owner before it sleeps (B4 bound; Linux has only
/// need_resched). Short holds (an address space's lock handed between a program's threads) end well within it.
const OWNER_SPIN_NS: u64 = 20_000;
/// W67: how long a waiter sleeps before it names the holder, and again after each further slice. A measuring
/// aid, not a bound: the wait goes on until the lock is free (or `lock_timeout`'s own end).
pub const HOLD_SLICE_NS: u64 = 250_000_000;

/// A lock class a mutex is taken as instead of its own (Linux's `lockdep_set_class`): for a lock whose place in
/// the lock order follows from what its owner is used for, not from its type. A page cache's write-back lock is
/// one: an ordinary file's is taken above a volume's locks, the same lock of a file that backs a block device
/// (a loop image) below them. Its name is resolved once, like a lock's own.
pub struct AsClass(Meta);

impl AsClass {
    pub const fn new(name: &'static str) -> Self {
        AsClass(Meta::new(name))
    }
}

pub struct Mutex<T: ?Sized> {
    meta: Meta,
    locked: AtomicBool,
    owner: AtomicU64,
    /// Where the holder took it (the caller of `lock`; null before the first acquisition). Stored on every
    /// acquisition (one relaxed store beside the owner word's), read only by a waiter that slept a slice.
    site: AtomicPtr<Location<'static>>,
    /// Waiters recorded for priority passing (SC-7b).
    pi: AtomicU32,
    wq: WaitQueue,
    val: UnsafeCell<T>,
}

// SAFETY: `locked` serialises access to `val` (Acquire on take, Release on release); the holder may be any
// thread on any CPU, hence `T: Send`.
unsafe impl<T: ?Sized + Send> Sync for Mutex<T> {}
// SAFETY: moving the mutex moves the `T`.
unsafe impl<T: ?Sized + Send> Send for Mutex<T> {}

pub struct MutexGuard<'a, T: ?Sized> {
    m: &'a Mutex<T>,
    acq: Acq,
    _not_send: NotSend,
}

// SAFETY: a shared guard only hands out `&T`.
unsafe impl<T: ?Sized + Sync> Sync for MutexGuard<'_, T> {}

impl<T> Mutex<T> {
    pub const fn new(v: T) -> Self {
        Self::named("", v)
    }
    pub const fn named(name: &'static str, v: T) -> Self {
        Mutex {
            meta: Meta::new(name),
            locked: AtomicBool::new(false),
            owner: AtomicU64::new(NO_OWNER),
            site: AtomicPtr::new(core::ptr::null_mut()),
            pi: AtomicU32::new(0),
            wq: WaitQueue::new(),
            val: UnsafeCell::new(v),
        }
    }
    pub fn into_inner(self) -> T {
        self.val.into_inner()
    }
}

impl<T: ?Sized> Mutex<T> {
    pub fn name(&self) -> &'static str {
        self.meta.name()
    }
    fn addr(&self) -> usize {
        self as *const Self as *const u8 as usize
    }
    fn try_acquire(&self) -> bool {
        self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok()
    }
    /// `reported`: the caller already told the scheduler (`pi_acquired` as a recorded waiter).
    fn guard_from(&self, c: &'static crate::class::LockClass, wait: Option<u64>, reported: bool, site: &'static Location<'static>) -> MutexGuard<'_, T> {
        self.owner.store(crate::thread_id(), Ordering::SeqCst);
        // After the owner word, not before: a store ahead of that SeqCst store waits for it to drain. The cost of a
        // free lock and unlock, base against change: `tests/mutex_micro.rs`. A report that reads the new owner with
        // the old site is off for one slice at most (`hold` reads them again each slice).
        self.site.store(core::ptr::from_ref(site).cast_mut(), Ordering::Relaxed);
        if !reported
            && self.pi.load(Ordering::SeqCst) != 0
            && let Some(h) = crate::hooks()
        {
            h.pi_acquired(self.addr(), false);
        }
        let acq = self.meta.acquired(c, self.addr(), LockKind::Mutex, wait);
        MutexGuard { m: self, acq, _not_send: PhantomData }
    }
    fn guard(&self, c: &'static crate::class::LockClass, wait: Option<u64>, site: &'static Location<'static>) -> MutexGuard<'_, T> {
        self.guard_from(c, wait, false, site)
    }

    /// Takes the lock. `#[track_caller]` (here and in the other ways to take it): the caller is the holder's
    /// site a waiter names (`HOLD_SLICE_NS`); a wrapper that takes the lock for its callers carries it too.
    #[track_caller]
    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.lock_by(&self.meta, Location::caller())
    }

    /// `lock`, checked and counted as a lock of `class` (`AsClass`).
    #[track_caller]
    pub fn lock_as(&self, class: &'static AsClass) -> MutexGuard<'_, T> {
        self.lock_by(&class.0, Location::caller())
    }

    fn lock_by(&self, meta: &Meta, site: &'static Location<'static>) -> MutexGuard<'_, T> {
        let c = meta.before(self.addr(), LockKind::Mutex);
        if self.try_acquire() {
            return self.guard(c, None, site);
        }
        let t0 = wait_start();
        for _ in 0..SPINS_BEFORE_SLEEP {
            core::hint::spin_loop();
            if !self.locked.load(Ordering::Relaxed) && self.try_acquire() {
                return self.guard(c, Some(wait_since(t0)), site);
            }
        }
        // While the holder runs on another CPU it will likely release soon: spin on it instead of a sleep and a
        // wake (two switches and a reschedule IPI per hand-over), bounded by OWNER_SPIN_NS and need_resched.
        if let Some(h) = crate::hooks()
            && self.owner.load(Ordering::Relaxed) != crate::thread_id()
            && h.spin_on_owner(&self.owner, h.now_ns().saturating_add(OWNER_SPIN_NS), &|| !self.locked.load(Ordering::Relaxed) && self.try_acquire())
        {
            return self.guard(c, Some(wait_since(t0)), site);
        }
        let pi = self.pi_enter();
        let mut watch = Watch::new(self.owner.load(Ordering::Relaxed));
        self.wq.wait_sliced(|| self.try_acquire(), None, HOLD_SLICE_NS, &mut || self.hold(c, &mut watch));
        self.pi_acquired(pi);
        self.guard_from(c, Some(wait_since(t0)), pi, site)
    }

    /// W67: one report of who holds the lock this thread has slept a slice for (`raw::long_wait`). A lock that is
    /// free by now is about to be taken: no report. An owner word that is empty while the lock is held (a
    /// hand-over between the store of the lock word and of the owner) is reported as an unknown holder.
    fn hold(&self, c: &'static crate::class::LockClass, w: &mut Watch) {
        if !self.is_locked() {
            return;
        }
        let Some(now) = crate::clock_ns() else { return };
        let o = self.owner.load(Ordering::Relaxed);
        let since = w.since.get_or_insert(now);
        if o != w.owner {
            // It changed hands within the last slice: held at least 0 from here on.
            w.owner = o;
            *since = now;
        }
        let site = self.site.load(Ordering::Relaxed);
        // SAFETY: `site` only ever holds null or a pointer made from a `&'static Location<'static>` (`guard_from`).
        let site = unsafe { site.as_ref() };
        let holder = match o {
            NO_OWNER => None,
            t => Some(Holder { id: t, state: crate::hooks().map_or(crate::HolderState::Unknown, |h| h.holder_state(t)) }),
        };
        crate::raw::long_wait(&LongWait { name: c.name(), holder, site, held_ns: now.saturating_sub(*since) });
    }

    /// Records the caller as a waiter for priority passing (false: no scheduler, or it could not).
    fn pi_enter(&self) -> bool {
        let Some(h) = crate::hooks() else { return false };
        self.pi.fetch_add(1, Ordering::SeqCst);
        if h.pi_wait(self.addr(), &self.owner) {
            return true;
        }
        self.pi.fetch_sub(1, Ordering::SeqCst);
        false
    }
    /// A recorded waiter took the lock: it becomes the owner the remaining waiters lend to. The owner word is
    /// stored first (as `guard` does) so a concurrent `pi_wait` sees it.
    fn pi_acquired(&self, pi: bool) {
        if !pi {
            return;
        }
        self.owner.store(crate::thread_id(), Ordering::SeqCst);
        if let Some(h) = crate::hooks() {
            h.pi_acquired(self.addr(), true);
        }
        self.pi.fetch_sub(1, Ordering::SeqCst);
    }

    /// As `lock`, but gives up after `timeout_ns` (None).
    #[track_caller]
    pub fn lock_timeout(&self, timeout_ns: u64) -> Option<MutexGuard<'_, T>> {
        let site = Location::caller();
        let c = self.meta.before(self.addr(), LockKind::Mutex);
        if self.try_acquire() {
            return Some(self.guard(c, None, site));
        }
        let t0 = wait_start();
        let pi = self.pi_enter();
        let mut watch = Watch::new(self.owner.load(Ordering::Relaxed));
        if self.wq.wait_sliced(|| self.try_acquire(), Some(timeout_ns), HOLD_SLICE_NS, &mut || self.hold(c, &mut watch)) {
            self.pi_acquired(pi);
            return Some(self.guard_from(c, Some(wait_since(t0)), pi, site));
        }
        if pi {
            if let Some(h) = crate::hooks() {
                h.pi_gave_up(self.addr());
            }
            self.pi.fetch_sub(1, Ordering::SeqCst);
        }
        self.meta.abandoned(c, true);
        None
    }

    #[track_caller]
    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        let c = self.meta.before_try();
        if !self.try_acquire() {
            self.meta.abandoned(c, false);
            return None;
        }
        Some(self.guard(c, None, Location::caller()))
    }

    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::Relaxed)
    }
    /// The holder's thread id (None when free; a racing read may be one step behind).
    pub fn owner(&self) -> Option<u64> {
        if !self.is_locked() {
            return None;
        }
        match self.owner.load(Ordering::Relaxed) {
            NO_OWNER => None,
            t => Some(t),
        }
    }
    /// Threads sleeping for it now.
    pub fn waiters(&self) -> usize {
        self.wq.waiter_count()
    }
    /// Whether a thread went to sleep for it and has not got it yet. Unlike `waiters` this stays true between a
    /// release's wake-up and the woken thread's take (the waker takes the sleeper off the queue; its record for
    /// priority passing stays until it holds the lock), which is the moment a `try_lock` in a loop would
    /// otherwise win every time. For holders that only try (W35 MM-2: page migration): they stand back while
    /// this is true. A sleeper the scheduler could not record (no memory for the record) shows only while queued.
    pub fn contended(&self) -> bool {
        self.pi.load(Ordering::SeqCst) != 0 || self.wq.waiter_count() != 0
    }
    pub fn get_mut(&mut self) -> &mut T {
        self.val.get_mut()
    }
}

/// What one waiter remembers between its reports (`Mutex::hold`): the owner it saw last and since when (when it
/// went to sleep, or the report where the owner had changed; None without a clock).
struct Watch {
    owner: u64,
    since: Option<u64>,
}

impl Watch {
    fn new(owner: u64) -> Self {
        Watch { owner, since: crate::clock_ns() }
    }
}

impl<T: ?Sized> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: the guard exists only while this thread holds `locked`.
        unsafe { &*self.m.val.get() }
    }
}
impl<T: ?Sized> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as above, exclusively through `&mut self`.
        unsafe { &mut *self.m.val.get() }
    }
}
impl<T: ?Sized> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        let m = self.m;
        m.owner.store(NO_OWNER, Ordering::SeqCst);
        m.meta.release(self.acq, m.addr(), || m.locked.store(false, Ordering::Release));
        if m.pi.load(Ordering::SeqCst) != 0 {
            if let Some(h) = crate::hooks() {
                h.pi_released(m.addr());
            }
            m.wq.wake_best();
        } else {
            m.wq.wake_one();
        }
    }
}
