//! What every lock kind shares: its name, its class (resolved once), and the bookkeeping around taking and
//! releasing it (statistics in the test kernel, the order checker in debug builds, the per-CPU allocator-lock
//! count). RV-15: the everyday kernel (no feature `lockstat`) keeps no statistics, so taking and releasing a lock
//! reads no clock, as Linux without CONFIG_LOCK_STAT; only a contended acquisition times its wait (the lock-wait
//! trace, like Linux's contention tracepoints).
//!
//! Order of events for one lock: `before` (resolve, check the order, count an allocator lock) → the lock word
//! is taken → `acquired` (statistics, held list) → ... → `release` (statistics, held list, then the word). The allocator
//! count goes up before the lock is taken and down after it is released, so while an allocator lock is held on
//! this CPU ksync never allocates there (no self-deadlock, also not from an interrupt handler).
//!
//! Every visit to the per-CPU record runs with interrupts off (`IrqOff`), so it cannot move to another CPU
//! halfway. The allocator count additionally needs the lock holder to stay on its CPU while it holds the
//! lock: allocator-class locks are spin locks (`order.rs`), and SC-3's preemption must not preempt a thread
//! that holds a spin lock (as Linux's `spin_lock` disables preemption).

use crate::class::{ClassCache, LockClass, PENDING};
use crate::cpu::{IrqOff, with_cpu};
use crate::lockdep::LockKind;
use crate::lockstat::{self, Stamp};
use core::sync::atomic::Ordering;

pub(crate) struct Meta {
    name: &'static str,
    class: ClassCache,
}

/// What a guard keeps about its acquisition.
#[derive(Clone, Copy)]
pub(crate) struct Acq {
    class: &'static LockClass,
    t0: Stamp,
    #[cfg(debug_assertions)]
    tracked: bool,
}

pub(crate) fn ticks() -> u64 {
    hal::cpu::rdtsc()
}

impl Meta {
    pub const fn new(name: &'static str) -> Self {
        Meta { name, class: ClassCache::new() }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The class (resolving it if possible), without any check.
    pub fn class(&self) -> &'static LockClass {
        if let Some(c) = self.class.get() {
            return c;
        }
        let _irq = IrqOff::new();
        with_cpu(|cpu| {
            let Some(cpu) = cpu else { return &PENDING };
            if !cpu.enter() {
                return &PENDING;
            }
            let c = self.resolve_in(cpu);
            cpu.leave();
            c
        })
    }

