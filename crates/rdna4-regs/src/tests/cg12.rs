//! Wave 50: the late init's registers and fields that `rdna4_core::cg12` names by hand, against the generated ones.

use crate::*;

#[test]
fn the_late_inits_registers_of_rdna4_core_equal_the_generated_ones() {
    use rdna4_core::cg12 as c;
    let regs: [(rdna4_core::regmap::Reg, Reg); 19] = [
        (c::RLC_CNTL, gc_12_0_0::RLC_CNTL),
        (c::RLC_SAFE_MODE, gc_12_0_0::RLC_SAFE_MODE),
        (c::RLC_CGTT_MGCG_OVERRIDE, gc_12_0_0::RLC_CGTT_MGCG_OVERRIDE),
        (c::RLC_CGCG_CGLS_CTRL, gc_12_0_0::RLC_CGCG_CGLS_CTRL),
        (c::RLC_CGCG_CGLS_CTRL_3D, gc_12_0_0::RLC_CGCG_CGLS_CTRL_3D),
        (c::CP_RB_WPTR_POLL_CNTL, gc_12_0_0::CP_RB_WPTR_POLL_CNTL),
        (c::CP_INT_CNTL, gc_12_0_0::CP_INT_CNTL),
        (c::SDMA0_RLC_CGCG_CTRL, gc_12_0_0::SDMA0_RLC_CGCG_CTRL),
        (c::SDMA1_RLC_CGCG_CTRL, gc_12_0_0::SDMA1_RLC_CGCG_CTRL),
        (c::SDMA1_CNTL, gc_12_0_0::SDMA1_CNTL),
        (c::HDP_CLK_CNTL, hdp_7_0_0::HDP_CLK_CNTL),
        (c::HDP_MEM_POWER_CTRL, hdp_7_0_0::HDP_MEM_POWER_CTRL),
        (c::DAGB0_CNTL_MISC2, mmhub_4_1_0::DAGB0_CNTL_MISC2),
        (c::DAGB1_CNTL_MISC2, mmhub_4_1_0::DAGB1_CNTL_MISC2),
        (c::ATHUB_MISC_CNTL, athub_4_1_0::ATHUB_MISC_CNTL),
        (c::LSDMA_MEM_POWER_CTRL, lsdma_7_0_0::LSDMA_MEM_POWER_CTRL),
        (c::SELFRING_BASE_LOW, nbif_6_3_1::BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_BASE_LOW),
        (c::SELFRING_BASE_HIGH, nbif_6_3_1::BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_BASE_HIGH),
        (c::SELFRING_CNTL, nbif_6_3_1::BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_CNTL),
    ];
    for (core, made) in regs {
        assert_eq!((core.name, core.base_index, core.offset), (made.name, made.base_idx, made.offset), "{}", core.name);
    }
    use gc_12_0_0::f as g;
    let o = |f: Field| f.mask;
    assert_eq!(c::ovr::RLC_REPEATER_FGCG, o(g::RLC_CGTT_MGCG_OVERRIDE__RLC_REPEATER_FGCG_OVERRIDE));
    assert_eq!(c::ovr::RLC_CGTT_SCLK, o(g::RLC_CGTT_MGCG_OVERRIDE__RLC_CGTT_SCLK_OVERRIDE));
    assert_eq!(c::ovr::GFXIP_MGCG, o(g::RLC_CGTT_MGCG_OVERRIDE__GFXIP_MGCG_OVERRIDE));
    assert_eq!(c::ovr::GFXIP_CGCG, o(g::RLC_CGTT_MGCG_OVERRIDE__GFXIP_CGCG_OVERRIDE));
    assert_eq!(c::ovr::GFXIP_CGLS, o(g::RLC_CGTT_MGCG_OVERRIDE__GFXIP_CGLS_OVERRIDE));
    assert_eq!(c::ovr::GRBM_CGTT_SCLK, o(g::RLC_CGTT_MGCG_OVERRIDE__GRBM_CGTT_SCLK_OVERRIDE));
    assert_eq!(c::ovr::GFXIP_GFX3D_CG, o(g::RLC_CGTT_MGCG_OVERRIDE__GFXIP_GFX3D_CG_OVERRIDE));
    assert_eq!(c::ovr::GFXIP_FGCG, o(g::RLC_CGTT_MGCG_OVERRIDE__GFXIP_FGCG_OVERRIDE));
    assert_eq!(c::ovr::GFXIP_REPEATER_FGCG, o(g::RLC_CGTT_MGCG_OVERRIDE__GFXIP_REPEATER_FGCG_OVERRIDE));
    assert_eq!(c::ovr::PERFMON_CLOCK_STATE, o(g::RLC_CGTT_MGCG_OVERRIDE__PERFMON_CLOCK_STATE));
    assert_eq!(c::GUI_IDLE_INTS, o(g::CP_INT_CNTL__CMP_BUSY_INT_ENABLE) | o(g::CP_INT_CNTL__CNTX_BUSY_INT_ENABLE) | o(g::CP_INT_CNTL__CNTX_EMPTY_INT_ENABLE) | o(g::CP_INT_CNTL__GFX_IDLE_INT_ENABLE));
    assert_eq!(c::GUI_IDLE_INTS, o(g::CP_INT_CNTL_RING0__CMP_BUSY_INT_ENABLE) | o(g::CP_INT_CNTL_RING0__CNTX_BUSY_INT_ENABLE) | o(g::CP_INT_CNTL_RING0__CNTX_EMPTY_INT_ENABLE) | o(g::CP_INT_CNTL_RING0__GFX_IDLE_INT_ENABLE));
    assert_eq!(c::SAFE_MODE_ENTER, o(g::RLC_SAFE_MODE__CMD) | 1 << g::RLC_SAFE_MODE__MESSAGE.shift);
    assert_eq!(c::HDP_RC_MEM_CLK_SOFT_OVERRIDE, o(hdp_7_0_0::f::HDP_CLK_CNTL__RC_MEM_CLK_SOFT_OVERRIDE));
    assert_eq!(c::SELFRING_ON, o(nbif_6_3_1::f::BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_CNTL__DOORBELL_SELFRING_GPA_APER_EN) | o(nbif_6_3_1::f::BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_CNTL__DOORBELL_SELFRING_GPA_APER_MODE));
    assert_eq!(c::lsdma_on(0), o(lsdma_7_0_0::f::LSDMA_MEM_POWER_CTRL__MEM_POWER_CTRL_EN));
    assert_eq!(c::athub_mgcg(0) | c::athub_ls(0), o(athub_4_1_0::f::ATHUB_MISC_CNTL__CG_ENABLE) | o(athub_4_1_0::f::ATHUB_MISC_CNTL__CG_MEM_LS_ENABLE));
    assert_eq!(c::dagb_gated(u32::MAX), !(o(mmhub_4_1_0::f::DAGB0_CNTL_MISC2__DISABLE_RDRET_TAP_CHAIN_FGCG) | o(mmhub_4_1_0::f::DAGB0_CNTL_MISC2__DISABLE_WRRET_TAP_CHAIN_FGCG)));
    assert_eq!(c::sdma_cgcg(0), o(g::SDMA0_RLC_CGCG_CTRL__CGCG_INT_ENABLE));
    assert_eq!(c::dagb_gated(u32::MAX), !(o(mmhub_4_1_0::f::DAGB1_CNTL_MISC2__DISABLE_RDRET_TAP_CHAIN_FGCG) | o(mmhub_4_1_0::f::DAGB1_CNTL_MISC2__DISABLE_WRRET_TAP_CHAIN_FGCG)));
    let cg = |f: Field| (f.mask, u32::from(f.shift));
    assert_eq!((c::cgcg::CGCG_EN, c::cgcg::CGLS_EN), (o(g::RLC_CGCG_CGLS_CTRL__CGCG_EN), o(g::RLC_CGCG_CGLS_CTRL__CGLS_EN)));
    assert_eq!((c::cgcg::CGCG_GFX_IDLE_THRESHOLD, c::cgcg::CGCG_GFX_IDLE_THRESHOLD_SHIFT), cg(g::RLC_CGCG_CGLS_CTRL__CGCG_GFX_IDLE_THRESHOLD));
    assert_eq!((c::cgcg::CGLS_REP_COMPANSAT_DELAY, c::cgcg::CGLS_REP_COMPANSAT_DELAY_SHIFT), cg(g::RLC_CGCG_CGLS_CTRL__CGLS_REP_COMPANSAT_DELAY));
    assert_eq!((c::cgcg::CGCG_EN | c::cgcg::CGLS_EN, c::cgcg::CGCG_GFX_IDLE_THRESHOLD), (o(g::RLC_CGCG_CGLS_CTRL_3D__CGCG_EN) | o(g::RLC_CGCG_CGLS_CTRL_3D__CGLS_EN), o(g::RLC_CGCG_CGLS_CTRL_3D__CGCG_GFX_IDLE_THRESHOLD)));
    assert_eq!((g::CP_RB_WPTR_POLL_CNTL__POLL_FREQUENCY.shift, c::IDLE_POLL_COUNT_SHIFT), (0, u32::from(g::CP_RB_WPTR_POLL_CNTL__IDLE_POLL_COUNT.shift)));
    assert!(c::POLL_FREQUENCY & !o(g::CP_RB_WPTR_POLL_CNTL__POLL_FREQUENCY) == 0 && (c::IDLE_POLL_COUNT << c::IDLE_POLL_COUNT_SHIFT) & !o(g::CP_RB_WPTR_POLL_CNTL__IDLE_POLL_COUNT) == 0);
    assert_eq!(o(g::CP_RB_WPTR_POLL_CNTL__POLL_FREQUENCY) | o(g::CP_RB_WPTR_POLL_CNTL__IDLE_POLL_COUNT), u32::MAX, "both fields fill the register");
    assert_eq!(c::sdma_trap_on(0), o(g::SDMA0_CNTL__TRAP_ENABLE));
    let vm = [g::GCVM_CONTEXT1_CNTL__RANGE_PROTECTION_FAULT_ENABLE_INTERRUPT, g::GCVM_CONTEXT1_CNTL__DUMMY_PAGE_PROTECTION_FAULT_ENABLE_INTERRUPT, g::GCVM_CONTEXT1_CNTL__PDE0_PROTECTION_FAULT_ENABLE_INTERRUPT, g::GCVM_CONTEXT1_CNTL__VALID_PROTECTION_FAULT_ENABLE_INTERRUPT, g::GCVM_CONTEXT1_CNTL__READ_PROTECTION_FAULT_ENABLE_INTERRUPT, g::GCVM_CONTEXT1_CNTL__WRITE_PROTECTION_FAULT_ENABLE_INTERRUPT, g::GCVM_CONTEXT1_CNTL__EXECUTE_PROTECTION_FAULT_ENABLE_INTERRUPT];
    assert_eq!(rdna4_core::hub41::f::CONTEXT_FAULT_INTERRUPTS, vm.iter().fold(0, |a, f| a | f.mask));
}

