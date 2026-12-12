//! VMIDs and PASIDs of the GFX 12 card, as Linux 7.3.1 hands them out (amdgpu_ids.c). One manager per hub
//! (`amdgpu_vmid_mgr_init`, amdgpu_ids.c:661-690): GFXHUB manages VMIDs 1 to `first_kfd_vmid` - 1 = 1..7
//! (gmc_v12_0.c:950-957), MMHUB 1..15. A job's grab (`amdgpu_vmid_grab`, :424-520) takes an idle VMID from the
//! end of the LRU list backwards (so the first grab of a fresh manager is the highest id: the load trace grabs 7
//! for every job), prefers a VMID this VM used before, and says whether the job flushes. A fence is a job's place
//! on a ring's timeline; the caller says which are signalled. GFX 12 has `concurrent_flush` (amdgpu_vm.c:2851,
//! every chip from Vega10 on), so a VMID that needs a flush is still reused, and an idle VMID is one with no
//! unsignalled job at all.
//!
//! The PASID allocator is 7.3.1's cyclic one (`amdgpu_pasid_alloc`, amdgpu_ids.c:63-80: an XArray from 1 to
//! 2^bits - 1, cyclic), not the older widest-range allocator of `ids`.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::errno;

/// A job's fence: (ring, sequence number on that ring's timeline).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fence {
    pub ring: u32,
    pub seq: u64,
}

/// Which fences are signalled.
pub trait Fences {
    fn signaled(&self, f: Fence) -> bool;
}

/// The hub a manager serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hub {
    Gfx,
    Mm,
}

/// GFXHUB's `first_kfd_vmid` on GC 12.0.x (gmc_v12_0.c:950-954); the kernel's compute VMIDs start there.
pub const FIRST_KFD_VMID: u8 = 8;

/// One VMID's state (`struct amdgpu_vmid`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Id {
    /// `owner`: the VM's immediate fence context; None after a reset.
    pub owner: Option<u64>,
    pub pd: u64,
    pub flushed_updates: u64,
    pub last_flush: Option<Fence>,
    active: Vec<Fence>,
    pub pasid: u32,
    pub pasid_mapping: Option<Fence>,
}

/// What a job brings to its grab (`amdgpu_vmid_grab`'s vm, ring and job).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    /// `vm->immediate.fence_context`.
    pub vm: u64,
    /// `job->vm_pd_addr`.
    pub pd: u64,
    /// `amdgpu_vm_tlb_seq(vm)`.
    pub tlb_seq: u64,
    /// `vm->use_cpu_for_update`: BitsOS writes tables with the CPU, so true.
    pub use_cpu: bool,
    pub ring: u32,
    /// The job's own fence (`job->base.s_fence->finished`).
    pub fence: Fence,
    pub pasid: u32,
    /// The VM holds a reserved VMID of this hub (`vm->reserved_vmid[vmhub]`).
    pub reserved: bool,
}

/// A grab's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    Id { vmid: u8, needs_flush: bool },
    /// No VMID now: the job waits for this fence and tries again.
    Wait(Fence),
    /// The round robin holds no VMID at all (ENOENT): no fence could free one. Linux's managers always hold some;
    /// this is the answer instead of a fence nothing would signal.
    NoVmid,
}

/// What `amdgpu_vm_flush` emits for a job (amdgpu_vm.c:765-935), and what it records.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flush {
    pub pipeline_sync: bool,
    pub vm_flush: bool,
    pub pasid_mapping: bool,
}

impl Flush {
    /// A fence is emitted after the flush when any of it is (`emit_fence`).
    pub fn fence(&self) -> bool {
        self.vm_flush || self.pasid_mapping
    }
}

pub struct VmidMgr12 {
    pub hub: Hub,
    ids: Vec<Id>,
    /// `ids_lru`, head first.
    lru: Vec<u8>,
    reserved: Option<u8>,
    /// `ring->vmid_wait` per ring.
    waits: BTreeMap<u32, Fence>,
}

