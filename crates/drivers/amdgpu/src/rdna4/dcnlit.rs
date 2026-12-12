//! Wave 45 (DR): what the firmware lit on the display, as `dcntake` read it, and what follows from it: the mode,
//! the pipe that scans, whether anything holds a flip. Every value is the register as read or why it could not be
//! read (`dcnbus::Unread`), never a zero standing in for "unknown". Linux's own readers are the model for each
//! decode (the file:line at each method); Linux never adopts a lit DisplayPort picture (`dc_validate_boot_timing`,
//! dc/core/dc.c:1849, takes eDP only), so these are its read-state helpers applied to a card nobody turned off.

use super::dcnbus::{Unread, Val, field};
use alloc::string::String;
use dcn401_regs::dcn_4_1_0::f;

/// What the caller knows of the card's memory (the attach and the boot info): VRAM's size, its MC base
/// (`MMMC_VM_FB_LOCATION_BASE << 24`), and the firmware's picture as a VRAM offset and length (the GOP's
/// framebuffer lies in BAR0, which maps VRAM from offset 0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ctx {
    pub vram_bytes: u64,
    pub mc_base: Option<u64>,
    pub gop: Option<(u64, u64)>,
}

/// A timing generator (OTG, with its OPTC's ODM registers, VTG and the DCCG's pixel clock for it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Otg {
    pub control: Val,
    pub h_total: Val,
    pub v_total: Val,
    pub h_blank: Val,
    pub v_blank: Val,
    pub h_sync: Val,
    pub v_sync: Val,
    pub h_timing: Val,
    pub lock: Val,
    pub double_buffer: Val,
    pub odm: Val,
    pub odm_width: Val,
    pub vtg: Val,
    pub pixel_rate: Val,
    pub dto_phase: Val,
    pub dto_modulo: Val,
}

/// A plane: HUBP with its DPP and the requester's surface registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plane {
    pub domain: Val,
    pub cntl: Val,
    pub clk: Val,
    pub dpp: Val,
    pub det: Val,
    pub config: Val,
    pub tiling: Val,
    pub viewport: Val,
    pub viewport_start: Val,
    pub pitch: Val,
    pub addr_lo: Val,
    pub addr_hi: Val,
    pub surface_control: Val,
    pub flip_control: Val,
    pub flip_control2: Val,
    pub vmid: Val,
    pub inuse_lo: Val,
    pub inuse_hi: Val,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mpcc {
    pub opp: Val,
    pub top: Val,
    /// MPC_OUTn_MUX: the MPCC at the bottom of the tree that feeds OPP n.
    pub out_mux: Val,
}

/// A DIO encoder: DIG front and back end and its DP link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dig {
    pub be_clk: Val,
    pub be_en: Val,
    pub be_cntl: Val,
    pub fe_cntl: Val,
    pub dp_link: Val,
    pub dp_stream: Val,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dsc {
    pub domain: Val,
    pub top: Val,
    pub config1: Val,
    pub forward: Val,
}

/// The whole display's own registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Top {
    pub pipe_dis: Val,
    pub pinstraps: Val,
    pub pixel_rate_div: Val,
    pub dispclk: Val,
    pub dppclk: Val,
    pub hpo: Val,
    pub dmub_cntl: Val,
    pub dmub_cntl2: Val,
    pub dmub_scratch0: Val,
}

pub const NOT_READ: Val = Err(Unread::Skipped);