/// GFXOFF's ranges in the model end right after the header's last register of each segment.
#[test]
fn gfxoffs_ranges_are_the_whole_gc_header() {
    for seg in 0..2u8 {
        let last = gc_12_0_0::REGS.iter().filter(|r| r.base_idx == seg).map(|r| r.offset).max().unwrap();
        assert_eq!(rdna4_core::cg12::GFXOFF_SEG_END[usize::from(seg)], last + 1, "segment {seg}");
    }
    assert!(gc_12_0_0::REGS.iter().all(|r| r.base_idx < 2), "GC 12 has two segments");
}

/// Linux's arithmetic gives the trace's values from the trace's reads (init.txt 9908-9950).
#[test]
fn the_steps_give_the_traces_writes_from_its_reads() {
    use rdna4_core::cg12 as c;
    assert_eq!((c::coarse_override(0x7FF), c::cgcg_ctrl(0x1003C), c::cgcg_ctrl(0x3C), c::POLL_CNTL), (0x767, 0x363F, 0x363F, 0x0090_0100));
    assert_eq!((c::gui_idle(0x85C0_0000), c::sdma_cgcg(0x0040_0000)), (0x85FC_0000, 0x0040_0002));
    let mut v = 0x767;
    let mut seen = std::vec::Vec::new();
    for step in c::OVERRIDE_STEPS {
        v = step(v);
        seen.push(v);
    }
    assert_eq!(seen, [0x741, 0x540, 0x440, 0x040]);
    assert_eq!((0xF | c::HDP_RC_MEM_CLK_SOFT_OVERRIDE, c::hdp_mem_off(0x9F50_9F50), c::hdp_mem_sd(0x9F50_9F50)), (0x0800_000F, 0x9F50_9F50, 0x9F59_9F59));
    assert_eq!((c::dagb_gated(0x40), c::athub_ls(c::athub_mgcg(0x5383_15C8))), (0x40, 0x5383_15C8));
    assert_eq!((c::lsdma_off(0), c::lsdma_on(0)), (0, 1));
    assert_eq!(c::sdma_trap_on(0x2441), 0x2441);
    assert_eq!(0x03FF_FC07 | rdna4_core::hub41::f::CONTEXT_FAULT_INTERRUPTS, 0x03FF_FC07);
}
