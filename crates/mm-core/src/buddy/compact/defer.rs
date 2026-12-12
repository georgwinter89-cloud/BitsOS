//! Compaction's deferral (Linux `defer_compaction`, `compaction_deferred`, `compaction_defer_reset`): after a run
//! whose scanners met without a block, the next askers of that order or more skip the zone, up to
//! 1 << `MAX_DEFER_SHIFT` of them. A run that made the block only lets that order through again (`order_failed`);
//! the count of skipped askers starts from nothing only when the asker's allocation got its block (a direct run;
//! kcompactd's success is no allocation, mm/compaction.c:3127 `compaction_defer_reset(zone, order, false)`), so an
//! order that keeps failing between successes is skipped for longer each time (W63-7).
//!
//! The askers differ from Linux in one place. Linux's direct asker checks the deferral at every priority but the
//! last, MIN_COMPACT_PRIORITY (compaction.c `try_to_compact_pages`), and only an order up to
//! PAGE_ALLOC_COSTLY_ORDER reaches that one in the allocator's retries (page_alloc.c `should_compact_retry`; a
//! costly order stops at MIN_COMPACT_COSTLY_PRIORITY, which checks it). BitsOS's direct askers carry no priority
//! (`compact_direct_inside`): a deferred zone turns every one away. For the costly orders (the THP fault, order 9)
//! that is Linux's behaviour. A small heap block in the never-failing loop (oom.rs `Stall`) is where it differs:
//! Linux's asker runs one whole-zone try past the deferral (BitsOS's `compact_last`), BitsOS's rounds are turned
//! away and each counts one `considered` until the deferral is over. Not built yet, not chosen: the rounds would
//! need the priority Linux's retries carry (MM's change request of wave 63; spec/linux7-differences.md row 75).

use super::super::Buddy;
use super::MAX_DEFER_SHIFT;
use crate::compact as cp;
use core::sync::atomic::Ordering::Relaxed;

impl Buddy {
    fn deferred(&self, zone: usize, order: u32) -> bool {
        let z = &self.compact[zone];
        if order < z.order_failed.load(Relaxed) {
            return false;
        }
        let limit = 1u32 << z.defer_shift.load(Relaxed);
        let n = z.considered.load(Relaxed).saturating_add(1);
        z.considered.store(n.min(limit), Relaxed);
        n < limit
    }

    /// `deferred`, counted when it turns the asker away.
    pub(super) fn deferred_ask(&self, zone: usize, order: u32) -> bool {
        let d = self.deferred(zone, order);
        if d {
            self.compact_counts.add(13, 1);
            if self.global_reports {
                cp::DEFERRED_ASKS.inc();
            }
        }
        d
    }

    pub(super) fn defer(&self, zone: usize, order: u32) {
        let z = &self.compact[zone];
        z.considered.store(0, Relaxed);
        let s = z.defer_shift.load(Relaxed);
        if s < MAX_DEFER_SHIFT {
            z.defer_shift.store(s + 1, Relaxed);
        }
        if order < z.order_failed.load(Relaxed) {
            z.order_failed.store(order, Relaxed);
        }
    }

    pub(super) fn defer_reset(&self, zone: usize, order: u32, alloc_success: bool) {
        let z = &self.compact[zone];
        if alloc_success {
            z.considered.store(0, Relaxed);
            z.defer_shift.store(0, Relaxed);
        }
        if order >= z.order_failed.load(Relaxed) {
            z.order_failed.store(order + 1, Relaxed);
        }
    }
}
