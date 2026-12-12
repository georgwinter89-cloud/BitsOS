//! Wave 45 (piece 10 beyond VMID 0): what a client VMID needs of the two hubs and the IH, as arithmetic over
//! `hub41`'s register sets. The contexts 1 to 15 are programmed once by `hubseq::gart_enable` (Linux's
//! `setup_vmid_config`); per job Linux writes three things only, all from a ring, never by the CPU on this path:
//! the VMID's page-table base and the invalidation on the ring's own engine (`gmc_v12_0_emit_flush_gpu_tlb`,
//! gmc_v12_0.c:388-433), and the IH's VMID-to-PASID table (`gmc_v12_0_emit_pasid_mapping`, :436-448). The CPU's
//! own flush of a VMID (`gmc_v12_0_flush_vm_hub`, :213-303) and the engine each ring gets
//! (`amdgpu_gmc_allocate_vm_inv_eng`, amdgpu_gmc.c:642-705) are here too. The ring packets that carry the writes
//! are the frames' (wave 45 item FR): this file gives them registers and values.

use crate::hub41::{Hub, Kind, f};
use crate::ipfacts::hw;
use crate::nbreg::member;
use crate::regmap::Reg;
use alloc::vec::Vec;

/// osssys_7_0_0_offset.h: the IH's PASID of each VMID, GFXHUB's table and MMHUB's (16 entries each).
pub const IH_VMID_0_LUT: Reg = Reg { name: "IH_VMID_0_LUT", hw_id: hw::OSSSYS, base_index: 0, offset: 0x0 };
pub const IH_VMID_0_LUT_MM: Reg = Reg { name: "IH_VMID_0_LUT_MM", hw_id: hw::OSSSYS, base_index: 0, offset: 0x10 };
/// IH_VMID_0_LUT__PASID.
pub const LUT_PASID: crate::nbreg::Field = crate::nbreg::Field::new(0, 0x0000_FFFF);

/// A VMID's page-table base, LO32 and HI32 (`ctx_addr_distance` 2 from context 0's).
pub const fn base_regs(h: &Hub, vmid: u32) -> (Reg, Reg) {
    (member(h.ctx0_base_lo, vmid, 2), member(h.ctx0_base_hi, vmid, 2))
}

/// A client VMID's context control (`CONTEXT1_CNTL` + vmid - 1, `ctx_distance` 1).
pub const fn cntl_reg(h: &Hub, vmid: u32) -> Reg {
    if vmid == 0 { h.context0_cntl } else { member(h.context1_cntl, vmid - 1, 1) }
}

/// A client VMID's start and end page, LO32 each (HI32 one dword behind).
pub const fn range_regs(h: &Hub, vmid: u32) -> (Reg, Reg) {
    if vmid == 0 { (h.ctx0_start_lo, h.ctx0_end_lo) } else { (member(h.ctx1_start_lo, vmid - 1, 2), member(h.ctx1_end_lo, vmid - 1, 2)) }
}

/// An invalidation engine's semaphore, request and acknowledge (`eng_distance` 1).
pub const fn engine_regs(h: &Hub, eng: u32) -> (Reg, Reg, Reg) {
    (member(h.eng0_sem, eng, 1), member(h.eng0_req, eng, 1), member(h.eng0_ack, eng, 1))
}

/// The hub's IH table entry of a VMID (`emit_pasid_mapping`'s register).
pub const fn lut_reg(kind: Kind, vmid: u32) -> Reg {
    match kind {
        Kind::Gc => member(IH_VMID_0_LUT, vmid, 1),
        Kind::Mm => member(IH_VMID_0_LUT_MM, vmid, 1),
    }
}

/// `get_invalidate_req` with its flush type: GFXHUB takes it (gfxhub_v12_0.c:61-79), MMHUB always writes the legacy
/// type 0 (mmhub_v4_1_0.c:67-86, "Only use legacy inv on mmhub side").
pub const fn inv_req(kind: Kind, vmid: u32, flush_type: u32) -> u32 {
    let t = match kind {
        Kind::Gc => flush_type,
        Kind::Mm => 0,
    };
    f::FLUSH_TYPE.put(crate::hubseq::invalidate_req(vmid), t)
}

