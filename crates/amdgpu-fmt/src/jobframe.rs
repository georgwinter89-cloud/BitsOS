//! The job frame of Linux 7.3.1's `amdgpu_ib_schedule` (amdgpu_ib.c:124-335) with the VM block of
//! `amdgpu_vm_flush` (amdgpu_vm.c:774-920), for one job on one ring, as the ring's emit functions write it. The
//! order is Linux's and the same for every ring; what differs per ring is behind [`RingFuncs`], whose two
//! implementations are GFX 12's gfx and compute rings ([`crate::gfx12::frame`]) and SDMA 7's
//! ([`crate::sdma7::frame`]), the RX 9070 XT's (wave 45, item FR).
//!
//! For this card's bare-metal start Linux leaves out: the SR-IOV and MCBP paths (`gfx.mcbp` is off, so no
//! preemption CSA and no `emit_frame_cntl`), `cp_gfx_shadow`, `insert_start`/`insert_end`, switch buffers, the
//! wave limit and GDS (neither ring has the functions), the SPM VMID (no `update_spm_vmid` for GC 12) and
//! `amdgpu_device_invalidate_hdp` (HDP 7 has none). What the job and the ring state decide comes in as data: the
//! owner of the rings and VMIDs (wave 46) decides whether a VMID needs its flush and its PASID entry, the frame
//! only writes them.

use alloc::vec::Vec;

use crate::encode::EncodeError;

/// `amdgpu_ring_init(adev, ring, 1024, ..)` for the gfx, compute and SDMA rings: one frame's bound
/// (`amdgpu_ring_alloc`'s `max_dw`).
pub const MAX_DW: u64 = 1024;

/// One IB of the job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ib {
    pub addr: u64,
    pub len_dw: u32,
}

/// What the job asks of its frame: `struct amdgpu_job` and its first IB's flags, with the VM manager's
/// decisions already taken (`amdgpu_vm_flush`'s `vm_flush_needed`, `pasid_mapping_needed`, `cleaner_shader_needed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job<'a> {
    pub vmid: u8,
    /// `job->vm`: the job runs in a client's address space (a CS job), so it must have a VMID other than 0.
    pub vm: bool,
    pub ibs: &'a [Ib],
    /// `job->base.s_fence->finished.context`: a ring whose `current_ctx` differs switches context.
    pub ctx: u64,
    /// An explicit-sync fence still to wait for (`amdgpu_sync_get_fence(&job->explicit_sync)`).
    pub explicit_sync: bool,
    /// `vm_needs_flush` with `vm_pd_addr`, the page directory as the hub takes it (flag bits included).
    pub flush: Option<u64>,
    /// `pasid_mapping_needed`: the PASID for the VMID's IH_VMID_n_LUT entry.
    pub pasid: Option<u32>,
    /// `job->run_cleaner_shader` as the isolation's spearhead decided it.
    pub cleaner: bool,
    /// `AMDGPU_IB_FLAG_EMIT_MEM_SYNC` on the first IB.
    pub mem_sync: bool,
    /// `AMDGPU_IB_FLAGS_SECURE` on the first IB.
    pub secure: bool,
    /// `uf_addr` and `uf_sequence`: the user fence, 64 bits, no interrupt.
    pub user_fence: Option<(u64, u64)>,
}

/// The ring's state the frame reads and advances (`ring->wptr`, `fence_drv.sync_seq`, `current_ctx`) and its two
/// write-back slots (`fence_drv.gpu_addr`, `cond_exe_gpu_addr`, the second holding 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingNow {
    /// Dwords, 64 bits, never wrapping (`support_64bit_ptrs`).
    pub wptr: u64,
    pub sync_seq: u32,
    pub current_ctx: u64,
    pub fence_addr: u64,
    pub cond_exe_addr: u64,
}