    fn resolve_in(&self, cpu: &crate::cpu::CpuSync) -> &'static LockClass {
        match crate::class::resolve(self.name, cpu) {
            Some(c) => {
                self.class.set(c);
                c
            }
            None => &PENDING,
        }
    }

    /// Before a lock that may wait: class, order check (debug), allocator count.
    pub fn before(&self, addr: usize, kind: LockKind) -> &'static LockClass {
        let cached = self.class.get();
        // Release builds: a known class that is not an allocator lock needs no per-CPU visit at all.
        #[cfg(not(debug_assertions))]
        if let Some(c) = cached
            && !c.alloc
        {
            let _ = (addr, kind);
            return c;
        }
        let _irq = IrqOff::new();
        let c = with_cpu(|cpu| {
            let Some(cpu) = cpu else { return cached.unwrap_or(&PENDING) };
            #[cfg(not(debug_assertions))]
            if let Some(c) = cached {
                Self::count_alloc(cpu, c);
                return c;
            }
            if !cpu.enter() {
                // Nested in ksync's own bookkeeping (the allocator it called, or an NMI): untracked.
                let c = cached.unwrap_or(&PENDING);
                Self::count_alloc(cpu, c);
                return c;
            }
            let c = match cached {
                Some(c) => c,
                None => self.resolve_in(cpu),
            };
            #[cfg(debug_assertions)]
            crate::lockdep::imp::check(cpu, c, addr, kind);
            Self::count_alloc(cpu, c);
            cpu.leave();
            c
        });
        let _ = (addr, kind);
        c
    }

    /// Before a `try_lock`: class and allocator count, no order check (a try cannot deadlock).
    pub fn before_try(&self) -> &'static LockClass {
        let c = self.class();
        if c.alloc {
            let _irq = IrqOff::new();
            with_cpu(|cpu| {
                if let Some(cpu) = cpu {
                    Self::count_alloc(cpu, c);
                }
            });
        }
        c
    }

    fn count_alloc(cpu: &crate::cpu::CpuSync, c: &LockClass) {
        if c.alloc {
            cpu.alloc_held.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn uncount_alloc(c: &LockClass) {
        if c.alloc {
            let _irq = IrqOff::new();
            with_cpu(|cpu| {
                if let Some(cpu) = cpu {
                    // Never below 0 (a release on a CPU without the matching count must not make that CPU
                    // look like it holds an allocator lock forever).
                    crate::cpu::update(&cpu.alloc_held, |n| n.saturating_sub(1));
                }
            });
        }
    }

    /// The lock was not taken after `before`/`before_try` (try failed, timeout).
    pub fn abandoned(&self, c: &'static LockClass, timeout: bool) {
        lockstat::count_abandoned(c, timeout);
        Self::uncount_alloc(c);
    }

    /// The lock is taken; `wait_ticks` is Some when it had to wait.
    pub fn acquired(&self, c: &'static LockClass, addr: usize, kind: LockKind, wait_ticks: Option<u64>) -> Acq {
        lockstat::count_acquired(c, wait_ticks);
        if let Some(w) = wait_ticks {
            // RB-7a: the lock-wait trace (klog::trace::lock_wait takes no lock and never spins).
            if let Some(h) = SLOW_WAIT_HOOK.get() {
                h(c.name(), addr, w);
            }
        }
        #[cfg(debug_assertions)]
        let tracked = crate::lockdep::imp::tracked_push(c, addr, kind);
        let _ = (addr, kind);
        Acq {
            class: c,
            t0: lockstat::stamp(),
            #[cfg(debug_assertions)]
            tracked,
        }
    }

    /// Releases: statistics and the held list first (so the list never shows a lock that is free), then
    /// `unlock` stores the lock word, then the allocator count goes down.
    pub fn release(&self, a: Acq, addr: usize, unlock: impl FnOnce()) {
        lockstat::count_released(a.class, a.t0);
        #[cfg(debug_assertions)]
        if a.tracked {
            crate::lockdep::imp::tracked_pop(addr);
        }
        let _ = addr;
        unlock();
        Self::uncount_alloc(a.class);
    }
}

/// Starts a wait clock for a contended acquisition.
pub(crate) fn wait_start() -> u64 {
    ticks()
}

pub(crate) fn wait_since(t0: u64) -> u64 {
    ticks().wrapping_sub(t0)
}

/// RB-7a: called with (lock name, lock address, wait in TSC ticks) after every contended acquire.
static SLOW_WAIT_HOOK: crate::Once<fn(&'static str, usize, u64)> = crate::Once::new();

/// Installs the contended-acquire hook once (klogd: `klog::trace::lock_wait`); later calls keep the first.
pub fn set_slow_wait_hook(f: fn(&'static str, usize, u64)) {
    SLOW_WAIT_HOOK.get_or_init(|| f);
}

/// The holder of a lock a thread has slept a slice for (W67).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holder {
    /// Its thread id (`thread_id`).
    pub id: u64,
    pub state: crate::HolderState,
}

/// One report of a long wait (`mutex::HOLD_SLICE_NS`): the lock, who holds it and since when at least.
/// No lock address: the trace entry has no word left for it, and the waiter's own `trace.lock_wait` line names it.
#[derive(Clone, Copy, Debug)]
pub struct LongWait {
    /// The lock's class name.
    pub name: &'static str,
    /// None: the lock was held but its owner word empty (a hand-over in progress).
    pub holder: Option<Holder>,
    /// Where the holder took it; None before the first acquisition was recorded.
    pub site: Option<&'static core::panic::Location<'static>>,
    /// How long the holder has held it at least: since the waiter went to sleep or, if the lock changed hands
    /// meanwhile, since the report that saw the change.
    pub held_ns: u64,
}

/// W67: called with every long-wait report (klogd: `klog::trace::lock_hold`, lock-free and allocation-free).
static LONG_WAIT_HOOK: crate::Once<fn(&LongWait)> = crate::Once::new();

/// Installs the long-wait hook once; later calls keep the first.
pub fn set_long_wait_hook(f: fn(&LongWait)) {
    LONG_WAIT_HOOK.get_or_init(|| f);
}

pub(crate) fn long_wait(w: &LongWait) {
    if let Some(h) = LONG_WAIT_HOOK.get() {
        h(w);
    }
}
