//! Wave 50: what Linux 7.3.1 does to this card after its blocks started (`amdgpu_device_ip_late_init`,
//! A:amdgpu_device.c:2742-2815), the trace's section late (init.txt 9823-9950), as registers and arithmetic:
//!
//! - the fence driver's trap enable of both copy engines (`sdma_v7_0_set_trap_irq_state` A:sdma_v7_0.c:1528-1544:
//!   TRAP_ENABLE into what SDMAx_CNTL read);
//! - `soc24_common_late_init` (A:soc24.c:402-424): the self-ring doorbell aperture
//!   (`nbif_v6_3_1_enable_doorbell_selfring_aperture` A:nbif_v6_3_1.c:319-339) at the doorbell BAR's address;
//! - `gmc_v12_0_late_init` (A:gmc_v12_0.c:676-686): `amdgpu_irq_get(vm_fault)`, which sets the fault interrupts of
//!   all sixteen contexts of MMHUB, then of GFXHUB (`amdgpu_gmc_set_vm_fault_masks` A:amdgpu_gmc.c:1022-1045);
//! - `amdgpu_device_set_cg_state(GATE)` with this card's `cg_flags` (GC 12.0.1, A:soc24.c:368-385): HDP
//!   (`hdp_v7_0_update_clock_gating` A:hdp_v7_0.c:30-110, HDP_SD), MMHUB's and ATHUB's medium grain gating
//!   (A:mmhub_v4_1_0.c:534-614, A:athub_v4_1_0.c:57-110), the graphics block's
//!   (`gfx_v12_0_update_gfx_clock_gating` A:gfx_v12_0.c:4344-4370) under the RLC's safe mode;
//! - `amdgpu_device_set_pg_state(GATE)`: LSDMA's memory power gating (A:lsdma_v7_0.c:104-115); GC 12 then only
//!   drops its GFXOFF request (`amdgpu_gfx_off_ctrl`), which is no bus access.
//!
//! Each `def != data` of Linux's is kept: a register is written only when the value changes, so what a stage
//! writes follows from what the card answered. Offsets are the generated headers' (`rdna4-regs`' test).

use crate::ipfacts::hw;
use crate::regmap::Reg;

const fn r(name: &'static str, hw_id: u16, base_index: u8, offset: u32) -> Reg {
    Reg { name, hw_id, base_index, offset }
}

pub const RLC_CNTL: Reg = r("RLC_CNTL", hw::GC, 1, 0x4C00);
pub const RLC_SAFE_MODE: Reg = r("RLC_SAFE_MODE", hw::GC, 1, 0x0980);
pub const RLC_CGTT_MGCG_OVERRIDE: Reg = r("RLC_CGTT_MGCG_OVERRIDE", hw::GC, 1, 0x4C48);
pub const RLC_CGCG_CGLS_CTRL: Reg = r("RLC_CGCG_CGLS_CTRL", hw::GC, 1, 0x4C49);
pub const RLC_CGCG_CGLS_CTRL_3D: Reg = r("RLC_CGCG_CGLS_CTRL_3D", hw::GC, 1, 0x4CC5);
pub const CP_RB_WPTR_POLL_CNTL: Reg = r("CP_RB_WPTR_POLL_CNTL", hw::GC, 0, 0x0F62);
pub const CP_INT_CNTL: Reg = r("CP_INT_CNTL", hw::GC, 0, 0x1DE9);
pub const SDMA0_RLC_CGCG_CTRL: Reg = r("SDMA0_RLC_CGCG_CTRL", hw::GC, 0, 0x0055);
pub const SDMA1_RLC_CGCG_CTRL: Reg = r("SDMA1_RLC_CGCG_CTRL", hw::GC, 0, 0x0655);
pub const SDMA1_CNTL: Reg = r("SDMA1_CNTL", hw::GC, 0, 0x060D);
pub const HDP_CLK_CNTL: Reg = r("HDP_CLK_CNTL", hw::HDP, 0, 0x00D5);
pub const HDP_MEM_POWER_CTRL: Reg = r("HDP_MEM_POWER_CTRL", hw::HDP, 0, 0x00D4);
pub const DAGB0_CNTL_MISC2: Reg = r("DAGB0_CNTL_MISC2", hw::MMHUB, 0, 0x00A1);
pub const DAGB1_CNTL_MISC2: Reg = r("DAGB1_CNTL_MISC2", hw::MMHUB, 0, 0x023E);
pub const ATHUB_MISC_CNTL: Reg = r("ATHUB_MISC_CNTL", hw::ATHUB, 0, 0x0080);
pub const LSDMA_MEM_POWER_CTRL: Reg = r("LSDMA_MEM_POWER_CTRL", hw::LSDMA, 0, 0x006A);
pub const SELFRING_BASE_LOW: Reg = r("BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_BASE_LOW", hw::NBIF, 2, 0x00F4);
pub const SELFRING_BASE_HIGH: Reg = r("BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_BASE_HIGH", hw::NBIF, 2, 0x00F3);
pub const SELFRING_CNTL: Reg = r("BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_CNTL", hw::NBIF, 2, 0x00F5);

