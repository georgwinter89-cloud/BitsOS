//! Wave 45, the join of VM and MM: the card's client VMs, one per process, as Linux keeps them (`amdgpu_vm_init` at
//! a file's open with a PASID of `amdgpu_pasid_alloc(16)`, amdgpu_kms.c:1494-1530; `amdgpu_vm_fini` at its close):
//! each VM a `vm12::CardVm` whose tables come from the card's table heap (`vmpool::HeapPool`), its PASID from the one
//! allocator, and one VMID manager per hub (`ids12::VmidMgr12`, GFXHUB's and MMHUB's) for the jobs that grab a
//! VMID for it. Every table store goes through the `Hw` the caller hands in (`runhw::RunHw` over the kept owner on
//! the card, the fake card's in tests), every change ends in one HDP flush (`vm12::commit`).
//!
//! What a job does with a VMID (grab, the ring's flush of the VMID, the PASID entry, reclaiming tables after that
//! flush) is the job half's (wave 46, JB): here only the managers it takes them from, and the count of the VM's
//! jobs on the rings (`job_begin` when a job is handed to its ring, `job_done` when its fence signalled). A VM's
//! destroy gives its tables and its PASID back only once none of its jobs runs: Linux frees the page tables as BOs
//! whose memory TTM keeps until the fences on the root's reservation signalled (`amdgpu_vm_fini`,
//! amdgpu_vm.c:2783-2801; `ttm_bo_release`, ttm_bo.c:249-310) and the PASID the same way
//! (`amdgpu_pasid_free_delayed`, amdgpu_kms.c:1617, amdgpu_ids.c:175-182). A destroy while jobs run takes the VM out
//! of use at once (no map, no new job) and the last `job_done` gives the rest back; a table given back is never
//! walked through the VMID it ran under, since the next job that grabs that VMID flushes it before it runs
//! (BitsOS's rule: a job's frame flushes its VMID every time).

use super::gart12::FlushRegs;
use super::vm12::{CardVm, HwTables, VmStop};
use super::vmpool::HeapPool;
use crate::gpucore::psp::Hw;
use crate::hw::heap::Heaps;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use amdgpu_fmt::ids12::{Hub, PasidAlloc12, VmidMgr12};
use amdgpu_fmt::pte12::{BoFlags, Place};
use amdgpu_fmt::vm12::{Backing, Change};
use amdgpu_fmt::walk12::{self, Miss, Translation};
use rdna4_core::hub41::Layout12;

/// Linux's PASID width for a file (`amdgpu_pasid_alloc(16)`).
pub const PASID_BITS: u32 = 16;

/// Why a VM could not be made, changed or found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HubStop {
    /// Every PASID is taken.
    NoPasid,
    NoVm(u32),
    /// `job_done` for a VM with no job on a ring.
    NoJob(u32),
    Vm(VmStop),
}

/// What a destroy did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gone {
    /// Tables and PASID are back.
    Now,
    /// This many jobs of the VM still run: the last one's `job_done` gives them back.
    AfterJobs(u32),
}

struct One {
    vm: CardVm,
    pool: HeapPool,
    /// Jobs of the VM handed to a ring whose fence has not signalled.
    jobs: u32,
}

/// The card's client VMs.
pub struct CardVms {
    heaps: Arc<Heaps>,
    l: Layout12,
    f: FlushRegs,
    pasids: PasidAlloc12,
    vms: BTreeMap<u32, One>,
    /// Destroyed VMs whose jobs still run.
    dying: BTreeMap<u32, One>,
    /// GFXHUB's VMIDs (1 to 7 for the graphics jobs) and MMHUB's, for the job half.
    pub gfx: VmidMgr12,
    pub mm: VmidMgr12,
}

impl CardVms {
    pub fn new(heaps: Arc<Heaps>, l: Layout12, f: FlushRegs) -> CardVms {
        CardVms { heaps, l, f, pasids: PasidAlloc12::new(PASID_BITS), vms: BTreeMap::new(), dying: BTreeMap::new(), gfx: VmidMgr12::new(Hub::Gfx), mm: VmidMgr12::new(Hub::Mm) }
    }

    /// A new VM with its root written and flushed: its PASID.
    pub fn create(&mut self, hw: &mut dyn Hw) -> Result<u32, HubStop> {
        let pasid = self.pasids.alloc().map_err(|_| HubStop::NoPasid)?;
        let mut pool = HeapPool::new(self.heaps.clone());
        let made = CardVm::new(&mut HwTables { hw, l: self.l, pool: &mut pool, failed: None, writes: 0 }, &self.f, pasid);
        match made {
            Ok(vm) => {
                self.vms.insert(pasid, One { vm, pool, jobs: 0 });
                Ok(pasid)
            }
            Err(e) => {
                self.pasids.free(pasid);
                Err(HubStop::Vm(e))
            }
        }
    }

    /// The VM's page-directory address for its VMID's base (`amdgpu_gmc_pd_addr`).
    pub fn pd_addr(&self, pasid: u32) -> Option<u64> {
        self.vms.get(&pasid).map(|o| o.vm.pd_addr())
    }

    /// What a job of the VM brings to its VMID's grab (wave 46, JB): the page directory as the hub takes it and
    /// `amdgpu_vm_tlb_seq`. None: no such VM, or it was destroyed (it takes no new job).
    pub fn grab_view(&self, pasid: u32) -> Option<(u64, u64)> {
        self.vms.get(&pasid).map(|o| (o.vm.pd_addr(), o.vm.vm.tlb_seq()))
    }

