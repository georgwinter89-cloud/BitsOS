//! GFX 12's gfx and compute rings as [`crate::jobframe::RingFuncs`] (wave 45, item FR): the tables
//! `gfx_v12_0_ring_funcs_gfx` and `_compute` (gfx_v12_0.c:5357-5441) with the functions they name, and GMC 12's
//! two ring functions (gmc_v12_0.c:388-448). Every ring of this item is on GFXHUB, so the flush takes no
//! semaphore (`gmc_v12_0_use_invalidate_semaphore` is MMHUB's alone, :190-195) and `emit_reg_wait` is never
//! reached here.

use alloc::vec::Vec;

use super::Gfx12Ring;
use crate::encode::EncodeError;
use crate::jobframe::{CTX_ADDR_DISTANCE, ENG_DISTANCE, Ib, RingFuncs, VmRegs};
use crate::pm4;

/// `WRITE_DATA_ENGINE_SEL(1)` (nvd.h:121): the gfx ring writes registers from the PFP.
pub const ENGINE_SEL_PFP: u32 = 1 << 30;

/// `gfx_v12_0_ring_emit_wreg` (:4711-4733): WRITE_DATA of one register.
pub fn wreg(out: &mut Vec<u32>, ring: Gfx12Ring, reg: u32, val: u32) {
    let cmd = match ring {
        Gfx12Ring::Gfx => ENGINE_SEL_PFP | pm4::WR_CONFIRM,
        Gfx12Ring::Compute => pm4::WR_CONFIRM,
    };
    out.extend_from_slice(&[pm4::packet3(pm4::op::WRITE_DATA, 3), cmd, reg, 0, val]);
}

/// `gfx_v12_0_ring_emit_reg_write_reg_wait` (:4741-4749): one WAIT_REG_MEM that writes `ref_` into `reg0` and
/// polls `reg1` until `(value & mask) == ref_ & mask`.
pub fn reg_write_reg_wait(out: &mut Vec<u32>, ring: Gfx12Ring, reg0: u32, reg1: u32, ref_: u32, mask: u32) -> Result<(), EncodeError> {
    super::wait_reg_mem(out, u8::from(ring == Gfx12Ring::Gfx), false, 1, reg0, reg1, ref_, mask, 0x20)
}

/// `gmc_v12_0_emit_flush_gpu_tlb` (:388-434) on GFXHUB: the context's page-table base, then the request on the
/// ring's engine and the wait for its acknowledgement.
pub fn flush_gpu_tlb(out: &mut Vec<u32>, ring: Gfx12Ring, v: &VmRegs, vmid: u8, pd: u64) -> Result<(), EncodeError> {
    let ctx = CTX_ADDR_DISTANCE * u32::from(vmid);
    let eng = ENG_DISTANCE * v.inv_eng;
    wreg(out, ring, v.ctx0_base_lo + ctx, pd as u32);
    wreg(out, ring, v.ctx0_base_hi + ctx, (pd >> 32) as u32);
    reg_write_reg_wait(out, ring, v.eng0_req + eng, v.eng0_ack + eng, (v.req)(u32::from(vmid)), 1 << vmid)
}

/// `gmc_v12_0_emit_pasid_mapping` (:436-448) for a ring on GFXHUB.
pub fn pasid_mapping(out: &mut Vec<u32>, ring: Gfx12Ring, v: &VmRegs, vmid: u8, pasid: u32) {
    wreg(out, ring, v.ih_vmid0_lut + u32::from(vmid), pasid);
}

/// One kernel ring of the command processor with what its frames name.
#[derive(Clone, Copy, Debug)]
pub struct Gfx12Funcs {
    pub ring: Gfx12Ring,
    /// NBIF's HDP flush request and done registers (dwords) and the ring's bit (`amdgpu_gfx_get_hdp_flush_mask`:
    /// CP0 << pipe on gfx, CP2 << pipe on compute).
    pub hdp_req: u32,
    pub hdp_done: u32,
    pub hdp_bit: u32,
    pub vm: VmRegs,
}