/// The hub registers of a VM flush as absolute dword offsets (discovery applied) and the request
/// (`hub->vmhub_funcs->get_invalidate_req(vmid, 0)`), with GFXHUB's distances (gfxhub_v12_0.c:473-496).
#[derive(Clone, Copy, Debug)]
pub struct VmRegs {
    pub ctx0_base_lo: u32,
    pub ctx0_base_hi: u32,
    pub eng0_req: u32,
    pub eng0_ack: u32,
    /// The ring's invalidation engine (`ring->vm_inv_eng`).
    pub inv_eng: u32,
    /// `IH_VMID_0_LUT` (OSSSYS) for a ring on GFXHUB.
    pub ih_vmid0_lut: u32,
    pub req: fn(u32) -> u32,
}

/// `hub->ctx_addr_distance` and `hub->eng_distance`.
pub const CTX_ADDR_DISTANCE: u32 = 2;
pub const ENG_DISTANCE: u32 = 1;

/// Why no frame was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    Encode(EncodeError),
    /// `amdgpu_ib_schedule` refuses a job without IBs (-EINVAL).
    NoIbs,
    /// A VM job (or a flush) on VMID 0: "VM IB without ID" (amdgpu_ib.c:186-190).
    VmWithoutId,
    /// A protected (TMZ) job: GFX 12 and SDMA 7 have no `emit_frame_cntl`, so nothing in the frame would mark it.
    Secure,
    /// `amdgpu_ring_alloc` refuses more than `max_dw` (-ENOMEM).
    TooBig { need: u64 },
}

impl From<EncodeError> for FrameError {
    fn from(e: EncodeError) -> FrameError {
        FrameError::Encode(e)
    }
}

/// A ring's emit functions (`struct amdgpu_ring_funcs`), each writing what Linux's writes.
pub trait RingFuncs {
    /// `emit_frame_size`, `emit_ib_size` and `align_mask`.
    fn frame_size(&self) -> u64;
    fn ib_size(&self) -> u64;
    fn align_mask(&self) -> u64;
    /// `init_cond_exec`: the index of the count dword to patch, `None` on a ring without the function.
    fn init_cond_exec(&self, out: &mut Vec<u32>, addr: u64) -> Result<Option<usize>, EncodeError>;
    fn pipeline_sync(&self, out: &mut Vec<u32>, addr: u64, seq: u32) -> Result<(), EncodeError>;
    /// Whether the ring has `emit_cleaner_shader`, and the function.
    fn has_cleaner_shader(&self) -> bool;
    fn cleaner_shader(&self, out: &mut Vec<u32>);
    fn vm_flush(&self, out: &mut Vec<u32>, vmid: u8, pd: u64) -> Result<(), EncodeError>;
    fn pasid_mapping(&self, out: &mut Vec<u32>, vmid: u8, pasid: u32) -> Result<(), EncodeError>;
    fn mem_sync(&self, out: &mut Vec<u32>);
    fn hdp_flush(&self, out: &mut Vec<u32>) -> Result<(), EncodeError>;
    /// `emit_cntxcntl` with `AMDGPU_HAVE_CTX_SWITCH` when `ctx_switch`; nothing on a ring without the function.
    fn cntxcntl(&self, out: &mut Vec<u32>, ctx_switch: bool);
    /// `emit_ib` at the absolute write pointer `wptr` (SDMA pads from it).
    fn ib(&self, out: &mut Vec<u32>, wptr: u64, vmid: u8, ib: &Ib) -> Result<(), EncodeError>;
    fn fence(&self, out: &mut Vec<u32>, addr: u64, seq: u64, wide: bool, int: bool) -> Result<(), EncodeError>;
    fn insert_nop(&self, out: &mut Vec<u32>, n: u32);
}

/// The frame as the ring holds it after `amdgpu_ring_commit`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// From the ring's write pointer, the commit's padding to the fetch size included.
    pub words: Vec<u32>,
    /// Dwords before that padding.
    pub body_dw: usize,
    /// The VM fence's sequence number, when the VM block was written.
    pub vm_seq: Option<u32>,
    /// The job fence's.
    pub seq: u32,
    pub after: RingNow,
}

