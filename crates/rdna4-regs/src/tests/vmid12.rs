//! Wave 45: the IH's VMID-to-PASID tables `rdna4_core::vmid12` names equal the generated ones, and the per-VMID
//! registers it counts land on the generated CONTEXT7 / ENG17 registers of both hubs.

use crate::*;
use rdna4_core::hub41::{GC, Kind, MM};
use rdna4_core::vmid12 as v;

#[test]
fn the_vmid_registers_of_rdna4_core_equal_the_generated_ones() {
    let same = |a: rdna4_core::regmap::Reg, b: Reg| assert_eq!((a.base_index, a.offset), (b.base_idx, b.offset), "{} vs {}", a.name, b.name);
    same(v::IH_VMID_0_LUT, osssys_7_0_0::IH_VMID_0_LUT);
    same(v::IH_VMID_0_LUT_MM, osssys_7_0_0::IH_VMID_0_LUT_MM);
    same(v::lut_reg(Kind::Gc, 7), osssys_7_0_0::IH_VMID_7_LUT);
    same(v::lut_reg(Kind::Mm, 15), osssys_7_0_0::IH_VMID_15_LUT_MM);
    let g = osssys_7_0_0::f::IH_VMID_0_LUT__PASID;
    assert_eq!((v::LUT_PASID.shift, v::LUT_PASID.mask), (g.shift, g.mask));
    same(v::base_regs(&GC, 7).0, gc_12_0_0::GCVM_CONTEXT7_PAGE_TABLE_BASE_ADDR_LO32);
    same(v::base_regs(&GC, 7).1, gc_12_0_0::GCVM_CONTEXT7_PAGE_TABLE_BASE_ADDR_HI32);
    same(v::base_regs(&MM, 15).0, mmhub_4_1_0::MMVM_CONTEXT15_PAGE_TABLE_BASE_ADDR_LO32);
    same(v::cntl_reg(&GC, 7), gc_12_0_0::GCVM_CONTEXT7_CNTL);
    same(v::range_regs(&GC, 7).0, gc_12_0_0::GCVM_CONTEXT7_PAGE_TABLE_START_ADDR_LO32);
    same(v::range_regs(&MM, 7).1, mmhub_4_1_0::MMVM_CONTEXT7_PAGE_TABLE_END_ADDR_LO32);
    let (sem, req, ack) = v::engine_regs(&MM, 10);
    same(sem, mmhub_4_1_0::MMVM_INVALIDATE_ENG10_SEM);
    same(req, mmhub_4_1_0::MMVM_INVALIDATE_ENG10_REQ);
    same(ack, mmhub_4_1_0::MMVM_INVALIDATE_ENG10_ACK);
    let (_, req, ack) = v::engine_regs(&GC, 4);
    same(req, gc_12_0_0::GCVM_INVALIDATE_ENG4_REQ);
    same(ack, gc_12_0_0::GCVM_INVALIDATE_ENG4_ACK);
}