    /// Tables the VM holds in the heap.
    pub fn tables(&self, pasid: u32) -> Option<usize> {
        self.vms.get(&pasid).map(|o| o.pool.held())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn map(&mut self, hw: &mut dyn Hw, pasid: u32, va: u64, size: u64, backing: Backing, place: Place, bo: BoFlags, vm_flags: u32) -> Result<Change, HubStop> {
        let (l, f) = (self.l, self.f);
        let o = self.vms.get_mut(&pasid).ok_or(HubStop::NoVm(pasid))?;
        o.vm.map(&mut HwTables { hw, l, pool: &mut o.pool, failed: None, writes: 0 }, &f, va, size, backing, place, bo, vm_flags).map_err(HubStop::Vm)
    }

    pub fn unmap(&mut self, hw: &mut dyn Hw, pasid: u32, va: u64) -> Result<Change, HubStop> {
        let (l, f) = (self.l, self.f);
        let o = self.vms.get_mut(&pasid).ok_or(HubStop::NoVm(pasid))?;
        o.vm.unmap(&mut HwTables { hw, l, pool: &mut o.pool, failed: None, writes: 0 }, &f, va).map_err(HubStop::Vm)
    }

    /// Removes every translation in `[va, va + size)` (index space), keeping the parts of mappings outside it.
    pub fn clear(&mut self, hw: &mut dyn Hw, pasid: u32, va: u64, size: u64) -> Result<Change, HubStop> {
        let (l, f) = (self.l, self.f);
        let o = self.vms.get_mut(&pasid).ok_or(HubStop::NoVm(pasid))?;
        o.vm.clear(&mut HwTables { hw, l, pool: &mut o.pool, failed: None, writes: 0 }, &f, va, size).map_err(HubStop::Vm)
    }

    /// Wave 46 (GD): the VM's `tlb_seq` (raised by every change that needs a flush) and its jobs on the rings.
    pub fn seq_and_jobs(&self, pasid: u32) -> Option<(u64, u32)> {
        self.vms.get(&pasid).map(|o| (o.vm.vm.tlb_seq(), o.jobs))
    }

    /// Wave 46 (GD): `va` walked as GFXHUB walks it, every entry read back from VRAM through `hw` at its MC
    /// address; with the leaf's raw entry (the walker's `Translation` names no DCC bit).
    pub fn walk(&self, hw: &mut dyn Hw, pasid: u32, va: u64) -> Option<(Result<Translation, Miss>, u64)> {
        let pd = self.pd_addr(pasid)?;
        let l = self.l;
        let mut last = 0;
        let mut read = |_: usize, table: u64, index: usize| {
            let mut b = [0u8; 8];
            hw.mem_read(l.mc(table + index as u64 * 8), &mut b).then(|| u64::from_le_bytes(b)).inspect(|e| last = *e)
        };
        let t = walk12::walk_with(&mut read, pd, l.base_offset, va);
        Some((t, last))
    }

    /// Tables unlinked by changes whose flush (`tlb_seq` up to `flushed`) the job half saw: back to the heap.
    pub fn reclaim(&mut self, hw: &mut dyn Hw, pasid: u32, flushed: u64) -> Result<usize, HubStop> {
        let l = self.l;
        let o = self.vms.get_mut(&pasid).ok_or(HubStop::NoVm(pasid))?;
        Ok(o.vm.vm.reclaim(&mut HwTables { hw, l, pool: &mut o.pool, failed: None, writes: 0 }, flushed))
    }

    /// A job of the VM is handed to its ring: the VM's tables stay until its `job_done`.
    pub fn job_begin(&mut self, pasid: u32) -> Result<(), HubStop> {
        let o = self.vms.get_mut(&pasid).ok_or(HubStop::NoVm(pasid))?;
        o.jobs += 1;
        Ok(())
    }

    /// A job of the VM ended (its fence signalled): whether that gave a destroyed VM's tables back.
    pub fn job_done(&mut self, pasid: u32) -> Result<bool, HubStop> {
        let (o, dying) = match self.vms.get_mut(&pasid) {
            Some(o) => (o, false),
            None => (self.dying.get_mut(&pasid).ok_or(HubStop::NoVm(pasid))?, true),
        };
        o.jobs = o.jobs.checked_sub(1).ok_or(HubStop::NoJob(pasid))?;
        if !dying || o.jobs > 0 {
            return Ok(false);
        }
        if let Some(o) = self.dying.remove(&pasid) {
            self.release(pasid, o);
        }
        Ok(true)
    }

    /// `amdgpu_vm_fini`: the VM out of use; its tables and PASID back now, or after its last job.
    pub fn destroy(&mut self, pasid: u32) -> Result<Gone, HubStop> {
        let o = self.vms.remove(&pasid).ok_or(HubStop::NoVm(pasid))?;
        if o.jobs > 0 {
            let n = o.jobs;
            self.dying.insert(pasid, o);
            return Ok(Gone::AfterJobs(n));
        }
        self.release(pasid, o);
        Ok(Gone::Now)
    }

    fn release(&mut self, pasid: u32, mut o: One) {
        o.pool.release_all();
        self.pasids.free(pasid);
    }

    /// Destroyed VMs whose jobs still run.
    pub fn dying(&self) -> usize {
        self.dying.len()
    }

    pub fn len(&self) -> usize {
        self.vms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vms.is_empty()
    }
}
