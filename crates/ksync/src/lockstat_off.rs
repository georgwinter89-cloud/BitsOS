//! RV-15: the everyday kernel's lock statistics: none (as Linux without CONFIG_LOCK_STAT). The same calls as
//! `lockstat.rs`, the test kernel's, all empty: no counter, no clock read when a lock is taken or released.

use crate::class::LockClass;
use crate::cpu::CpuSync;

pub(crate) type Stamp = ();

/// A class's statistics: nothing.
pub(crate) struct Stats;

impl Stats {
    pub(crate) const fn new() -> Self {
        Stats
    }
    /// Nothing to free (the test kernel's frees the slots of a class never published).
    ///
    /// # Safety
    /// The same contract as the test kernel's: the class was never published.
    pub(crate) unsafe fn free_unpublished(&self) {}
}

pub(crate) fn count_acquired(_c: &LockClass, _wait: Option<u64>) {}
pub(crate) fn stamp() -> Stamp {}
pub(crate) fn count_released(_c: &LockClass, _t0: Stamp) {}
pub(crate) fn count_abandoned(_c: &LockClass, _timeout: bool) {}
pub(crate) fn late_cover(_c: &LockClass, _cpu: &CpuSync) {}
pub(crate) fn cover_new(_s: &Stats) {}
pub(crate) fn cover_published(_s: &Stats) {}
pub(crate) fn cover_all(_n: usize) {}
