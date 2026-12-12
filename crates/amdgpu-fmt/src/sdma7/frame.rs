//! SDMA 7.0's ring as [`crate::jobframe::RingFuncs`] (wave 45, item FR): `sdma_v7_0_ring_funcs`
//! (sdma_v7_0.c:1679-1706) with the functions it names, and GMC 12's flush and PASID entry over them
//! (gmc_v12_0.c:388-448, GFXHUB: no semaphore, sdma_v7_0.c:1328). Where 7.0 differs from 6.0 here:
//!
//! - a register write is the "register WRITE" form with the SRBM_WRITE opcode alone and a byte address
//!   (`sdma_v7_0_ring_emit_wreg` :1203-1212: "SRBM WRITE command will not support on sdma v7"); 6.0's
//!   [`crate::sdma::srbm_write`] carries byte enables and a dword number;
//! - `amdgpu_sdma_get_csa_mc_addr` gives 0 without MCBP, so the IB's CSA dwords are 0.
//!
//! The IB packet's NOP padding depends on the absolute write pointer, so an SDMA frame is not
//! position-independent.

use alloc::vec::Vec;

use crate::encode::EncodeError;
use crate::jobframe::{CTX_ADDR_DISTANCE, ENG_DISTANCE, Ib, RingFuncs, VmRegs};
use crate::sdma::{self, PollRegMem, op};

/// The register write's header: the opcode alone.
pub const WREG: u32 = op::SRBM_WRITE as u32;
/// `SDMA_PKT_POLL_REGMEM_DW5_RETRY_COUNT(0xfff)` with interval 10 (reg_wait, HDP flush) or 4 (pipeline sync).
pub const RETRY: u16 = 0xFFF;
/// `sdma_v7_0_ring_emit_mem_sync` (:302-318): GL2_INV, GL2_WB, GLM_INV, GL1_INV, GLV_INV, GLK_INV, GLI_INV(1)
/// (sdma_v6_0_0_pkt_open.h:81-93).
pub const MEM_SYNC_GCR: u32 = (1 << 14) | (1 << 15) | (1 << 5) | (1 << 9) | (1 << 8) | (1 << 7) | 1;

/// `sdma_v7_0_ring_emit_wreg`: `reg` a dword offset, written as its byte address.
pub fn wreg(out: &mut Vec<u32>, reg: u32, val: u32) -> Result<(), EncodeError> {
    if reg > u32::MAX >> 2 {
        return Err(EncodeError::Field { what: "SDMA register", value: u64::from(reg) });
    }
    out.extend_from_slice(&[WREG, reg << 2, val]);
    Ok(())
}

fn reg_poll(reg: u32, reference: u32, mask: u32) -> PollRegMem {
    PollRegMem { hdp_flush: false, mem: false, function: 3, addr_lo: reg << 2, addr_hi: 0, reference, mask, interval: 10, retry: RETRY }
}

/// `sdma_v7_0_ring_emit_reg_wait` (:1214-1226).
pub fn reg_wait(out: &mut Vec<u32>, reg: u32, val: u32, mask: u32) -> Result<(), EncodeError> {
    if reg > u32::MAX >> 2 {
        return Err(EncodeError::Field { what: "SDMA register", value: u64::from(reg) });
    }
    sdma::poll_regmem(out, &reg_poll(reg, val, mask))
}

/// `sdma_v7_0_ring_emit_reg_write_reg_wait` (:1228-1236): the write, a wait of one cycle on the request
/// register ("to reset vm_inv_eng*_ack"), the wait on `reg1`.
pub fn reg_write_reg_wait(out: &mut Vec<u32>, reg0: u32, reg1: u32, ref_: u32, mask: u32) -> Result<(), EncodeError> {
    wreg(out, reg0, ref_)?;
    reg_wait(out, reg0, 0, 0)?;
    reg_wait(out, reg1, mask, mask)
}

/// `gmc_v12_0_emit_flush_gpu_tlb` over SDMA's functions.
pub fn flush_gpu_tlb(out: &mut Vec<u32>, v: &VmRegs, vmid: u8, pd: u64) -> Result<(), EncodeError> {
    let ctx = CTX_ADDR_DISTANCE * u32::from(vmid);
    let eng = ENG_DISTANCE * v.inv_eng;
    wreg(out, v.ctx0_base_lo + ctx, pd as u32)?;
    wreg(out, v.ctx0_base_hi + ctx, (pd >> 32) as u32)?;
    reg_write_reg_wait(out, v.eng0_req + eng, v.eng0_ack + eng, (v.req)(u32::from(vmid)), 1 << vmid)
}