impl Otg {
    pub const NONE: Otg = Otg { control: NOT_READ, h_total: NOT_READ, v_total: NOT_READ, h_blank: NOT_READ, v_blank: NOT_READ, h_sync: NOT_READ, v_sync: NOT_READ, h_timing: NOT_READ, lock: NOT_READ, double_buffer: NOT_READ, odm: NOT_READ, odm_width: NOT_READ, vtg: NOT_READ, pixel_rate: NOT_READ, dto_phase: NOT_READ, dto_modulo: NOT_READ };
}
impl Plane {
    pub const NONE: Plane = Plane { domain: NOT_READ, cntl: NOT_READ, clk: NOT_READ, dpp: NOT_READ, det: NOT_READ, config: NOT_READ, tiling: NOT_READ, viewport: NOT_READ, viewport_start: NOT_READ, pitch: NOT_READ, addr_lo: NOT_READ, addr_hi: NOT_READ, surface_control: NOT_READ, flip_control: NOT_READ, flip_control2: NOT_READ, vmid: NOT_READ, inuse_lo: NOT_READ, inuse_hi: NOT_READ };
}
impl Mpcc {
    pub const NONE: Mpcc = Mpcc { opp: NOT_READ, top: NOT_READ, out_mux: NOT_READ };
}
impl Dig {
    pub const NONE: Dig = Dig { be_clk: NOT_READ, be_en: NOT_READ, be_cntl: NOT_READ, fe_cntl: NOT_READ, dp_link: NOT_READ, dp_stream: NOT_READ };
}
impl Dsc {
    pub const NONE: Dsc = Dsc { domain: NOT_READ, top: NOT_READ, config1: NOT_READ, forward: NOT_READ };
}
impl Top {
    pub const NONE: Top = Top { pipe_dis: NOT_READ, pinstraps: NOT_READ, pixel_rate_div: NOT_READ, dispclk: NOT_READ, dppclk: NOT_READ, hpo: NOT_READ, dmub_cntl: NOT_READ, dmub_cntl2: NOT_READ, dmub_scratch0: NOT_READ };
}

impl Top {
    /// CC_DC_PIPE_DIS.DC_DMCUB_ENABLE: the card has a DMUB (`dmub_dcn401_is_supported`, dmub_dcn401.c:330).
    pub fn dmub_fused_in(&self) -> Result<bool, Unread> {
        field(self.pipe_dis, f::CC_DC_PIPE_DIS__DC_DMCUB_ENABLE).map(|v| v != 0)
    }
}

/// Why the take-over read nothing (or stopped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// CC_DC_PIPE_DIS did not answer: the display block (or the card) is not there.
    Gone(Unread),
    /// CC_DC_PIPE_DIS says the display is harvested (DC_FULL_DIS) or pipe 0 is fused off, which
    /// `dcn401_resource_construct` (dcn401_resource.c:2055-2059) asserts never happens: nothing more is read.
    Harvested(&'static str),
}

/// Everything the take-over read; a few hundred bytes (four pipes), no heap but the stop's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lit {
    pub ctx: Ctx,
    pub stop: Option<Stop>,
    pub top: Top,
    pub otg: [Otg; 4],
    pub plane: [Plane; 4],
    pub mpcc: [Mpcc; 4],
    pub dig: [Dig; 4],
    pub dsc: [Dsc; 4],
    /// Reads made, and how many of them answered all ones.
    pub reads: u32,
    pub all_ones: u32,
}

/// OTG_OUT_MUX (timing_generator.h:108-111).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutMux {
    Dio,
    HpoFrl,
    HpoDp,
    Other(u32),
}

/// ODM: how many OPPs feed the OTG and which (`optc2_get_optc_source`, dcn20_optc.c:216, and the 3- and 4-way
/// combine of `optc401_set_odm_combine`, dcn401_optc.c:104: NUM_OF_INPUT_SEGMENT is the OPP count less one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Odm {
    pub opps: [Option<u8>; 4],
    pub count: u8,
}

