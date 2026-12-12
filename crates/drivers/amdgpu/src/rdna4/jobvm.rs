//! Wave 46, item JB: a job's VM on the card, between the uAPI's VM (the `GpuVm` backend, item GD) and the VMID
//! managers of `vmhub::CardVms`.
//!
//! - `vm_of`, the seam to GD as IN joined it: a submission's `GpuVm::as_any` is GD's `cardvm::CardGpuVm` (every
//!   program's VM on the card, the job half's own tests' too), whose `job` is the hold the job half keeps while the
//!   card may run the job (its one count in `CardVms`, its tables and memory; dropped at the job's end) and whose
//!   `last_fault` reads the IH's notes by PASID itself.
//! - The grab (`amdgpu_job_prepare_job` -> `amdgpu_vmid_grab`, amdgpu_job.c:399, amdgpu_ids.c:452): the VMID on
//!   GFXHUB (every ring of the job half is on it), with Linux's `job->vm_pd_addr` and `amdgpu_vm_tlb_seq`; the
//!   CPU writes the tables (`use_cpu_for_update`), so every job of a client VM flushes its VMID (BitsOS's rule,
//!   the VM item's: the trace's 492 grabs all flush). Then `amdgpu_vm_flush`'s decisions (`VmidMgr12::plan`):
//!   the flush, the PASID entry while the VMID's mapping fence has not signalled. The reserved VMID follows the
//!   uAPI's holder at the grab (`amdgpu_vmid_alloc_reserved`/`_free_reserved` at AMDGPU_VM_OP_RESERVE_VMID in
//!   Linux, the 780M's `hw::vm::begin_job` the same way).
//! - A job's fence in the managers is its finished fence, as Linux's `job->base.s_fence->finished`: here the
//!   job half's own serial number, signalled once the job ended in any way (`Live`), so a job that never reached
//!   its ring frees its VMID too.

use super::cardvm::CardGpuVm;
use super::vmhub::CardVms;
use alloc::collections::BTreeSet;
use amdgpu_fmt::ids12::{self, Fence, Fences, Flush, Grab};

/// The VM behind a submission, or None for a VM of another device.
pub fn vm_of(sub: &drm::job::Submission) -> Option<&CardGpuVm> {
    sub.vm.as_any()?.downcast_ref::<CardGpuVm>()
}

/// (a file holds the reserved VMID, this VM's file holds it), for `grab`.
pub fn reserved(vm: &CardGpuVm) -> (bool, bool) {
    (vm.reserved_vmid_held(), vm.holds_reserved_vmid())
}

/// The serials of jobs that have not ended: every other serial counts as signalled.
#[derive(Default)]
pub struct Live {
    pub serials: BTreeSet<u64>,
    pub next: u64,
}

impl Live {
    /// A new job's serial, alive until `end`.
    pub fn take(&mut self) -> u64 {
        self.next += 1;
        self.serials.insert(self.next);
        self.next
    }
    pub fn end(&mut self, serial: u64) {
        self.serials.remove(&serial);
    }
}

impl Fences for Live {
    fn signaled(&self, f: Fence) -> bool {
        !self.serials.contains(&f.seq)
    }
}

/// A job's VMID and what its frame writes for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Granted {
    pub vmid: u8,
    pub pd: u64,
    pub tlb_seq: u64,
    pub plan: Flush,
}

/// Why a job has no VMID now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoId {
    /// Every VMID is busy: the job waits for this job's end and tries again (Linux: the grab's fence becomes the
    /// job's dependency).
    Wait(Fence),
    /// The managers hold no VMID at all (Linux's managers always do: `ids12` says why it cannot happen).
    None,
}

/// The grab and the flush plan for a job of `pasid` on ring `ring` with serial `serial`; `reserved` as `reserved`
/// says it. The caller holds the job's `CardVmJob`: its `Arc` of the VM keeps the VM in `CardVms`, since only the
/// VM's drop destroys it there.
pub fn grab(vms: &mut CardVms, live: &Live, pasid: u32, ring: u32, serial: u64, reserved: (bool, bool)) -> Result<Granted, NoId> {
    let (pd, tlb_seq) = vms.grab_view(pasid).expect("a VM a job holds stays in CardVms until the hold drops");
    // The uAPI keeps the holder; the managers' slot follows it here.
    if reserved.0 != vms.gfx.reserved().is_some() {
        if reserved.0 {
            // Every VMID but the kernel's in the round robin is never empty here (Linux refuses the ioctl instead).
            if let Err(e) = vms.gfx.alloc_reserved() {
                klog::event!(Warn, "gx", "rdna4.job.reserve", errno = e; "no VMID left to reserve: the job takes one of the round robin");
            }
        } else {
            vms.gfx.free_reserved();
        }
    }
    let job = ids12::Job { vm: u64::from(pasid), pd, tlb_seq, use_cpu: true, ring, fence: Fence { ring, seq: serial }, pasid, reserved: reserved.1 };
    match vms.gfx.grab(&job, live) {
        Grab::Id { vmid, needs_flush } => {
            // BitsOS's rule: the CPU wrote the tables, every job flushes (`use_cpu` makes the grab say so already).
            let plan = vms.gfx.plan(vmid, needs_flush, pasid, live);
            Ok(Granted { vmid, pd, tlb_seq, plan })
        }
        Grab::Wait(f) => Err(NoId::Wait(f)),
        Grab::NoVmid => Err(NoId::None),
    }
}

/// The frame with `g` is on its ring: the VMID's last flush and PASID mapping are this job's.
pub fn emitted(vms: &mut CardVms, g: &Granted, pasid: u32, ring: u32, serial: u64) {
    vms.gfx.emitted(g.vmid, g.plan, pasid, Fence { ring, seq: serial });
}
