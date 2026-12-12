//! Wave 45 (DR): the read-only take-over of what the firmware lit on the RX 9070 XT's display (plan/spec/gpu-rdna4.md
//! piece 16; section 6, "The display take-over"). Reads only, through `DcnBus`, which has no write: no display
//! register is written, the DMUB is not started, and nothing is put back because nothing was changed.
//!
//! V1's read gates in V1's order (the 780M's `attach::reg_gates` is the same shape over DCN 3.1.4): (1-2) PCI and the
//! GOP window are the card's attach's (`rdna4::attach`), (3) a display is there (the table's DMU and CC_DC_PIPE_DIS
//! answering), (4) VRAM's size and MC base come from the caller, (5) the DMUB's state is read and reported, never a
//! reason to stop (the secure processor's DMUB load holds it in reset, init.txt 1961), (6) a pipe's blocks are read
//! only while its power domain reads powered, (7) what could hold a flip, (8) report only. A block that answers all
//! ones counts as not driving, never as a panic, and ends the reading (`dcnbus::Reader`).
//!
//! Which registers are read unconditionally: only those Linux's start read on the firmware's state
//! (`linuxseq/dcn/lit.txt`, the trace's first reads, plus the DMUB's three of init 1961-1963). Every other register
//! sits behind its block's enable as read: an OTG's timing, ODM width and DTO only while OTG_MASTER_EN reads on, a
//! DIG's stream registers and its DP only while DIG_BE_CLK_EN reads on, an MPCC's TOP_SEL only while its OPP_ID
//! names an OPP, a HUBP behind its domain and its clock, a DSC behind its domain. The registers of a live block that
//! Linux's trace only wrote (OTG0's totals, DP_DTO0, HUBP0's surface) are listed in section 7's row `display-reads`
//! and held there by a test. The HPO encoders are not read at all: the trace never touches them, the output is DIO,
//! and `dccg401_init` gates their clocks with a warning about a DCN hang.
//!
//! What is read, and Linux's reader of it: CC_DC_PIPE_DIS (dcn401_resource_construct), the DMUB's CNTL, CNTL2 and
//! SCRATCH0 (dmub_dcn401.c), the DIG and its DP link (`dcn401_is_dig_enabled`), each OTG (`optc31_read_otg_state`,
//! dcn31_optc.c:244; `optc2_get_optc_source`), the DCCG's pixel clock (`dccg401_get_pixel_rate_div`, the DTO of
//! `dccg401_set_dp_dto`), the MPC tree (`mpc1_read_mpcc_state`), the power domains (dcn32_hwseq.c:167, :1507), each
//! HUBP and DPP (`hubp401_read_state`, dcn401_hubp.c:899; `dpp401_read_state`), DET (dcn401_hubbub.c), DSC
//! (`dsc401_read_state`, dcn401_dsc.c:96), HPO (`dcn401_setup_hpo_hw_control`'s register), the display clocks
//! (DENTIST_DISPCLK_CNTL, DPPCLK_CTRL).

use super::dcnbus::{DcnBus, Reader, Unread, Val};
use super::dcnlit::{Ctx, Dig, Dsc, Lit, Mpcc, NOT_READ, Otg, Plane, Stop, Top};
use dcn401_regs::Reg;
use super::dcnmap::{DcnMap, inst as i, one};
use dcn401_regs::dcn_4_1_0::f;

