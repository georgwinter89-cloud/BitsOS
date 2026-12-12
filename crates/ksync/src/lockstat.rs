//! RV-15: what the lock paths count for the statistics (`slots.rs`, `stats.rs`), in the test kernel alone: the
//! feature `lockstat`, which only the kernel's `ktest` feature turns on. The everyday kernel (`update-release`,
//! `image --release` without `--ktest`) builds `lockstat_off.rs` in its place: the same calls, empty, so taking
//! and releasing a lock reads no clock, as Linux without CONFIG_LOCK_STAT.

use crate::class::LockClass;
use crate::cpu::CpuSync;
use crate::slots::target;
pub(crate) use crate::slots::Stats;
use core::sync::atomic::{Ordering, fence};

/// When a hold began (TSC ticks).
pub(crate) type Stamp = u64;

/// A taken lock of class `c`; `wait` the ticks it waited, if it had to.
pub(crate) fn count_acquired(c: &LockClass, wait: Option<u64>) {
    // PF-2: this CPU's slot of the class, so CPUs taking different locks of one class share no line.
    let s = c.stats.here();
    s.acquired.fetch_add(1, Ordering::Relaxed);
    if let Some(w) = wait {
        s.contended.fetch_add(1, Ordering::Relaxed);
        s.wait_ticks.fetch_add(w, Ordering::Relaxed);
        s.wait_max.fetch_max(w, Ordering::Relaxed);
    }
}

/// The start of a hold.
pub(crate) fn stamp() -> Stamp {
    crate::raw::ticks()
}

/// The end of a hold that began at `t0`.
pub(crate) fn count_released(c: &LockClass, t0: Stamp) {
    let held = crate::raw::ticks().wrapping_sub(t0);
    let s = c.stats.here();
    s.hold_ticks.fetch_add(held, Ordering::Relaxed);
    s.hold_max.fetch_max(held, Ordering::Relaxed);
}

/// A failed try or a timeout.
pub(crate) fn count_abandoned(c: &LockClass, timeout: bool) {
    let s = c.stats.here();
    if timeout {
        s.timeouts.fetch_add(1, Ordering::Relaxed);
    } else {
        s.try_failed.fetch_add(1, Ordering::Relaxed);
    }
}

/// PF-2: gives a class made before the CPU count was known (the order table's, early ones) its per-CPU slots
/// at a later lock's first resolution.
pub(crate) fn late_cover(c: &LockClass, cpu: &CpuSync) {
    // Never for the allocator's own classes: this runs before their lock word is taken, so `alloc_held` is still 0 although the CPU is already inside the
    // allocator, and covering would enter it again (mm-core mags.rs:101 avoids the same re-entry).
    // Their slots come only from `prepare_cpus`; if that failed they keep counting in the shared slot.
    if !c.alloc && c.stats.covered() < target() && cpu.may_alloc() {
        c.stats.cover(target());
    }
}

/// Slots for a class not yet visible: CPUs that find it count in their own slot right away.
pub(crate) fn cover_new(s: &Stats) {
    s.cover(target());
}

/// Slots for a class just published.
pub(crate) fn cover_published(s: &Stats) {
    // Pairs with the fence in `slots::cover_all`: either it walks this class, or we see its target (a target
    // raised while we built the node).
    fence(Ordering::SeqCst);
    s.cover(target());
}

/// Slots for `n` CPUs in every class (`prepare_cpus`).
pub(crate) fn cover_all(n: usize) {
    crate::slots::cover_all(n);
}