impl VmidMgr12 {
    pub fn new(hub: Hub) -> VmidMgr12 {
        let n = match hub {
            Hub::Gfx => FIRST_KFD_VMID,
            Hub::Mm => 16,
        };
        VmidMgr12 { hub, ids: (0..n).map(|_| Id::default()).collect(), lru: (1..n).collect(), reserved: None, waits: BTreeMap::new() }
    }

    /// VMIDs this manager hands out.
    pub fn num_ids(&self) -> u8 {
        self.ids.len() as u8
    }

    pub fn id(&self, vmid: u8) -> Option<&Id> {
        self.ids.get(usize::from(vmid)).filter(|_| vmid != 0)
    }

    /// The LRU order, least recently used first (tests).
    pub fn lru(&self) -> &[u8] {
        &self.lru
    }

    /// `amdgpu_sync_peek_fence` with no ring (concurrent flush): the first unsignalled fence; signalled ones go.
    fn peek(&mut self, vmid: u8, f: &dyn Fences) -> Option<Fence> {
        let id = &mut self.ids[usize::from(vmid)];
        id.active.retain(|x| !f.signaled(*x));
        id.active.first().copied()
    }

    /// `amdgpu_vmid_grab_idle` (:268-302).
    fn grab_idle(&mut self, ring: u32, f: &dyn Fences) -> Result<u8, Grab> {
        if let Some(w) = self.waits.get(&ring).copied()
            && !f.signaled(w)
        {
            return Err(Grab::Wait(w));
        }
        let mut last = None;
        for i in (0..self.lru.len()).rev() {
            let vmid = self.lru[i];
            match self.peek(vmid, f) {
                None => return Ok(vmid),
                Some(fence) => last = Some(fence),
            }
        }
        // Every VMID busy: wait for the least recently used one's fence.
        let fence = last.ok_or(Grab::NoVmid)?;
        self.waits.insert(ring, fence);
        Err(Grab::Wait(fence))
    }

    /// The flush test of `grab_used` and `grab_reserved`.
    fn needs_flush(id: &Id, job: &Job, f: &dyn Fences) -> bool {
        let stale = match id.last_flush {
            None => true,
            Some(l) => l.ring != job.ring && !f.signaled(l),
        };
        job.use_cpu || stale || id.flushed_updates < job.tlb_seq
    }

    /// `amdgpu_vmid_grab_used` (:383-422).
    fn grab_used(&mut self, job: &Job, f: &dyn Fences) -> Option<(u8, bool)> {
        for i in (0..self.lru.len()).rev() {
            let vmid = self.lru[i];
            let id = &self.ids[usize::from(vmid)];
            if id.owner != Some(job.vm) || id.pd != job.pd {
                continue;
            }
            let needs = Self::needs_flush(id, job, f);
            self.ids[usize::from(vmid)].active.push(job.fence);
            return Some((vmid, needs));
        }
        None
    }

    /// `amdgpu_vmid_grab_reserved` (:315-372).
    fn grab_reserved(&mut self, vmid: u8, job: &Job, f: &dyn Fences) -> Result<bool, Fence> {
        let id = &self.ids[usize::from(vmid)];
        let needs = id.owner != Some(job.vm) || Self::needs_flush(id, job, f) || id.pd != job.pd;
        if id.owner != Some(job.vm) {
            self.ids[usize::from(vmid)].pd = 0;
            if let Some(fence) = self.peek(vmid, f) {
                return Err(fence);
            }
        }
        self.ids[usize::from(vmid)].active.push(job.fence);
        Ok(needs)
    }