/// `amdgpu_ring_alloc`'s reservation for a frame of `ibs` IBs: the ring's sums, rounded to its fetch size. An
/// upper bound only: the sums name packets this card never emits (DE_META, the HDP invalidate).
pub fn alloc_dw(r: &dyn RingFuncs, ibs: usize) -> u64 {
    let n = r.frame_size() + ibs as u64 * r.ib_size();
    (n + r.align_mask()) & !r.align_mask()
}

/// `amdgpu_ring_patch_cond_exec`: the dwords behind the count to the last one written.
fn patch(out: &mut [u32], at: Option<usize>) {
    if let Some(at) = at {
        out[at] = (out.len() - 1 - at) as u32;
    }
}

/// One job's frame on the ring `r` standing at `now`.
pub fn schedule(r: &dyn RingFuncs, now: &RingNow, job: &Job) -> Result<Frame, FrameError> {
    if job.ibs.is_empty() {
        return Err(FrameError::NoIbs);
    }
    // Linux checks `job->vm`; a flush without a VM has no page directory (`vm_pd_addr` is invalid), so it counts too.
    if (job.vm || job.flush.is_some()) && job.vmid == 0 {
        return Err(FrameError::VmWithoutId);
    }
    if job.secure {
        return Err(FrameError::Secure);
    }
    let need = alloc_dw(r, job.ibs.len());
    if need > MAX_DW {
        return Err(FrameError::TooBig { need });
    }
    let mut out = Vec::new();
    let mut seq = now.sync_seq;
    let ctx_switch = now.current_ctx != job.ctx;
    // amdgpu_vm_need_pipeline_sync (amdgpu_vm.c:741-762): a VM job with a flush; no compute VM bug on GFX 12, no
    // GDS, and no reset in this design (a hang ends the card's work).
    let mut pipe_sync = job.explicit_sync || ctx_switch || (job.vmid != 0 && job.flush.is_some());
    let mut vm_seq = None;
    let cleaner = job.cleaner && r.has_cleaner_shader();
    if job.flush.is_some() || job.pasid.is_some() || cleaner {
        let at = r.init_cond_exec(&mut out, now.cond_exe_addr)?;
        if pipe_sync {
            r.pipeline_sync(&mut out, now.fence_addr, seq)?;
            pipe_sync = false;
        }
        if cleaner {
            r.cleaner_shader(&mut out);
        }
        if let Some(pd) = job.flush {
            r.vm_flush(&mut out, job.vmid, pd)?;
        }
        if let Some(pasid) = job.pasid {
            r.pasid_mapping(&mut out, job.vmid, pasid)?;
        }
        // amdgpu_fence_emit(ring, job->hw_vm_fence, 0): the next number, 32 bits, with its interrupt.
        seq = seq.wrapping_add(1);
        r.fence(&mut out, now.fence_addr, u64::from(seq), false, true)?;
        vm_seq = Some(seq);
        patch(&mut out, at);
    }
    if pipe_sync {
        r.pipeline_sync(&mut out, now.fence_addr, seq)?;
    }
    if job.mem_sync {
        r.mem_sync(&mut out);
    }
    let at = r.init_cond_exec(&mut out, now.cond_exe_addr)?;
    // amdgpu_device_flush_hdp: a dGPU flushes from the ring.
    r.hdp_flush(&mut out)?;
    r.cntxcntl(&mut out, ctx_switch);
    for ib in job.ibs {
        let wptr = now.wptr + out.len() as u64;
        r.ib(&mut out, wptr, job.vmid, ib)?;
    }
    if let Some((addr, s)) = job.user_fence {
        r.fence(&mut out, addr, s, true, false)?;
    }
    seq = seq.wrapping_add(1);
    r.fence(&mut out, now.fence_addr, u64::from(seq), false, true)?;
    patch(&mut out, at);
    let body_dw = out.len();
    let mask = r.align_mask();
    let pad = (mask + 1 - ((now.wptr + body_dw as u64) & mask)) & mask;
    r.insert_nop(&mut out, pad as u32);
    let after = RingNow { wptr: now.wptr + out.len() as u64, sync_seq: seq, current_ctx: job.ctx, ..*now };
    Ok(Frame { words: out, body_dw, vm_seq, seq, after })
}