/// The registers of the graphics block's clock gating, for the model and the stage's write list.
pub const GC_CG: [Reg; 9] = [RLC_SAFE_MODE, RLC_CGTT_MGCG_OVERRIDE, RLC_CGCG_CGLS_CTRL, RLC_CGCG_CGLS_CTRL_3D, CP_RB_WPTR_POLL_CNTL, CP_INT_CNTL, SDMA0_RLC_CGCG_CTRL, SDMA1_RLC_CGCG_CTRL, RLC_CNTL];

/// RLC_SAFE_MODE: CMD, and MESSAGE 1 for entering (A:gfx_v12_0.c:4031-4046); CMD alone leaves it (:4048-4052).
pub const SAFE_MODE_CMD: u32 = 0x1;
pub const SAFE_MODE_ENTER: u32 = SAFE_MODE_CMD | 1 << 1;
/// RLC_CNTL.RLC_ENABLE_F32 (`gfx_v12_0_is_rlc_enabled`): without it Linux enters no safe mode (and still gates).
pub const RLC_ENABLE_F32: u32 = 0x1;

/// RLC_CGTT_MGCG_OVERRIDE's fields (gc_12_0_0_sh_mask.h).
pub mod ovr {
    pub const RLC_REPEATER_FGCG: u32 = 1 << 0;
    pub const RLC_CGTT_SCLK: u32 = 1 << 1;
    pub const GFXIP_MGCG: u32 = 1 << 2;
    pub const GFXIP_CGCG: u32 = 1 << 3;
    pub const GFXIP_CGLS: u32 = 1 << 4;
    pub const GRBM_CGTT_SCLK: u32 = 1 << 5;
    pub const GFXIP_GFX3D_CG: u32 = 1 << 7;
    pub const GFXIP_FGCG: u32 = 1 << 8;
    pub const GFXIP_REPEATER_FGCG: u32 = 1 << 9;
    pub const PERFMON_CLOCK_STATE: u32 = 1 << 10;
}

/// `gfx_v12_0_update_coarse_grain_clock_gating(true)` (:4153-4230) with CGCG, CGLS, 3D_CGCG and 3D_CGLS.
pub const fn coarse_override(v: u32) -> u32 {
    v & !(ovr::GFXIP_CGCG | ovr::GFXIP_CGLS | ovr::GFXIP_GFX3D_CG)
}

/// RLC_CGCG_CGLS_CTRL's fields (the 3D twin has the same).
pub mod cgcg {
    pub const CGCG_EN: u32 = 1 << 0;
    pub const CGLS_EN: u32 = 1 << 1;
    pub const CGLS_REP_COMPANSAT_DELAY_SHIFT: u32 = 2;
    pub const CGLS_REP_COMPANSAT_DELAY: u32 = 0x0000_00FC;
    pub const CGCG_GFX_IDLE_THRESHOLD_SHIFT: u32 = 8;
    pub const CGCG_GFX_IDLE_THRESHOLD: u32 = 0x07FF_FF00;
    /// The values Linux writes (gfx_v12_0.c:4172-4185).
    pub const IDLE_THRESHOLD: u32 = 0x36;
    pub const REP_COMPANSAT_DELAY: u32 = 0xF;
}