    /// `amdgpu_vmid_grab`.
    pub fn grab(&mut self, job: &Job, f: &dyn Fences) -> Grab {
        let idle = match self.grab_idle(job.ring, f) {
            Ok(v) => v,
            Err(g) => return g,
        };
        let (vmid, needs) = match (job.reserved, self.reserved) {
            (true, Some(r)) => match self.grab_reserved(r, job, f) {
                Ok(n) => (r, n),
                Err(fence) => return Grab::Wait(fence),
            },
            _ => {
                let (vmid, needs) = match self.grab_used(job, f) {
                    Some(x) => x,
                    None => {
                        self.ids[usize::from(idle)].active.push(job.fence);
                        (idle, true)
                    }
                };
                self.lru.retain(|&v| v != vmid);
                self.lru.push(vmid);
                (vmid, needs)
            }
        };
        let id = &mut self.ids[usize::from(vmid)];
        if needs {
            id.flushed_updates = job.tlb_seq;
            id.last_flush = None;
        }
        id.pd = job.pd;
        id.owner = Some(job.vm);
        Grab::Id { vmid, needs_flush: needs }
    }

    /// What `amdgpu_vm_flush` emits for a job that grabbed `vmid` (no GDS, no SPM, no cleaner shader, no reset on
    /// this path): the flush when the grab said so, the PASID mapping when the VMID's mapping is another PASID's
    /// or not yet signalled. `amdgpu_vm_need_pipeline_sync`: with a flush.
    pub fn plan(&self, vmid: u8, needs_flush: bool, pasid: u32, f: &dyn Fences) -> Flush {
        let id = &self.ids[usize::from(vmid)];
        let mapping = id.pasid != pasid || id.pasid_mapping.is_none_or(|m| !f.signaled(m));
        Flush { pipeline_sync: vmid != 0 && needs_flush, vm_flush: needs_flush, pasid_mapping: mapping }
    }

    /// The flush was emitted with the fence `fence` after it: it is the VMID's last flush and PASID mapping.
    pub fn emitted(&mut self, vmid: u8, plan: Flush, pasid: u32, fence: Fence) {
        let id = &mut self.ids[usize::from(vmid)];
        if plan.vm_flush {
            id.last_flush = Some(fence);
        }
        if plan.pasid_mapping {
            id.pasid = pasid;
            id.pasid_mapping = Some(fence);
        }
    }

    /// The reserved VMID, while one is.
    pub fn reserved(&self) -> Option<u8> {
        self.reserved
    }

    /// `amdgpu_vmid_alloc_reserved` (:531-555): the LRU's head leaves the round robin.
    pub fn alloc_reserved(&mut self) -> Result<u8, i32> {
        if self.reserved.is_some() || self.lru.is_empty() {
            return Err(errno::ENOENT);
        }
        let v = self.lru.remove(0);
        self.reserved = Some(v);
        Ok(v)
    }

    /// `amdgpu_vmid_free_reserved` (:563-576): back at the LRU's head.
    pub fn free_reserved(&mut self) {
        if let Some(v) = self.reserved.take() {
            self.lru.insert(0, v);
        }
    }

    /// `amdgpu_vmid_reset` (:585-600): the VMID forgets its owner, so the next job flushes.
    pub fn reset(&mut self, vmid: u8) {
        if let Some(id) = self.ids.get_mut(usize::from(vmid)).filter(|_| vmid != 0) {
            id.owner = None;
        }
    }
}

/// The PASID allocator (`amdgpu_pasid_alloc(16)` at a file's open, amdgpu_kms.c:1502).
pub struct PasidAlloc12 {
    used: BTreeSet<u32>,
    next: u32,
    max: u32,
}

impl PasidAlloc12 {
    pub fn new(bits: u32) -> PasidAlloc12 {
        PasidAlloc12 { used: BTreeSet::new(), next: 1, max: (1u32 << bits.clamp(1, 31)) - 1 }
    }

    /// `xa_alloc_cyclic` from the last one on, wrapping to 1; ENOSPC when every one is taken.
    pub fn alloc(&mut self) -> Result<u32, i32> {
        let from = self.next.clamp(1, self.max);
        let pick = (from..=self.max).chain(1..from).find(|p| !self.used.contains(p)).ok_or(errno::ENOSPC)?;
        self.used.insert(pick);
        self.next = if pick == self.max { 1 } else { pick + 1 };
        Ok(pick)
    }

    pub fn free(&mut self, pasid: u32) -> bool {
        self.used.remove(&pasid)
    }
}
