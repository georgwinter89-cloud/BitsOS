//! A queued submission and which one goes next, as Linux's scheduler decides it: the 780M's job half (`run`) and
//! the RX 9070 XT's (`rdna4::jobplace`) share both, so the two cards keep one order.

use alloc::collections::BTreeSet;
use alloc::sync::Arc;
use alloc::vec::Vec;
use drm::fence::{self, Fence, Registration};
use drm::job::{SchedPriority, Submission};

/// A queued submission. `rings` is what a card keeps per job beyond this: the RX 9070 XT the ring each job was
/// armed on (`rdna4::jobpick::Attached`); the 780M nothing, its ring follows the job's IP.
pub struct Pend<R = ()> {
    pub sub: Submission,
    pub prio: SchedPriority,
    /// The wake-ups on its dependencies.
    pub regs: Vec<Registration>,
    /// Not placeable in this round (no room, no VMID, no slot): tried again next round.
    pub later: bool,
    pub rings: R,
}

/// The next submission to try: ready, not behind an earlier one of its entities, the highest priority, the oldest
/// among equals. A dependency on a job already on the only ring of a one-job submission counts as met
/// (`on_ring(p, d)`: `d` is the finished fence of a job on the ring `p`'s only job goes on), with a pipeline sync
/// in the frame: `drm_sched_entity_add_dependency_cb` waits only for "scheduled" there, and `amdgpu_cs_sync_rings`
/// makes it the job's explicit sync.
pub fn pick<R>(queue: &[Pend<R>], on_ring: impl Fn(&Pend<R>, &Arc<Fence>) -> bool) -> Option<usize> {
    let mut seen: BTreeSet<u64> = BTreeSet::new();
    let mut best: Option<usize> = None;
    for (i, p) in queue.iter().enumerate() {
        let blocked = p.sub.jobs.iter().any(|j| seen.contains(&j.entity.id()));
        seen.extend(p.sub.jobs.iter().map(|j| j.entity.id()));
        let met = p.sub.deps.iter().all(|d| fence::is_signaled(d) || (p.sub.jobs.len() == 1 && on_ring(p, d)));
        if blocked || p.later || !met {
            continue;
        }
        if best.is_none_or(|b| queue[b].prio < p.prio) {
            best = Some(i);
        }
    }
    best
}