/// RLC_CGCG_CGLS_CTRL and its 3D twin (same fields): the idle threshold 0x36 with CGCG_EN, the delay 0xF with
/// CGLS_EN ("enable cgcg FSM(0x0000363F)").
pub const fn cgcg_ctrl(v: u32) -> u32 {
    use cgcg::*;
    (v & !(CGCG_GFX_IDLE_THRESHOLD | CGLS_REP_COMPANSAT_DELAY)) | IDLE_THRESHOLD << CGCG_GFX_IDLE_THRESHOLD_SHIFT | CGCG_EN | REP_COMPANSAT_DELAY << CGLS_REP_COMPANSAT_DELAY_SHIFT | CGLS_EN
}

/// CP_RB_WPTR_POLL_CNTL.POLL_FREQUENCY (bits 0-15) and IDLE_POLL_COUNT (bits 16-31): the whole register.
pub const POLL_FREQUENCY: u32 = 0x0100;
pub const IDLE_POLL_COUNT_SHIFT: u32 = 16;
pub const IDLE_POLL_COUNT: u32 = 0x0090;
/// What Linux writes there ("set IDLE_POLL_COUNT(0x00900100)"): both fields fill it, so nothing of the read stays.
pub const POLL_CNTL: u32 = POLL_FREQUENCY | IDLE_POLL_COUNT << IDLE_POLL_COUNT_SHIFT;

/// CMP_BUSY, CNTX_BUSY, CNTX_EMPTY and GFX_IDLE_INT_ENABLE (bits 18-21), the same in CP_INT_CNTL and
/// CP_INT_CNTL_RING0: the interrupts the RLC sees the engine go idle by. Written whatever was read (no `def`).
pub const GUI_IDLE_INTS: u32 = 0x003C_0000;

pub const fn gui_idle(v: u32) -> u32 {
    v | GUI_IDLE_INTS
}

/// SDMAx_RLC_CGCG_CTRL.CGCG_INT_ENABLE.
pub const SDMA_CGCG_INT_ENABLE: u32 = 1 << 1;

/// SDMAx_RLC_CGCG_CTRL with CGCG_INT_ENABLE, written whatever was read.
pub const fn sdma_cgcg(v: u32) -> u32 {
    v | SDMA_CGCG_INT_ENABLE
}

/// `gfx_v12_0_update_medium_grain_clock_gating(true)` (:4232-4268) with MGCG.
pub const fn mgcg_override(v: u32) -> u32 {
    v & !(ovr::GRBM_CGTT_SCLK | ovr::RLC_CGTT_SCLK | ovr::GFXIP_MGCG)
}

/// `gfx_v12_0_update_repeater_fgcg(true)` (:4270-4288).
pub const fn repeater_override(v: u32) -> u32 {
    v & !(ovr::GFXIP_REPEATER_FGCG | ovr::RLC_REPEATER_FGCG)
}

/// `gfx_v12_0_update_sram_fgcg(true)` (:4290-4305).
pub const fn sram_override(v: u32) -> u32 {
    v & !ovr::GFXIP_FGCG
}

/// `gfx_v12_0_update_perf_clk(true)` (:4057-4074).
pub const fn perf_override(v: u32) -> u32 {
    v & !ovr::PERFMON_CLOCK_STATE
}

/// The four steps that each read RLC_CGTT_MGCG_OVERRIDE and write it changed, after the coarse grain's, in
/// Linux's order (:4351-4357).
pub const OVERRIDE_STEPS: [fn(u32) -> u32; 4] = [mgcg_override, repeater_override, sram_override, perf_override];