/// The mode an OTG runs, from its registers (`optc1_get_hw_timing`, dcn10_optc.c:1306; `optc1_get_otg_active_size`,
/// :1397). Totals and the pixel clock are `Err` when their registers were not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub h_active: u32,
    pub v_active: u32,
    pub h_blank: (u32, u32),
    pub v_blank: (u32, u32),
    pub h_sync: Result<u32, Unread>,
    pub v_sync: Result<u32, Unread>,
    pub h_total: Result<u32, Unread>,
    pub v_total: Result<u32, Unread>,
    pub ppc: Result<u8, Unread>,
    pub odm: Result<Odm, Unread>,
    pub out_mux: Result<OutMux, Unread>,
    pub pixel_hz: Result<u64, Unread>,
    pub refresh_mhz: Result<u64, Unread>,
}

fn pair(v: Val, lo: dcn401_regs::Field, hi: dcn401_regs::Field) -> Result<(u32, u32), Unread> {
    v.map(|r| (lo.get(r), hi.get(r)))
}

impl Otg {
    /// `optc1_is_tg_enabled` (dcn10_optc.c:1442).
    pub fn enabled(&self) -> Result<bool, Unread> {
        field(self.control, f::OTG0_OTG_CONTROL__OTG_MASTER_EN).map(|v| v != 0)
    }

    pub fn out_mux(&self) -> Result<OutMux, Unread> {
        field(self.control, f::OTG0_OTG_CONTROL__OTG_OUT_MUX).map(|v| match v {
            0 => OutMux::Dio,
            1 => OutMux::HpoFrl,
            2 => OutMux::HpoDp,
            o => OutMux::Other(o),
        })
    }

    /// Pixels per OTG clock: OTG_H_TIMING_DIV_MODE_CURR (H_TIMING_NO_DIV, DIV_BY2, reserved, DIV_BY4).
    pub fn ppc(&self) -> Result<u8, Unread> {
        match field(self.h_timing, f::OTG0_OTG_H_TIMING_CNTL__OTG_H_TIMING_DIV_MODE_CURR)? {
            0 => Ok(1),
            1 => Ok(2),
            3 => Ok(4),
            _ => Err(Unread::Odd),
        }
    }

    /// Meaningful only for an OTG that runs: an OTG that is off answers `Skipped` (its register reads 0xfff00000,
    /// SEG0 0, which is no OPP it uses).
    pub fn odm(&self) -> Result<Odm, Unread> {
        if !self.enabled()? {
            return Err(Unread::Skipped);
        }
        let r = self.odm?;
        let n = f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_NUM_OF_INPUT_SEGMENT.get(r) as usize + 1;
        let seg = [
            f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_SEG0_SRC_SEL.get(r),
            f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_SEG1_SRC_SEL.get(r),
            f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_SEG2_SRC_SEL.get(r),
            f::ODM0_OPTC_DATA_SOURCE_SELECT__OPTC_SEG3_SRC_SEL.get(r),
        ];
        let mut opps = [None; 4];
        let mut count = 0;
        // Linux's "VBIOS not updating NUM_OF_INPUT_SEGMENT" rule: a source of 0xf ends the list.
        for (i, s) in seg.iter().enumerate().take(n) {
            if *s == 0xf {
                break;
            }
            opps[i] = Some(*s as u8);
            count += 1;
        }
        if count == 0 { Err(Unread::Odd) } else { Ok(Odm { opps, count }) }
    }

