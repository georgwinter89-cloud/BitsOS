//! Wave 45 (item VM): the per-VMID registers and values of both hubs against Linux 7.3.1's source, and the engines
//! each ring gets against the dmesg of Linux's start on this card (plan/hw/gaming-pc-gpu-2026-11-18/dmesg-amdgpu.txt).

use crate::hub41::{GC, Kind, MM};
use crate::vmid12::{self as v, RingOp};
use std::vec::Vec;

#[test]
fn a_vmids_registers_lie_where_linux_counts_them() {
    for h in [&GC, &MM] {
        let (lo, hi) = v::base_regs(h, 7);
        assert_eq!((lo.offset, hi.offset), (h.ctx0_base_lo.offset + 14, h.ctx0_base_hi.offset + 14), "{}", h.name);
        assert_eq!(v::cntl_reg(h, 7).offset, h.context1_cntl.offset + 6);
        assert_eq!(v::cntl_reg(h, 0).offset, h.context0_cntl.offset);
        let (s, e) = v::range_regs(h, 15);
        assert_eq!((s.offset, e.offset), (h.ctx1_start_lo.offset + 28, h.ctx1_end_lo.offset + 28));
        let (sem, req, ack) = v::engine_regs(h, 17);
        assert_eq!((sem.offset, req.offset, ack.offset), (h.eng0_sem.offset + 17, h.eng0_req.offset + 17, h.eng0_ack.offset + 17));
    }
    // gc_12_0_0_offset.h: GCVM_CONTEXT7_PAGE_TABLE_BASE_ADDR_LO32 0x169d; mmhub_4_1_0_offset.h: MMVM_..._LO32 0x5dd.
    assert_eq!((v::base_regs(&GC, 7).0.offset, v::base_regs(&MM, 7).0.offset), (0x169D, 0x5DD));
    assert_eq!((v::lut_reg(Kind::Gc, 7).offset, v::lut_reg(Kind::Mm, 7).offset), (7, 0x17));
}

#[test]
fn the_requests_are_get_invalidate_req() {
    // VMID 7, type 0: PER_VMID bit 7, L2 PTEs, PDE0-2, L1 PTEs (bits 19-23).
    assert_eq!(v::inv_req(Kind::Gc, 7, 0), 0x00F8_0080);
    // GFXHUB takes the type, MMHUB writes the legacy type whatever is asked.
    assert_eq!(v::inv_req(Kind::Gc, 7, 2), 0x00FA_0080);
    assert_eq!(v::inv_req(Kind::Mm, 7, 2), 0x00F8_0080);
    assert_eq!(v::inv_req(Kind::Gc, 0, 0), crate::hubseq::invalidate_req(0));
}

#[test]
fn a_rings_flush_is_emit_flush_gpu_tlb() {
    let pd = 0x3_F7DF_F001u64;
    let gc = v::ring_vm_flush(&GC, 7, pd, 0);
    let (lo, hi) = v::base_regs(&GC, 7);
    let (_, req, ack) = v::engine_regs(&GC, 0);
    assert_eq!(gc, [
        RingOp::Write { reg: lo, value: 0xF7DF_F001 },
        RingOp::Write { reg: hi, value: 3 },
        RingOp::WriteWait { req, ack, value: 0x00F8_0080, mask: 0x80 },
    ]);
    // MMHUB takes its engine's semaphore around it (gmc_v12_0_use_invalidate_semaphore).
    let mm = v::ring_vm_flush(&MM, 3, pd, 1);
    let (sem, ..) = v::engine_regs(&MM, 1);
    assert_eq!((mm.len(), mm[0], mm[4]), (5, RingOp::Wait { reg: sem, value: 1, mask: 1 }, RingOp::Write { reg: sem, value: 0 }));
    assert_eq!(v::pasid_mapping(Kind::Gc, 7, 2), RingOp::Write { reg: v::lut_reg(Kind::Gc, 7), value: 2 });
}

#[test]
fn the_engines_are_the_ones_linux_gave_its_rings() {
    // dmesg 96.558255-96.558259: gfx_0.0.0 0, comp_1.0.0 1, comp_1.1.0 4, comp_1.0.1 7, comp_1.1.1 8, sdma0 9,
    // sdma1 10 on hub 0; vcn_unified_0 0, jpeg_dec 1 on hub 8 (MMHUB).
    let rings = [Kind::Gc, Kind::Gc, Kind::Gc, Kind::Gc, Kind::Gc, Kind::Gc, Kind::Gc, Kind::Mm, Kind::Mm];
    assert_eq!(v::allocate_vm_inv_eng(&rings), Some(Vec::from([0, 1, 4, 7, 8, 9, 10, 0, 1])));
    // Thirteen engines per hub are for rings (0, 1, 4 and 7 to 16); a fourteenth ring finds none.
    assert_eq!(v::allocate_vm_inv_eng(&[Kind::Gc; 13]).and_then(|e| e.last().copied()), Some(16));
    assert_eq!(v::allocate_vm_inv_eng(&[Kind::Gc; 14]), None);
}

/// Wave 45, the join of VM and FR: the engine each kernel ring's frame names (`cp_engine`, `sdma_engine`) is the one
/// `allocate_vm_inv_eng` hands out for the rings in `adev->rings`' order, and every kernel queue MES maps has one
/// that is neither the GART's nor MES's.
#[test]
fn each_rings_engine_is_linuxs_allocation() {
    let rings = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (1, 0, 1), (1, 1, 1)];
    let mut ours: Vec<u32> = rings.iter().map(|&(m, p, q)| v::cp_engine(m, p, q).unwrap()).collect();
    ours.extend([v::sdma_engine(0).unwrap(), v::sdma_engine(1).unwrap()]);
    assert_eq!(v::allocate_vm_inv_eng(&[Kind::Gc; 7]), Some(ours));
    for k in &crate::mes12::KERNEL_QUEUES {
        let e = v::cp_engine(k.me, k.pipe, k.queue).unwrap();
        assert!(e != crate::hub41::GART_ENGINE && e != v::MES_ENGINE && e != v::UNI_MES_ENGINE);
    }
    assert_eq!((v::cp_engine(1, 2, 0), v::sdma_engine(2)), (None, None));
    // The PASID table lies at OSSSYS 7.0.0's base 0, 0x10A0 on this card.
    assert_eq!(crate::regmap::dword(&crate::ipfacts::TABLE, v::IH_VMID_0_LUT), Some(0x10A0));
}
