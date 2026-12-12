//! Wave 45 (DR, plan/spec/gpu-rdna4.md piece 16): the display's registers, placed by the card's own DMU bases.
//!
//! Each block of a pipe comes four times (dcn401_resource.c:706-719: four timing generators, OPPs, DIGs, DSCs, HPO
//! encoders); the arrays below name the four instances from the generated constants of `dcn401-regs`, never by a
//! stride written here (the strides are checked against the trace's dwords in the tests). Fields are taken from
//! instance 0: instance k's layout is the same (checked). `DcnMap` turns a register into its BAR5 byte through the
//! card's discovery table, and refuses what a read must not touch (`refused`).

use crate::gpucore::disc::Discovery;
use alloc::vec::Vec;
use dcn401_regs::{Reg, dcn_4_1_0 as d};
use rdna4_core::ipfacts::hw;

/// The four instances of each register the take-over reads (`rdna4::dcntake`).
pub mod inst {
    use super::{Reg, d};
    pub const OTG_CONTROL: [Reg; 4] = [d::OTG0_OTG_CONTROL, d::OTG1_OTG_CONTROL, d::OTG2_OTG_CONTROL, d::OTG3_OTG_CONTROL];
    pub const OTG_H_TOTAL: [Reg; 4] = [d::OTG0_OTG_H_TOTAL, d::OTG1_OTG_H_TOTAL, d::OTG2_OTG_H_TOTAL, d::OTG3_OTG_H_TOTAL];
    pub const OTG_V_TOTAL: [Reg; 4] = [d::OTG0_OTG_V_TOTAL, d::OTG1_OTG_V_TOTAL, d::OTG2_OTG_V_TOTAL, d::OTG3_OTG_V_TOTAL];
    pub const OTG_H_BLANK: [Reg; 4] = [d::OTG0_OTG_H_BLANK_START_END, d::OTG1_OTG_H_BLANK_START_END, d::OTG2_OTG_H_BLANK_START_END, d::OTG3_OTG_H_BLANK_START_END];
    pub const OTG_V_BLANK: [Reg; 4] = [d::OTG0_OTG_V_BLANK_START_END, d::OTG1_OTG_V_BLANK_START_END, d::OTG2_OTG_V_BLANK_START_END, d::OTG3_OTG_V_BLANK_START_END];
    pub const OTG_H_SYNC: [Reg; 4] = [d::OTG0_OTG_H_SYNC_A, d::OTG1_OTG_H_SYNC_A, d::OTG2_OTG_H_SYNC_A, d::OTG3_OTG_H_SYNC_A];
    pub const OTG_V_SYNC: [Reg; 4] = [d::OTG0_OTG_V_SYNC_A, d::OTG1_OTG_V_SYNC_A, d::OTG2_OTG_V_SYNC_A, d::OTG3_OTG_V_SYNC_A];
    pub const OTG_H_TIMING: [Reg; 4] = [d::OTG0_OTG_H_TIMING_CNTL, d::OTG1_OTG_H_TIMING_CNTL, d::OTG2_OTG_H_TIMING_CNTL, d::OTG3_OTG_H_TIMING_CNTL];
    pub const OTG_LOCK: [Reg; 4] = [d::OTG0_OTG_MASTER_UPDATE_LOCK, d::OTG1_OTG_MASTER_UPDATE_LOCK, d::OTG2_OTG_MASTER_UPDATE_LOCK, d::OTG3_OTG_MASTER_UPDATE_LOCK];
    pub const OTG_DOUBLE_BUFFER: [Reg; 4] = [d::OTG0_OTG_DOUBLE_BUFFER_CONTROL, d::OTG1_OTG_DOUBLE_BUFFER_CONTROL, d::OTG2_OTG_DOUBLE_BUFFER_CONTROL, d::OTG3_OTG_DOUBLE_BUFFER_CONTROL];
    pub const ODM_SOURCE: [Reg; 4] = [d::ODM0_OPTC_DATA_SOURCE_SELECT, d::ODM1_OPTC_DATA_SOURCE_SELECT, d::ODM2_OPTC_DATA_SOURCE_SELECT, d::ODM3_OPTC_DATA_SOURCE_SELECT];
    pub const ODM_WIDTH: [Reg; 4] = [d::ODM0_OPTC_WIDTH_CONTROL, d::ODM1_OPTC_WIDTH_CONTROL, d::ODM2_OPTC_WIDTH_CONTROL, d::ODM3_OPTC_WIDTH_CONTROL];
    pub const ODM_INPUT: [Reg; 4] = [d::ODM0_OPTC_INPUT_GLOBAL_CONTROL, d::ODM1_OPTC_INPUT_GLOBAL_CONTROL, d::ODM2_OPTC_INPUT_GLOBAL_CONTROL, d::ODM3_OPTC_INPUT_GLOBAL_CONTROL];
    pub const VTG_CONTROL: [Reg; 4] = [d::VTG0_CONTROL, d::VTG1_CONTROL, d::VTG2_CONTROL, d::VTG3_CONTROL];
    pub const PIXEL_RATE_CNTL: [Reg; 4] = [d::OTG0_PIXEL_RATE_CNTL, d::OTG1_PIXEL_RATE_CNTL, d::OTG2_PIXEL_RATE_CNTL, d::OTG3_PIXEL_RATE_CNTL];
    pub const DTO_PHASE: [Reg; 4] = [d::DP_DTO0_PHASE, d::DP_DTO1_PHASE, d::DP_DTO2_PHASE, d::DP_DTO3_PHASE];
    pub const DTO_MODULO: [Reg; 4] = [d::DP_DTO0_MODULO, d::DP_DTO1_MODULO, d::DP_DTO2_MODULO, d::DP_DTO3_MODULO];
    pub const MPCC_OPP: [Reg; 4] = [d::MPCC0_MPCC_OPP_ID, d::MPCC1_MPCC_OPP_ID, d::MPCC2_MPCC_OPP_ID, d::MPCC3_MPCC_OPP_ID];
    pub const MPCC_TOP: [Reg; 4] = [d::MPCC0_MPCC_TOP_SEL, d::MPCC1_MPCC_TOP_SEL, d::MPCC2_MPCC_TOP_SEL, d::MPCC3_MPCC_TOP_SEL];
    pub const MPC_OUT: [Reg; 4] = [d::MPC_OUT0_MUX, d::MPC_OUT1_MUX, d::MPC_OUT2_MUX, d::MPC_OUT3_MUX];
    pub const HUBP_CNTL: [Reg; 4] = [d::HUBP0_DCHUBP_CNTL, d::HUBP1_DCHUBP_CNTL, d::HUBP2_DCHUBP_CNTL, d::HUBP3_DCHUBP_CNTL];
    pub const HUBP_CLK: [Reg; 4] = [d::HUBP0_HUBP_CLK_CNTL, d::HUBP1_HUBP_CLK_CNTL, d::HUBP2_HUBP_CLK_CNTL, d::HUBP3_HUBP_CLK_CNTL];
    pub const SURFACE_CONFIG: [Reg; 4] = [d::HUBP0_DCSURF_SURFACE_CONFIG, d::HUBP1_DCSURF_SURFACE_CONFIG, d::HUBP2_DCSURF_SURFACE_CONFIG, d::HUBP3_DCSURF_SURFACE_CONFIG];
    pub const TILING: [Reg; 4] = [d::HUBP0_DCSURF_TILING_CONFIG, d::HUBP1_DCSURF_TILING_CONFIG, d::HUBP2_DCSURF_TILING_CONFIG, d::HUBP3_DCSURF_TILING_CONFIG];
    pub const VIEWPORT: [Reg; 4] = [d::HUBP0_DCSURF_PRI_VIEWPORT_DIMENSION, d::HUBP1_DCSURF_PRI_VIEWPORT_DIMENSION, d::HUBP2_DCSURF_PRI_VIEWPORT_DIMENSION, d::HUBP3_DCSURF_PRI_VIEWPORT_DIMENSION];
    pub const VIEWPORT_START: [Reg; 4] = [d::HUBP0_DCSURF_PRI_VIEWPORT_START, d::HUBP1_DCSURF_PRI_VIEWPORT_START, d::HUBP2_DCSURF_PRI_VIEWPORT_START, d::HUBP3_DCSURF_PRI_VIEWPORT_START];
    pub const PITCH: [Reg; 4] = [d::HUBPREQ0_DCSURF_SURFACE_PITCH, d::HUBPREQ1_DCSURF_SURFACE_PITCH, d::HUBPREQ2_DCSURF_SURFACE_PITCH, d::HUBPREQ3_DCSURF_SURFACE_PITCH];
    pub const ADDRESS: [Reg; 4] = [d::HUBPREQ0_DCSURF_PRIMARY_SURFACE_ADDRESS, d::HUBPREQ1_DCSURF_PRIMARY_SURFACE_ADDRESS, d::HUBPREQ2_DCSURF_PRIMARY_SURFACE_ADDRESS, d::HUBPREQ3_DCSURF_PRIMARY_SURFACE_ADDRESS];
    pub const ADDRESS_HIGH: [Reg; 4] = [d::HUBPREQ0_DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH, d::HUBPREQ1_DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH, d::HUBPREQ2_DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH, d::HUBPREQ3_DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH];
    pub const SURFACE_CONTROL: [Reg; 4] = [d::HUBPREQ0_DCSURF_SURFACE_CONTROL, d::HUBPREQ1_DCSURF_SURFACE_CONTROL, d::HUBPREQ2_DCSURF_SURFACE_CONTROL, d::HUBPREQ3_DCSURF_SURFACE_CONTROL];
    pub const FLIP_CONTROL: [Reg; 4] = [d::HUBPREQ0_DCSURF_FLIP_CONTROL, d::HUBPREQ1_DCSURF_FLIP_CONTROL, d::HUBPREQ2_DCSURF_FLIP_CONTROL, d::HUBPREQ3_DCSURF_FLIP_CONTROL];
    pub const FLIP_CONTROL2: [Reg; 4] = [d::HUBPREQ0_DCSURF_FLIP_CONTROL2, d::HUBPREQ1_DCSURF_FLIP_CONTROL2, d::HUBPREQ2_DCSURF_FLIP_CONTROL2, d::HUBPREQ3_DCSURF_FLIP_CONTROL2];
    pub const VMID: [Reg; 4] = [d::HUBPREQ0_VMID_SETTINGS_0, d::HUBPREQ1_VMID_SETTINGS_0, d::HUBPREQ2_VMID_SETTINGS_0, d::HUBPREQ3_VMID_SETTINGS_0];
    pub const INUSE: [Reg; 4] = [d::HUBPREQ0_DCSURF_SURFACE_EARLIEST_INUSE, d::HUBPREQ1_DCSURF_SURFACE_EARLIEST_INUSE, d::HUBPREQ2_DCSURF_SURFACE_EARLIEST_INUSE, d::HUBPREQ3_DCSURF_SURFACE_EARLIEST_INUSE];
    pub const INUSE_HIGH: [Reg; 4] = [d::HUBPREQ0_DCSURF_SURFACE_EARLIEST_INUSE_HIGH, d::HUBPREQ1_DCSURF_SURFACE_EARLIEST_INUSE_HIGH, d::HUBPREQ2_DCSURF_SURFACE_EARLIEST_INUSE_HIGH, d::HUBPREQ3_DCSURF_SURFACE_EARLIEST_INUSE_HIGH];
    pub const DPP_CONTROL: [Reg; 4] = [d::DPP_TOP0_DPP_CONTROL, d::DPP_TOP1_DPP_CONTROL, d::DPP_TOP2_DPP_CONTROL, d::DPP_TOP3_DPP_CONTROL];
    pub const DET_CTRL: [Reg; 4] = [d::DCHUBBUB_DET0_CTRL, d::DCHUBBUB_DET1_CTRL, d::DCHUBBUB_DET2_CTRL, d::DCHUBBUB_DET3_CTRL];
    pub const DIG_BE_CLK: [Reg; 4] = [d::DIG0_DIG_BE_CLK_CNTL, d::DIG1_DIG_BE_CLK_CNTL, d::DIG2_DIG_BE_CLK_CNTL, d::DIG3_DIG_BE_CLK_CNTL];
    pub const DIG_BE_EN: [Reg; 4] = [d::DIG0_DIG_BE_EN_CNTL, d::DIG1_DIG_BE_EN_CNTL, d::DIG2_DIG_BE_EN_CNTL, d::DIG3_DIG_BE_EN_CNTL];
    pub const DIG_BE_CNTL: [Reg; 4] = [d::DIG0_DIG_BE_CNTL, d::DIG1_DIG_BE_CNTL, d::DIG2_DIG_BE_CNTL, d::DIG3_DIG_BE_CNTL];
    pub const DIG_FE_CNTL: [Reg; 4] = [d::DIG0_DIG_FE_CNTL, d::DIG1_DIG_FE_CNTL, d::DIG2_DIG_FE_CNTL, d::DIG3_DIG_FE_CNTL];
    pub const DP_LINK: [Reg; 4] = [d::DP0_DP_LINK_CNTL, d::DP1_DP_LINK_CNTL, d::DP2_DP_LINK_CNTL, d::DP3_DP_LINK_CNTL];
    pub const DP_STREAM: [Reg; 4] = [d::DP0_DP_VID_STREAM_CNTL, d::DP1_DP_VID_STREAM_CNTL, d::DP2_DP_VID_STREAM_CNTL, d::DP3_DP_VID_STREAM_CNTL];
    pub const DSC_TOP: [Reg; 4] = [d::DSC_TOP0_DSC_TOP_CONTROL, d::DSC_TOP1_DSC_TOP_CONTROL, d::DSC_TOP2_DSC_TOP_CONTROL, d::DSC_TOP3_DSC_TOP_CONTROL];
    pub const DSCC_CONFIG1: [Reg; 4] = [d::DSCC0_DSCC_CONFIG1, d::DSCC1_DSCC_CONFIG1, d::DSCC2_DSCC_CONFIG1, d::DSCC3_DSCC_CONFIG1];
    pub const DSC_FORWARD: [Reg; 4] = [d::DSCRM0_DSCRM_DSC_FORWARD_CONFIG, d::DSCRM1_DSCRM_DSC_FORWARD_CONFIG, d::DSCRM2_DSCRM_DSC_FORWARD_CONFIG, d::DSCRM3_DSCRM_DSC_FORWARD_CONFIG];
    /// The power domains of HUBP/DPP 0..3 (dcn32_hubp_pg_control, dcn32_hwseq.c:167-202) and of DSC 0..3
    /// (dcn32_dsc_pg_status, dcn32_hwseq.c:1507).
    pub const HUBP_DOMAIN: [Reg; 4] = [d::DOMAIN0_PG_STATUS, d::DOMAIN1_PG_STATUS, d::DOMAIN2_PG_STATUS, d::DOMAIN3_PG_STATUS];
    pub const DSC_DOMAIN: [Reg; 4] = [d::DOMAIN16_PG_STATUS, d::DOMAIN17_PG_STATUS, d::DOMAIN18_PG_STATUS, d::DOMAIN19_PG_STATUS];
}