impl Gfx12Funcs {
    fn gfx(&self) -> bool {
        self.ring == Gfx12Ring::Gfx
    }
}

impl RingFuncs for Gfx12Funcs {
    /// The tables' sums (:5366-5381, :5408-5418) with SOC15_FLUSH_GPU_TLB_NUM_WREG 6 and _REG_WAIT 3 (soc15.h:34-35).
    fn frame_size(&self) -> u64 {
        if self.gfx() { 5 + 7 + 6 * 5 + 3 * 7 + 2 + 8 + 5 + 7 + 4 + 31 + 3 + 5 + 8 + 8 + 8 + 2 } else { 7 + 5 + 7 + 6 * 5 + 3 * 7 + 2 + 8 + 8 + 8 + 8 + 2 }
    }
    fn ib_size(&self) -> u64 {
        if self.gfx() { 4 } else { 7 }
    }
    fn align_mask(&self) -> u64 {
        0xFF
    }
    /// `gfx_v12_0_ring_emit_init_cond_exec` (:4677-4692), the gfx ring's only.
    fn init_cond_exec(&self, out: &mut Vec<u32>, addr: u64) -> Result<Option<usize>, EncodeError> {
        if !self.gfx() {
            return Ok(None);
        }
        pm4::cond_exec(out, addr, 0)?;
        Ok(Some(out.len() - 1))
    }
    fn pipeline_sync(&self, out: &mut Vec<u32>, addr: u64, seq: u32) -> Result<(), EncodeError> {
        super::pipeline_sync(out, self.gfx(), addr, seq)
    }
    fn has_cleaner_shader(&self) -> bool {
        true
    }
    fn cleaner_shader(&self, out: &mut Vec<u32>) {
        super::cleaner_shader(out);
    }
    /// `gfx_v12_0_ring_emit_vm_flush` (:4620-4631): the GMC's flush, then PFP_SYNC_ME on the gfx ring.
    fn vm_flush(&self, out: &mut Vec<u32>, vmid: u8, pd: u64) -> Result<(), EncodeError> {
        flush_gpu_tlb(out, self.ring, &self.vm, vmid, pd)?;
        if self.gfx() {
            super::pfp_sync_me(out);
        }
        Ok(())
    }
    fn pasid_mapping(&self, out: &mut Vec<u32>, vmid: u8, pasid: u32) -> Result<(), EncodeError> {
        pasid_mapping(out, self.ring, &self.vm, vmid, pasid);
        Ok(())
    }
    fn mem_sync(&self, out: &mut Vec<u32>) {
        super::mem_sync(out);
    }
    /// `gfx_v12_0_ring_emit_hdp_flush` (:4508-4523): the PFP on the gfx ring, the ME on compute.
    fn hdp_flush(&self, out: &mut Vec<u32>) -> Result<(), EncodeError> {
        super::hdp_flush(out, u8::from(self.gfx()), self.hdp_req, self.hdp_done, self.hdp_bit)
    }
    fn cntxcntl(&self, out: &mut Vec<u32>, ctx_switch: bool) {
        if self.gfx() {
            super::cntxcntl(out, ctx_switch);
        }
    }
    fn ib(&self, out: &mut Vec<u32>, _wptr: u64, vmid: u8, ib: &Ib) -> Result<(), EncodeError> {
        if self.gfx() { super::ib_gfx(out, ib.addr, ib.len_dw, vmid) } else { super::ib_compute(out, ib.addr, ib.len_dw, vmid) }
    }
    fn fence(&self, out: &mut Vec<u32>, addr: u64, seq: u64, wide: bool, int: bool) -> Result<(), EncodeError> {
        super::fence(out, addr, seq, wide, int)
    }
    fn insert_nop(&self, out: &mut Vec<u32>, n: u32) {
        super::insert_nop(out, n);
    }
}
