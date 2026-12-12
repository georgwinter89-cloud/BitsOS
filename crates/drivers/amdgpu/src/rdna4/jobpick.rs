//! Wave 46, item JB: which submission goes next and on which ring, as Linux's scheduler decides it.
//!
//! - The order (the 780M's rule and code, `hw::queue::pick`): a submission waits for its dependencies and for the earlier ones of
//!   its entities; among the ready ones the highest priority, the oldest among equals. A dependency on a job
//!   already on the only ring of a one-job submission counts as met, with the frame's explicit sync
//!   (`drm_sched_entity_add_dependency_cb` waits only for "scheduled" there, `amdgpu_cs_sync_rings`).
//! - The ring: a context's entity of one IP may run on any ring of `adev->gpu_sched[ip][hw_prio]`
//!   (`amdgpu_ctx_init_entity`, amdgpu_ctx.c:204-264). It is chosen when the job is armed (`drm_sched_job_arm` ->
//!   `drm_sched_entity_select_rq`, sched_entity.c:576-615), here when the job thread first sees the submission:
//!   with no job of the entity queued or unended it moves to the ring with the lowest score, the first of the list
//!   on a tie (`drm_sched_pick_best`, sched_main.c:958), otherwise it stays. A ring's score is its jobs pushed and
//!   not done (sched_entity.c:642, sched_main.c:169) plus the entities on its run queue (sched_rq.c:274-275, :311):
//!   an entity counts on its ring from its first job there until it moves or ends, which is why kwin's one compute
//!   entity alternated between comp_1.1.0 and comp_1.0.1 in the trace (`Attached`, the host test `rdna4jobpick`
//!   replays it). GFX 12's lists (gfx_v12_0.c:1033-1034, `amdgpu_gfx_is_high_priority_compute_queue`
//!   amdgpu_gfx.c:195-206): the gfx ring; compute comp_1.0.0 for a high-priority context and the other three in
//!   ring order for the rest; DMA SDMA0 alone, the cut of this wave (Linux's list has both SDMA rings: row
//!   `job-sdma-one`). Row `job-ring-pick`.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use drm::job::SchedPriority;
use drm::uapi::{AMDGPU_HW_IP_COMPUTE, AMDGPU_HW_IP_DMA, AMDGPU_HW_IP_GFX};

/// The job half's rings by index: the five kernel queues in `mes12::KERNEL_QUEUES`' order, then SDMA0.
pub const COMP_HIGH: usize = 0;
pub const GFX: usize = 4;
pub const SDMA0: usize = 5;
pub const RINGS: usize = 6;
/// The normal compute rings in `adev->compute_ring` order: comp_1.1.0, comp_1.0.1, comp_1.1.1.
const COMP_NORMAL: [usize; 3] = [1, 2, 3];

/// The rings an entity of `ip` with `prio` may run on, in the scheduler list's order.
pub fn candidates(ip: u32, prio: SchedPriority) -> &'static [usize] {
    match ip {
        AMDGPU_HW_IP_GFX => &[GFX],
        AMDGPU_HW_IP_COMPUTE if prio == SchedPriority::High => &[COMP_HIGH],
        AMDGPU_HW_IP_COMPUTE => &COMP_NORMAL,
        AMDGPU_HW_IP_DMA => &[SDMA0],
        _ => &[],
    }
}

/// `drm_sched_pick_best`: the ring with the lowest score among those that take jobs; the first on a tie.
pub fn best(cands: &[usize], takes: impl Fn(usize) -> bool, score: impl Fn(usize) -> u64) -> Option<usize> {
    let mut best: Option<(usize, u64)> = None;
    for &r in cands.iter().filter(|&&r| takes(r)) {
        let s = score(r);
        if best.is_none_or(|(_, b)| s < b) {
            best = Some((r, s));
        }
    }
    best.map(|(r, _)| r)
}

/// Which ring each entity's run queue is (`entity->rq` while the entity is on its list).
#[derive(Debug, Default)]
pub struct Attached {
    on: BTreeMap<u64, usize>,
}

impl Attached {
    /// `drm_sched_entity_select_rq` for a job of `entity` being armed: `busy`, the entity has a job queued or not
    /// ended, keeps it where it is; otherwise the best of `cands` by `jobs(r)` (pushed, not done) plus the entities
    /// on `r`, this one included where it still is. None: no ring of its list takes jobs.
    pub fn arm(&mut self, entity: u64, cands: &[usize], busy: bool, takes: impl Fn(usize) -> bool, jobs: impl Fn(usize) -> u64) -> Option<usize> {
        if busy && let Some(&r) = self.on.get(&entity) {
            return takes(r).then_some(r);
        }
        let r = best(cands, takes, |r| jobs(r) + self.count(r))?;
        self.on.insert(entity, r);
        Some(r)
    }

    /// The entities on ring `r`.
    pub fn count(&self, r: usize) -> u64 {
        self.on.values().filter(|&&x| x == r).count() as u64
    }

    /// Entities for which `ended` is true leave their run queue (`drm_sched_entity_kill`, sched_entity.c:312).
    pub fn sweep(&mut self, ended: impl Fn(u64) -> bool) {
        self.on.retain(|&e, _| !ended(e));
    }
}

/// A queued submission (the 780M's, `hw::queue`), with each job's ring, chosen when the job thread first saw it
/// (`Attached::arm`); None: no ring takes its kind.
pub type Pend = crate::hw::queue::Pend<Vec<Option<usize>>>;