/// SDMA engine `me`'s queue 0 with what its frames name.
#[derive(Clone, Copy, Debug)]
pub struct Sdma7Funcs {
    /// The engine's NOP form (`sdma->burst_nop`, amdgpu_sdma.c:182-183).
    pub burst_nop: bool,
    /// NBIF's HDP flush request and done registers (dwords) and the engine's bit (`ref_and_mask_sdma0 << me`).
    pub hdp_req: u32,
    pub hdp_done: u32,
    pub hdp_bit: u32,
    pub vm: VmRegs,
}

impl RingFuncs for Sdma7Funcs {
    /// The table's sum (:1683-1691) with SOC15_FLUSH_GPU_TLB_NUM_WREG 6 and _REG_WAIT 3.
    fn frame_size(&self) -> u64 {
        5 + 6 + 6 + 6 * 3 + 3 * 6 + 10 + 10 + 10
    }
    fn ib_size(&self) -> u64 {
        5 + 7 + 6
    }
    fn align_mask(&self) -> u64 {
        0xF
    }
    /// `sdma_v7_0_ring_init_cond_exec` (:143-157): run on when the slot holds 1.
    fn init_cond_exec(&self, out: &mut Vec<u32>, addr: u64) -> Result<Option<usize>, EncodeError> {
        sdma::cond_exe(out, addr, 1, 0)?;
        Ok(Some(out.len() - 1))
    }
    /// `sdma_v7_0_ring_emit_pipeline_sync` (:1169-1186).
    fn pipeline_sync(&self, out: &mut Vec<u32>, addr: u64, seq: u32) -> Result<(), EncodeError> {
        let p = PollRegMem { hdp_flush: false, mem: true, function: 3, addr_lo: addr as u32 & !3, addr_hi: (addr >> 32) as u32, reference: seq, mask: u32::MAX, interval: 4, retry: RETRY };
        sdma::poll_regmem(out, &p)
    }
    fn has_cleaner_shader(&self) -> bool {
        false
    }
    fn cleaner_shader(&self, _out: &mut Vec<u32>) {}
    /// `sdma_v7_0_ring_emit_vm_flush` (:1197-1201): the GMC's flush alone.
    fn vm_flush(&self, out: &mut Vec<u32>, vmid: u8, pd: u64) -> Result<(), EncodeError> {
        flush_gpu_tlb(out, &self.vm, vmid, pd)
    }
    fn pasid_mapping(&self, out: &mut Vec<u32>, vmid: u8, pasid: u32) -> Result<(), EncodeError> {
        wreg(out, self.vm.ih_vmid0_lut + u32::from(vmid), pasid)
    }
    fn mem_sync(&self, out: &mut Vec<u32>) {
        out.extend_from_slice(&[sdma::header(op::GCR_REQ, 0), 0, MEM_SYNC_GCR << 16, MEM_SYNC_GCR >> 16, 0]);
    }
    /// `sdma_v7_0_ring_emit_hdp_flush` (:327-346): the done register first, then the request.
    fn hdp_flush(&self, out: &mut Vec<u32>) -> Result<(), EncodeError> {
        let p = PollRegMem { hdp_flush: true, mem: false, function: 3, addr_lo: self.hdp_done << 2, addr_hi: self.hdp_req << 2, reference: self.hdp_bit, mask: self.hdp_bit, interval: 10, retry: RETRY };
        sdma::poll_regmem(out, &p)
    }
    fn cntxcntl(&self, _out: &mut Vec<u32>, _ctx_switch: bool) {}
    /// `sdma_v7_0_ring_emit_ib` (:267-300): NOPs so the 6-dword packet ends on an 8-dword boundary.
    fn ib(&self, out: &mut Vec<u32>, wptr: u64, vmid: u8, ib: &Ib) -> Result<(), EncodeError> {
        self.insert_nop(out, (2u64.wrapping_sub(wptr) & 7) as u32);
        sdma::indirect(out, vmid & 0xF, ib.addr, ib.len_dw, 0)
    }
    /// `sdma_v7_0_ring_emit_fence` (:358-390).
    fn fence(&self, out: &mut Vec<u32>, addr: u64, seq: u64, wide: bool, int: bool) -> Result<(), EncodeError> {
        sdma::emit_fence(out, addr, seq, wide, int)
    }
    /// `sdma_v7_0_ring_insert_nop` (:244-255): the first NOP counts the rest when the engine takes the burst form.
    fn insert_nop(&self, out: &mut Vec<u32>, n: u32) {
        let mut left = n;
        while left > 0 {
            let chunk = left.min(sdma::NOP_MAX_COUNT + 1);
            // Cannot fail: chunk - 1 <= NOP_MAX_COUNT.
            let _ = sdma::nops(out, chunk, self.burst_nop);
            left -= chunk;
        }
    }
}