/// One write or wait a ring makes, register by dword offset in the hub's own block as Linux passes them
/// (`hub->vm_inv_eng0_req + hub->eng_distance * eng`, SOC15 offsets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingOp {
    /// `amdgpu_ring_emit_reg_wait`: until `(reg & mask) == value`.
    Wait { reg: Reg, value: u32, mask: u32 },
    /// `amdgpu_ring_emit_wreg`.
    Write { reg: Reg, value: u32 },
    /// `amdgpu_ring_emit_reg_write_reg_wait`: write `value` to `req`, wait until `(ack & mask) == mask`.
    WriteWait { req: Reg, ack: Reg, value: u32, mask: u32 },
}

/// `gmc_v12_0_emit_flush_gpu_tlb` (gmc_v12_0.c:388-433) for `vmid` on a ring of `h` with engine `eng`: the
/// semaphore on MMHUB, the page-table base, the request on the ring's engine with type 0 and the wait for the
/// VMID's bit, the semaphore's release.
pub fn ring_vm_flush(h: &Hub, vmid: u32, pd_addr: u64, eng: u32) -> Vec<RingOp> {
    let (sem, req, ack) = engine_regs(h, eng);
    let (lo, hi) = base_regs(h, vmid);
    let mut out = Vec::new();
    if h.semaphore {
        out.push(RingOp::Wait { reg: sem, value: 1, mask: 1 });
    }
    out.push(RingOp::Write { reg: lo, value: pd_addr as u32 });
    out.push(RingOp::Write { reg: hi, value: (pd_addr >> 32) as u32 });
    out.push(RingOp::WriteWait { req, ack, value: inv_req(h.kind, vmid, 0), mask: 1 << vmid });
    if h.semaphore {
        out.push(RingOp::Write { reg: sem, value: 0 });
    }
    out
}

/// `gmc_v12_0_emit_pasid_mapping` (gmc_v12_0.c:436-448).
pub const fn pasid_mapping(kind: Kind, vmid: u32, pasid: u32) -> RingOp {
    RingOp::Write { reg: lut_reg(kind, vmid), value: pasid }
}

/// `AMDGPU_VMHUB_INV_ENG_BITMAP` (amdgpu_gmc.c:640): engines 2 and 3 and 17 on are not for rings.
pub const INV_ENG_BITMAP: u32 = 0x1FFF3;
/// Engine 5 is MES's, 6 the unified MES's (amdgpu_gmc.c:654-658); 17 is the GART's (gmc_v12_0.c:221).
pub const MES_ENGINE: u32 = 5;
pub const UNI_MES_ENGINE: u32 = 6;

/// `amdgpu_gmc_allocate_vm_inv_eng` for rings in `adev->rings` order (MES's rings left out by the caller):
/// each takes the lowest free engine of its hub. `None`: a hub ran out (Linux: -EINVAL).
pub fn allocate_vm_inv_eng(rings: &[Kind]) -> Option<Vec<u32>> {
    let mut free = [INV_ENG_BITMAP & !(1 << MES_ENGINE) & !(1 << UNI_MES_ENGINE); 2];
    rings
        .iter()
        .map(|&k| {
            let slot = &mut free[k as usize];
            if *slot == 0 {
                return None;
            }
            let eng = slot.trailing_zeros();
            *slot &= !(1 << eng);
            Some(eng)
        })
        .collect()
}

/// The engine `allocate_vm_inv_eng` gives the command processor's kernel ring at (me, pipe, queue), in the order
/// `gfx_v12_0_sw_init` makes the rings (gfx, then compute with the pipe varying fastest); the card's dmesg names
/// the same (plan/hw/gaming-pc-gpu-2026-11-18/dmesg-amdgpu.txt lines 57-63).
pub const fn cp_engine(me: u32, pipe: u32, queue: u32) -> Option<u32> {
    match (me, pipe, queue) {
        (0, 0, 0) => Some(0),
        (1, 0, 0) => Some(1),
        (1, 1, 0) => Some(4),
        (1, 0, 1) => Some(7),
        (1, 1, 1) => Some(8),
        _ => None,
    }
}

/// The engine of SDMA engine `i`'s queue 0 (after the five CP rings).
pub const fn sdma_engine(i: u32) -> Option<u32> {
    match i {
        0 => Some(9),
        1 => Some(10),
        _ => None,
    }
}