    /// The mode, if the OTG runs and its blanks make sense; `int` is the DTO's integer part (OTG_PIXEL_RATE_DIV).
    pub fn mode(&self, int: Result<u32, Unread>) -> Result<Mode, Unread> {
        let (hbs, hbe) = pair(self.h_blank, f::OTG0_OTG_H_BLANK_START_END__OTG_H_BLANK_START, f::OTG0_OTG_H_BLANK_START_END__OTG_H_BLANK_END)?;
        let (vbs, vbe) = pair(self.v_blank, f::OTG0_OTG_V_BLANK_START_END__OTG_V_BLANK_START, f::OTG0_OTG_V_BLANK_START_END__OTG_V_BLANK_END)?;
        let (h_active, v_active) = (hbs.checked_sub(hbe).ok_or(Unread::Odd)?, vbs.checked_sub(vbe).ok_or(Unread::Odd)?);
        let width = |v: Val, a: dcn401_regs::Field, b: dcn401_regs::Field| pair(v, a, b).and_then(|(s, e)| e.checked_sub(s).ok_or(Unread::Odd));
        let h_total = field(self.h_total, f::OTG0_OTG_H_TOTAL__OTG_H_TOTAL).map(|t| t + 1);
        let v_total = field(self.v_total, f::OTG0_OTG_V_TOTAL__OTG_V_TOTAL).map(|t| t + 1);
        let pixel_hz = self.pixel_hz(int);
        let refresh_mhz = match (pixel_hz, h_total, v_total) {
            (Ok(p), Ok(h), Ok(v)) if h > 0 && v > 0 => Ok(p * 1000 / (u64::from(h) * u64::from(v))),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
            _ => Err(Unread::Odd),
        };
        Ok(Mode {
            h_active,
            v_active,
            h_blank: (hbs, hbe),
            v_blank: (vbs, vbe),
            h_sync: width(self.h_sync, f::OTG0_OTG_H_SYNC_A__OTG_H_SYNC_A_START, f::OTG0_OTG_H_SYNC_A__OTG_H_SYNC_A_END),
            v_sync: width(self.v_sync, f::OTG0_OTG_V_SYNC_A__OTG_V_SYNC_A_START, f::OTG0_OTG_V_SYNC_A__OTG_V_SYNC_A_END),
            h_total,
            v_total,
            ppc: self.ppc(),
            odm: self.odm(),
            out_mux: self.out_mux(),
            pixel_hz,
            refresh_mhz,
        })
    }

    /// DCN 4.01's DP DTO (`dccg401_set_dp_dto`, dcn401_dccg.c:655-725): pixel rate = INT x MODULO + PHASE, MODULO
    /// being the reference clock in Hz. Not the 780M's formula (PHASE alone). A DTO that is off has no rate here.
    pub fn pixel_hz(&self, int: Result<u32, Unread>) -> Result<u64, Unread> {
        if field(self.pixel_rate, f::OTG0_PIXEL_RATE_CNTL__DP_DTO0_ENABLE)? == 0 {
            return Err(Unread::Odd);
        }
        let (int, phase, modulo) = (u64::from(int?), u64::from(self.dto_phase?), u64::from(self.dto_modulo?));
        if modulo == 0 || phase >= modulo {
            return Err(Unread::Odd);
        }
        Ok(int * modulo + phase)
    }
}