/// The registers of the whole display the take-over reads once each.
pub mod one {
    use super::{Reg, d};
    pub const PIPE_DIS: Reg = d::CC_DC_PIPE_DIS;
    pub const PINSTRAPS: Reg = d::DC_PINSTRAPS;
    pub const PIXEL_RATE_DIV: Reg = d::OTG_PIXEL_RATE_DIV;
    pub const DISPCLK: Reg = d::DENTIST_DISPCLK_CNTL;
    pub const DPPCLK: Reg = d::DPPCLK_CTRL;
    pub const HPO_TOP: Reg = d::HPO_TOP_HW_CONTROL;
    pub const DMCUB_CNTL: Reg = d::DMCUB_CNTL;
    pub const DMCUB_CNTL2: Reg = d::DMCUB_CNTL2;
    pub const DMCUB_SCRATCH0: Reg = d::DMCUB_SCRATCH0;
}

/// A register a read must not touch: the audio controller's index/data pairs and FIFOs (a read there writes or
/// pops: Linux's own pair at init 1894-1901 is a write of the index and a read of the data), the AUX and DDC
/// channels and GPIOs (paired with writes in the trace), and the DMUB's mailboxes (meaningless while it is held).
pub fn refused(r: Reg) -> bool {
    const PREFIX: [&str; 6] = ["AZ", "DP_AUX", "DC_GPIO", "DMCUB_INBOX", "DMCUB_OUTBOX", "DC_I2C"];
    PREFIX.iter().any(|p| r.name.starts_with(p)) || r.name.ends_with("_INDEX") || r.name.ends_with("_DATA")
}

/// DMU's bases as the card's discovery table lists them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DcnMap {
    bases: Vec<u32>,
}

impl DcnMap {
    /// The map of a card whose table has a display (DMU instance 0); None for a headless one.
    pub fn from_disc(disc: &Discovery) -> Option<DcnMap> {
        Some(DcnMap::from_bases(disc.find(hw::DMU, 0)?.bases.as_slice()))
    }

    pub fn from_bases(bases: &[u32]) -> DcnMap {
        DcnMap { bases: bases.to_vec() }
    }

    /// The register's BAR5 byte; None when the table lacks its base, it lies past BAR5 or a read must not touch it.
    pub fn byte(&self, r: Reg) -> Option<u32> {
        if refused(r) {
            return None;
        }
        r.bar5_byte(&self.bases)
    }

    /// The dword in the card's register space (the trace's column), whatever `refused` says.
    pub fn dword(&self, r: Reg) -> Option<u32> {
        r.dword(&self.bases)
    }
}