/// The take-over: everything it reads, read once, in Linux's order of pieces.
pub fn take<B: DcnBus>(bus: &mut B, map: &DcnMap, ctx: Ctx) -> Lit {
    let mut r = Reader::new(bus, map);
    let mut lit = Lit { ctx, stop: None, top: Top::NONE, otg: [Otg::NONE; 4], plane: [Plane::NONE; 4], mpcc: [Mpcc::NONE; 4], dig: [Dig::NONE; 4], dsc: [Dsc::NONE; 4], reads: 0, all_ones: 0 };
    lit.top.pipe_dis = r.get(one::PIPE_DIS);
    let Ok(pipe_dis) = lit.top.pipe_dis else {
        lit.stop = Some(Stop::Gone(lit.top.pipe_dis.err().unwrap_or(Unread::Failed)));
        (lit.reads, lit.all_ones) = (r.reads, r.all_ones);
        return lit;
    };
    let fused = f::CC_DC_PIPE_DIS__DC_PIPE_DIS.get(pipe_dis);
    let harvested = if f::CC_DC_PIPE_DIS__DC_FULL_DIS.get(pipe_dis) != 0 {
        Some("CC_DC_PIPE_DIS says the whole display is harvested (DC_FULL_DIS)")
    } else if fused & 1 != 0 {
        Some("CC_DC_PIPE_DIS says pipe 0 is fused off")
    } else {
        None
    };
    if let Some(why) = harvested {
        lit.stop = Some(Stop::Harvested(why));
        (lit.reads, lit.all_ones) = (r.reads, r.all_ones);
        return lit;
    }
    let here = |k: usize| fused & (1 << k) == 0;
    lit.top.pinstraps = r.get(one::PINSTRAPS);
    lit.top.dmub_cntl = r.get(one::DMCUB_CNTL);
    lit.top.dmub_cntl2 = r.get(one::DMCUB_CNTL2);
    lit.top.dmub_scratch0 = r.get(one::DMCUB_SCRATCH0);
    for k in (0..4).filter(|k| here(*k)) {
        lit.dig[k] = dig(&mut r, k);
    }
    lit.top.pixel_rate_div = r.get(one::PIXEL_RATE_DIV);
    for k in (0..4).filter(|k| here(*k)) {
        lit.otg[k] = otg(&mut r, k);
        lit.mpcc[k] = mpcc(&mut r, k);
    }
    for k in (0..4).filter(|k| here(*k)) {
        lit.plane[k] = plane(&mut r, k);
        lit.dsc[k] = dsc(&mut r, k);
    }
    lit.top.hpo = r.get(one::HPO_TOP);
    lit.top.dispclk = r.get(one::DISPCLK);
    lit.top.dppclk = r.get(one::DPPCLK);
    (lit.reads, lit.all_ones) = (r.reads, r.all_ones);
    lit
}

/// A register read only while `on` reads true; otherwise why not.
fn behind<B: DcnBus>(r: &mut Reader<B>, on: Result<bool, Unread>, reg: Reg) -> Val {
    match on {
        Ok(true) => r.get(reg),
        Ok(false) => NOT_READ,
        Err(e) => Err(e),
    }
}

/// The back end's clock and enable always (Linux's `dcn401_is_dig_enabled` read all four); the rest only while the
/// back end's clock runs.
fn dig<B: DcnBus>(r: &mut Reader<B>, k: usize) -> Dig {
    let mut d = Dig { be_clk: r.get(i::DIG_BE_CLK[k]), be_en: r.get(i::DIG_BE_EN[k]), ..Dig::NONE };
    let clock = d.clock_on();
    d.be_cntl = behind(r, clock, i::DIG_BE_CNTL[k]);
    d.fe_cntl = behind(r, clock, i::DIG_FE_CNTL[k]);
    d.dp_link = behind(r, clock, i::DP_LINK[k]);
    d.dp_stream = behind(r, clock, i::DP_STREAM[k]);
    d
}