impl Plane {
    /// DOMAIN_PGFSM_PWR_STATUS 0 = on (dcn32_hubp_pg_control waits for 0 to power on, 2 to gate).
    pub fn powered(&self) -> Result<bool, Unread> {
        field(self.domain, f::DOMAIN0_PG_STATUS__DOMAIN_PGFSM_PWR_STATUS).map(|s| s == 0)
    }
    pub fn clock_on(&self) -> Result<bool, Unread> {
        field(self.clk, f::HUBP0_HUBP_CLK_CNTL__HUBP_CLOCK_ENABLE).map(|v| v != 0)
    }
    pub fn blanked(&self) -> Result<bool, Unread> {
        field(self.cntl, f::HUBP0_DCHUBP_CNTL__HUBP_BLANK_EN).map(|v| v != 0)
    }
    pub fn vtg(&self) -> Result<u8, Unread> {
        field(self.cntl, f::HUBP0_DCHUBP_CNTL__HUBP_VTG_SEL).map(|v| v as u8)
    }
    /// The primary surface's MC address, high half first as Linux writes it (dcn401_hubp.c:482-537).
    pub fn address(&self) -> Result<u64, Unread> {
        let hi = field(self.addr_hi, f::HUBPREQ0_DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH__PRIMARY_SURFACE_ADDRESS_HIGH)?;
        Ok(u64::from(hi) << 32 | u64::from(self.addr_lo?))
    }
    /// The pitch in pixels (`hubp401_program_size` writes pitch - 1).
    pub fn pitch(&self) -> Result<u32, Unread> {
        field(self.pitch, f::HUBPREQ0_DCSURF_SURFACE_PITCH__PITCH).map(|p| p + 1)
    }
    pub fn format(&self) -> Result<u32, Unread> {
        field(self.config, f::HUBP0_DCSURF_SURFACE_CONFIG__SURFACE_PIXEL_FORMAT)
    }
    pub fn sw_mode(&self) -> Result<u32, Unread> {
        field(self.tiling, f::HUBP0_DCSURF_TILING_CONFIG__SW_MODE)
    }
    pub fn viewport(&self) -> Result<(u32, u32), Unread> {
        pair(self.viewport, f::HUBP0_DCSURF_PRI_VIEWPORT_DIMENSION__PRI_VIEWPORT_WIDTH, f::HUBP0_DCSURF_PRI_VIEWPORT_DIMENSION__PRI_VIEWPORT_HEIGHT)
    }
    /// The address the HUBP scans now (DCSURF_SURFACE_EARLIEST_INUSE, high half's address bits).
    pub fn inuse(&self) -> Result<u64, Unread> {
        let hi = field(self.inuse_hi, f::HUBPREQ0_DCSURF_SURFACE_EARLIEST_INUSE_HIGH__SURFACE_EARLIEST_INUSE_ADDRESS_HIGH)?;
        Ok(u64::from(hi) << 32 | u64::from(self.inuse_lo?))
    }
    /// What could hold a flip (`hubp2_is_flip_pending`, dcn20_hubp.c:927-953: the pending bit, then the in-use
    /// address against the requested one, which on a take-over is the address register as read; the requester's
    /// update lock).
    pub fn held(&self) -> Result<Option<&'static str>, Unread> {
        let fc = self.flip_control?;
        if f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_PENDING.get(fc) != 0 {
            return Ok(Some("a flip is pending"));
        }
        if self.inuse()? != self.address()? {
            return Ok(Some("the in-use address differs from the requested one (a flip not yet taken)"));
        }
        if f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_UPDATE_LOCK.get(fc) != 0 {
            return Ok(Some("the surface's update lock is held"));
        }
        if field(self.vmid, f::HUBPREQ0_VMID_SETTINGS_0__VMID)? != 0 {
            return Ok(Some("the surface is read through a VMID other than 0"));
        }
        let sc = self.surface_control?;
        if f::HUBPREQ0_DCSURF_SURFACE_CONTROL__PRIMARY_SURFACE_DCC_EN.get(sc) != 0 || f::HUBPREQ0_DCSURF_SURFACE_CONTROL__PRIMARY_SURFACE_TMZ.get(sc) != 0 {
            return Ok(Some("the surface is compressed or protected (DCC or TMZ)"));
        }
        Ok(None)
    }
}

/// SURFACE_PIXEL_FORMAT 8: 32 bits a pixel, ARGB8888 (the GOP's picture and the flip's second buffer).
pub const ARGB8888: u32 = 8;

/// SURFACE_PIXEL_FORMAT as `hubp2_program_pixel_format` (dcn20_hubp.c:461-540) writes it: (name, bytes a pixel).
pub fn format_name(v: u32) -> Option<(&'static str, u32)> {
    Some(match v {
        1 => ("ARGB1555", 2),
        3 => ("RGB565", 2),
        ARGB8888 => ("ARGB8888", 4),
        10 => ("ARGB2101010", 4),
        24 => ("ARGB16161616F", 8),
        26 => ("ARGB16161616", 8),
        _ => return None,
    })
}