/// HDP_CLK_CNTL.RC_MEM_CLK_SOFT_OVERRIDE: on around the change, off after it.
pub const HDP_RC_MEM_CLK_SOFT_OVERRIDE: u32 = 1 << 27;
/// HDP_MEM_POWER_CTRL: ATOMIC_ and RC_MEM_POWER_ CTRL_EN, LS_EN, DS_EN, SD_EN (bits 0-3 and 16-19).
const HDP_MEM_POWER_ALL: u32 = 0x000F_000F;
const HDP_MEM_POWER_SD: u32 = 1 << 3 | 1 << 19;
const HDP_MEM_POWER_CTRL_EN: u32 = 1 << 0 | 1 << 16;

/// HDP_MEM_POWER_CTRL with every gating bit off ("disable clock and power gating before any changing").
pub const fn hdp_mem_off(v: u32) -> u32 {
    v & !HDP_MEM_POWER_ALL
}

/// The same with HDP_SD (this card's only HDP flag) and both CTRL_EN bits on.
pub const fn hdp_mem_sd(v: u32) -> u32 {
    hdp_mem_off(v) | HDP_MEM_POWER_SD | HDP_MEM_POWER_CTRL_EN
}

/// DAGBx_CNTL_MISC2's fields (the same in DAGB0 and DAGB1).
pub const DISABLE_RDRET_TAP_CHAIN_FGCG: u32 = 1 << 7;
pub const DISABLE_WRRET_TAP_CHAIN_FGCG: u32 = 1 << 8;

/// DAGBx_CNTL_MISC2 with both disables cleared (MC_MGCG).
pub const fn dagb_gated(v: u32) -> u32 {
    v & !(DISABLE_RDRET_TAP_CHAIN_FGCG | DISABLE_WRRET_TAP_CHAIN_FGCG)
}

/// ATHUB_MISC_CNTL.CG_ENABLE (ATHUB_MGCG) and CG_MEM_LS_ENABLE (ATHUB_LS).
pub const ATHUB_CG_ENABLE: u32 = 1 << 6;
pub const ATHUB_CG_MEM_LS_ENABLE: u32 = 1 << 7;

/// ATHUB_MISC_CNTL with CG_ENABLE, then with CG_MEM_LS_ENABLE: two read-modify-writes.
pub const fn athub_mgcg(v: u32) -> u32 {
    v | ATHUB_CG_ENABLE
}

pub const fn athub_ls(v: u32) -> u32 {
    v | ATHUB_CG_MEM_LS_ENABLE
}

/// LSDMA_MEM_POWER_CTRL.MEM_POWER_CTRL_EN: written off, then on.
pub const LSDMA_MEM_POWER_CTRL_EN: u32 = 1 << 0;

pub const fn lsdma_off(v: u32) -> u32 {
    v & !LSDMA_MEM_POWER_CTRL_EN
}

pub const fn lsdma_on(v: u32) -> u32 {
    lsdma_off(v) | LSDMA_MEM_POWER_CTRL_EN
}

/// BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_CNTL with EN and MODE, SIZE 0.
pub const SELFRING_ON: u32 = 1 << 0 | 1 << 1;

/// SDMAx_CNTL.TRAP_ENABLE (`sdma_v7_0_set_trap_irq_state`, enabled for each engine's fence).
pub const SDMA_TRAP_ENABLE: u32 = 1 << 0;

pub const fn sdma_trap_on(v: u32) -> u32 {
    v | SDMA_TRAP_ENABLE
}

/// The GC registers GFXOFF may power down, as dword offsets past each of GC's two bases: everything gc_12_0_0's
/// header names, segment 0 up to RAS_GE_SIGNATURE1 (0x214D), segment 1 up to GFX_IMU_I_RAM_DATA (0x5F91). The
/// copy engines' registers (segment 0 below 0xDA0) and GFXHUB's are among them: Linux holds GFXOFF off around
/// SDMA's register dump (A:sdma_v7_0.c:1640-1649) and reads nothing of GC bare but a fault's status (row
/// `gfxoff-gc-access`). `rdna4-regs`' test checks both ends against the header.
pub const GFXOFF_SEG_END: [u32; 2] = [0x214E, 0x5F92];