/// The control, double buffer, ODM source and input and VTG always (Linux read them on all four); the timing, the
/// lock, the ODM width and the DTO only while the OTG runs.
fn otg<B: DcnBus>(r: &mut Reader<B>, k: usize) -> Otg {
    let mut o = Otg { control: r.get(i::OTG_CONTROL[k]), ..Otg::NONE };
    o.double_buffer = r.get(i::OTG_DOUBLE_BUFFER[k]);
    o.odm = r.get(i::ODM_SOURCE[k]);
    o.vtg = r.get(i::VTG_CONTROL[k]);
    let on = o.enabled();
    o.h_total = behind(r, on, i::OTG_H_TOTAL[k]);
    o.v_total = behind(r, on, i::OTG_V_TOTAL[k]);
    o.h_blank = behind(r, on, i::OTG_H_BLANK[k]);
    o.v_blank = behind(r, on, i::OTG_V_BLANK[k]);
    o.h_sync = behind(r, on, i::OTG_H_SYNC[k]);
    o.v_sync = behind(r, on, i::OTG_V_SYNC[k]);
    o.h_timing = behind(r, on, i::OTG_H_TIMING[k]);
    o.lock = behind(r, on, i::OTG_LOCK[k]);
    o.odm_width = behind(r, on, i::ODM_WIDTH[k]);
    o.pixel_rate = behind(r, on, i::PIXEL_RATE_CNTL[k]);
    o.dto_phase = behind(r, on, i::DTO_PHASE[k]);
    o.dto_modulo = behind(r, on, i::DTO_MODULO[k]);
    o
}

/// OPP_ID and the output mux always; TOP_SEL only for an MPCC that feeds an OPP (0xf: idle).
fn mpcc<B: DcnBus>(r: &mut Reader<B>, k: usize) -> Mpcc {
    let opp = r.get(i::MPCC_OPP[k]);
    let out_mux = r.get(i::MPC_OUT[k]);
    let used = super::dcnbus::field(opp, f::MPCC0_MPCC_OPP_ID__MPCC_OPP_ID).map(|o| o != 0xf);
    Mpcc { opp, top: behind(r, used, i::MPCC_TOP[k]), out_mux }
}

/// A HUBP and its DPP only while their domain reads powered; the surface only while the HUBP's clock runs.
fn plane<B: DcnBus>(r: &mut Reader<B>, k: usize) -> Plane {
    let mut p = Plane { domain: r.get(i::HUBP_DOMAIN[k]), ..Plane::NONE };
    let gated: Val = Err(Unread::Gated);
    if p.powered() != Ok(true) {
        return Plane { cntl: gated, clk: gated, dpp: gated, ..p };
    }
    p.cntl = r.get(i::HUBP_CNTL[k]);
    p.clk = r.get(i::HUBP_CLK[k]);
    p.dpp = r.get(i::DPP_CONTROL[k]);
    p.det = r.get(i::DET_CTRL[k]);
    p.flip_control2 = r.get(i::FLIP_CONTROL2[k]);
    if p.clock_on() != Ok(true) {
        return p;
    }
    p.config = r.get(i::SURFACE_CONFIG[k]);
    p.tiling = r.get(i::TILING[k]);
    p.viewport = r.get(i::VIEWPORT[k]);
    p.viewport_start = r.get(i::VIEWPORT_START[k]);
    p.pitch = r.get(i::PITCH[k]);
    p.addr_hi = r.get(i::ADDRESS_HIGH[k]);
    p.addr_lo = r.get(i::ADDRESS[k]);
    p.surface_control = r.get(i::SURFACE_CONTROL[k]);
    p.flip_control = r.get(i::FLIP_CONTROL[k]);
    p.vmid = r.get(i::VMID[k]);
    p.inuse_hi = r.get(i::INUSE_HIGH[k]);
    p.inuse_lo = r.get(i::INUSE[k]);
    p
}

fn dsc<B: DcnBus>(r: &mut Reader<B>, k: usize) -> Dsc {
    let d = Dsc { domain: r.get(i::DSC_DOMAIN[k]), top: NOT_READ, config1: NOT_READ, forward: NOT_READ };
    if d.powered() != Ok(true) {
        let gated: Val = Err(Unread::Gated);
        return Dsc { top: gated, config1: gated, forward: gated, ..d };
    }
    Dsc { top: r.get(i::DSC_TOP[k]), config1: r.get(i::DSCC_CONFIG1[k]), forward: r.get(i::DSC_FORWARD[k]), ..d }
}