impl Dig {
    /// DIG_BE_CLK_EN: the back end's clock, behind which its other registers and its DP are read.
    pub fn clock_on(&self) -> Result<bool, Unread> {
        field(self.be_clk, f::DIG0_DIG_BE_CLK_CNTL__DIG_BE_CLK_EN).map(|v| v != 0)
    }
    /// `dcn401_is_dig_enabled` (dcn401_dio_link_encoder.c:356): the back end's clock and its enable.
    pub fn enabled(&self) -> Result<bool, Unread> {
        Ok(field(self.be_clk, f::DIG0_DIG_BE_CLK_CNTL__DIG_BE_CLK_EN)? == 1 && field(self.be_en, f::DIG0_DIG_BE_EN_CNTL__DIG_BE_ENABLE)? == 1)
    }
    /// DIG_BE_MODE (`dcn401_link_encoder_setup`, :320-350): 0 DP SST, 2 DVI, 3 HDMI, 5 DP MST.
    pub fn mode(&self) -> Result<&'static str, Unread> {
        field(self.be_clk, f::DIG0_DIG_BE_CLK_CNTL__DIG_BE_MODE).map(|m| match m {
            0 => "DP SST",
            2 => "DVI",
            3 => "HDMI",
            5 => "DP MST",
            _ => "other",
        })
    }
    /// The OTG its front end takes pixels from (DIG_FE_CNTL.DIG_SOURCE_SELECT).
    pub fn source(&self) -> Result<u8, Unread> {
        field(self.fe_cntl, f::DIG0_DIG_FE_CNTL__DIG_SOURCE_SELECT).map(|v| v as u8)
    }
    pub fn trained(&self) -> Result<bool, Unread> {
        field(self.dp_link, f::DP0_DP_LINK_CNTL__DP_LINK_TRAINING_COMPLETE).map(|v| v != 0)
    }
    pub fn stream_on(&self) -> Result<bool, Unread> {
        field(self.dp_stream, f::DP0_DP_VID_STREAM_CNTL__DP_VID_STREAM_ENABLE).map(|v| v != 0)
    }
}

impl Dsc {
    pub fn powered(&self) -> Result<bool, Unread> {
        field(self.domain, f::DOMAIN16_PG_STATUS__DOMAIN_PGFSM_PWR_STATUS).map(|s| s == 0)
    }
    /// `dsc401_read_state` (dcn401_dsc.c:96): the clock and the forward enable.
    pub fn on(&self) -> Result<bool, Unread> {
        Ok(field(self.top, f::DSC_TOP0_DSC_TOP_CONTROL__DSC_CLOCK_EN)? != 0 && field(self.forward, f::DSCRM0_DSCRM_DSC_FORWARD_CONFIG__DSCRM_DSC_FORWARD_EN)? != 0)
    }
}

/// The pipe the take-over found scanning: its OTG, the HUBPs on it, and the surface (the seam for wave 46's flip).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlipTarget {
    pub otg: u8,
    pub hubps: [bool; 4],
    pub address: u64,
    pub pitch: u32,
    pub format: u32,
    pub viewport: (u32, u32),
    /// The surface lies inside the firmware's picture (the GOP framebuffer).
    pub in_gop: bool,
}

/// Gates 6 to 8 (V1's numbering, `attach::reg_gates`): the answer of the take-over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// One OTG scans one or more planes, nothing holds a flip: ready to be taken over (gate 8: report only).
    Ready(FlipTarget),
    /// Read, but not in a state to take over, and why.
    NotDriving(String),
    /// The display did not answer.
    Gone(String),
}

impl Lit {
    pub fn pixel_int(&self, k: usize) -> Result<u32, Unread> {
        let fields = [f::OTG_PIXEL_RATE_DIV__DPDTO0_INT, f::OTG_PIXEL_RATE_DIV__DPDTO1_INT, f::OTG_PIXEL_RATE_DIV__DPDTO2_INT, f::OTG_PIXEL_RATE_DIV__DPDTO3_INT];
        field(self.top.pixel_rate_div, fields[k])
    }

    pub fn mode(&self, k: usize) -> Result<Mode, Unread> {
        self.otg[k].mode(self.pixel_int(k))
    }

    /// The first enabled OTG whose mode decodes (the firmware lights one).
    pub fn lit_otg(&self) -> Option<usize> {
        (0..4).find(|k| self.otg[*k].enabled() == Ok(true) && self.mode(*k).is_ok())
    }

    /// Whether plane `p` scans out on an enabled OTG from a surface in VRAM (gate 6).
    pub fn scanning(&self, p: usize) -> Result<bool, Unread> {
        let pl = &self.plane[p];
        if !pl.powered()? || !pl.clock_on()? || pl.blanked()? {
            return Ok(false);
        }
        let otg = usize::from(pl.vtg()?);
        Ok(otg < 4 && self.otg[otg].enabled()? && self.in_vram(pl.address()?))
    }

    pub fn in_vram(&self, mc: u64) -> bool {
        self.ctx.mc_base.is_some_and(|b| mc >= b && mc - b < self.ctx.vram_bytes)
    }

    fn in_gop(&self, mc: u64) -> bool {
        match (self.ctx.mc_base, self.ctx.gop) {
            (Some(b), Some((off, bytes))) => mc >= b && (mc - b).checked_sub(off).is_some_and(|o| o < bytes),
            _ => false,
        }
    }

    pub fn verdict(&self) -> Verdict {
        if let Some(Stop::Gone(why)) = &self.stop {
            return Verdict::Gone(alloc::format!("CC_DC_PIPE_DIS did not answer ({why:?}): the display block is not there"));
        }
        if let Some(Stop::Harvested(why)) = &self.stop {
            return Verdict::Gone(alloc::format!("{why}: nothing more read"));
        }
        if self.all_ones > 0 {
            return Verdict::NotDriving(String::from("a read answered all ones: the take-over read nothing after it"));
        }
        let Some(otg) = self.lit_otg() else { return Verdict::NotDriving(String::from("no timing generator runs a mode that decodes")) };
        let mut hubps = [false; 4];
        for (p, on) in hubps.iter_mut().enumerate() {
            *on = self.scanning(p) == Ok(true) && self.plane[p].vtg() == Ok(otg as u8);
        }
        let Some(first) = hubps.iter().position(|h| *h) else { return Verdict::NotDriving(alloc::format!("OTG{otg} runs, but no unblanked plane with its clock on scans a surface in VRAM on it")) };
        for p in (0..4).filter(|p| hubps[*p]) {
            match self.plane[p].held() {
                Ok(None) => {}
                Ok(Some(why)) => return Verdict::NotDriving(alloc::format!("HUBP{p}: {why}")),
                Err(e) => return Verdict::NotDriving(alloc::format!("HUBP{p}: the flip registers could not be read ({e:?})")),
            }
        }
        if let Ok(l) = self.otg[otg].lock
            && f::OTG0_OTG_MASTER_UPDATE_LOCK__OTG_MASTER_UPDATE_LOCK.get(l) != 0
        {
            return Verdict::NotDriving(alloc::format!("OTG{otg}'s master update lock is held"));
        }
        let pl = &self.plane[first];
        let (Ok(address), Ok(pitch), Ok(format), Ok(viewport)) = (pl.address(), pl.pitch(), pl.format(), pl.viewport()) else {
            return Verdict::NotDriving(alloc::format!("HUBP{first}'s surface registers could not all be read"));
        };
        Verdict::Ready(FlipTarget { otg: otg as u8, hubps, address, pitch, format, viewport, in_gop: self.in_gop(address) })
    }

    /// The seam for wave 46's flip (DF): the pipe to flip, when the take-over found one.
    pub fn flip_target(&self) -> Option<FlipTarget> {
        match self.verdict() {
            Verdict::Ready(t) => Some(t),
            _ => None,
        }
    }
}
