//! Wave 45 (DR): the take-over in KMS terms (the 780M's `kms` types: CRTC = OTG, plane = HUBP with its DPP,
//! encoder = DIG, connector = its DP link) and the look's lines for the `gpu` tool. MCP lines are English like the
//! card's other looks; a value that could not be read says so and why.

use super::dcnbus::Unread;
use super::dcnlit::{Lit, Mode, OutMux, Verdict, format_name};
use crate::kms::{Connector, ConnectorKind, Crtc, Encoder, EncoderMode, Plane, Topology};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Display;

fn or<T: Display>(v: Result<T, Unread>) -> String {
    match v {
        Ok(x) => format!("{x}"),
        Err(e) => format!("unknown ({})", why(e)),
    }
}

fn why(e: Unread) -> &'static str {
    match e {
        Unread::NoPlace => "no place in BAR5",
        Unread::Failed => "the read failed",
        Unread::AllOnes => "read all ones",
        Unread::Gated => "its power domain is gated",
        Unread::Skipped => "not read",
        Unread::Odd => "the values do not fit together",
        Unread::Stopped => "not read: an earlier read answered all ones",
    }
}

fn hex(v: Result<u32, Unread>) -> String {
    match v {
        Ok(x) => format!("{x:#010x}"),
        Err(e) => format!("unknown ({})", why(e)),
    }
}

/// The topology a KMS view hands on (totals 0 and no pixel clock where they could not be read).
pub fn view(lit: &Lit) -> Topology {
    let mut t = Topology::default();
    for k in 0..4 {
        let m = lit.mode(k);
        let enabled = lit.otg[k].enabled() == Ok(true);
        let (ha, va, ht, vt, px, hz) = match &m {
            Ok(m) => (m.h_active, m.v_active, m.h_total.unwrap_or(0), m.v_total.unwrap_or(0), m.pixel_hz.ok(), m.refresh_mhz.ok().and_then(|r| u32::try_from(r).ok())),
            Err(_) => (0, 0, 0, 0, None, None),
        };
        t.crtcs.push(Crtc { id: k as u8, enabled, h_total: ht, v_total: vt, h_active: ha, v_active: va, pixel_hz: px, refresh_mhz: hz });
        let p = &lit.plane[k];
        let (w, h) = p.viewport().unwrap_or((0, 0));
        t.planes.push(Plane {
            id: k as u8,
            crtc: p.vtg().unwrap_or(0),
            visible: lit.scanning(k) == Ok(true),
            address: p.address().unwrap_or(0),
            width: w,
            height: h,
            pitch: p.pitch().unwrap_or(0),
            format: p.format().unwrap_or(0),
        });
        let d = &lit.dig[k];
        if d.enabled() == Ok(true) {
            let mode = match d.mode() {
                Ok("DP SST") => EncoderMode::DpSst,
                Ok("DP MST") => EncoderMode::DpMst,
                Ok("HDMI") => EncoderMode::Hdmi,
                Ok("DVI") => EncoderMode::Dvi,
                _ => EncoderMode::Other(0),
            };
            t.encoders.push(Encoder { id: k as u8, crtc: d.source().ok(), mode });
            let kind = match mode {
                EncoderMode::DpSst | EncoderMode::DpMst => ConnectorKind::DisplayPort,
                EncoderMode::Hdmi => ConnectorKind::Hdmi,
                EncoderMode::Dvi => ConnectorKind::Dvi,
                _ => ConnectorKind::Other,
            };
            t.connectors.push(Connector { id: k as u8, encoder: k as u8, kind, link_trained: d.trained() == Ok(true), stream_on: d.stream_on() == Ok(true) });
        }
    }
    t
}

fn mode_line(k: usize, m: &Mode) -> String {
    let odm = match m.odm {
        Ok(o) => format!("{} OPP{} ({})", o.count, if o.count == 1 { "" } else { "s" }, o.opps.iter().flatten().map(|p| format!("OPP{p}")).collect::<Vec<_>>().join(", ")),
        Err(e) => format!("unknown ({})", why(e)),
    };
    let out = match m.out_mux {
        Ok(OutMux::Dio) => String::from("DIO"),
        Ok(OutMux::HpoDp) => String::from("HPO DP"),
        Ok(OutMux::HpoFrl) => String::from("HPO FRL"),
        Ok(OutMux::Other(v)) => format!("mux {v}"),
        Err(e) => format!("unknown ({})", why(e)),
    };
    let rate = match m.refresh_mhz {
        Ok(r) => format!("{}.{:03} Hz", r / 1000, r % 1000),
        Err(e) => format!("refresh unknown ({})", why(e)),
    };
    format!(
        "crtc{k} (OTG{k}): {}x{} of {}x{}, h blank {}..{} (sync {}), v blank {}..{} (sync {}), {} pixels a clock, ODM {odm}, output {out}, pixel clock {} Hz, {rate}",
        m.h_active, m.v_active, or(m.h_total), or(m.v_total), m.h_blank.0, m.h_blank.1, or(m.h_sync), m.v_blank.0, m.v_blank.1, or(m.v_sync), or(m.ppc), or(m.pixel_hz)
    )
}

/// The look's lines: the take-over's verdict first, then each part as read.
pub fn lines(lit: &Lit) -> Vec<String> {
    let mut v = Vec::new();
    v.push(match lit.verdict() {
        Verdict::Ready(t) => format!(
            "display take-over: ready, OTG{} with HUBP{}, surface at GPU {:#x}{} (reads only: {} reads, nothing written)",
            t.otg,
            (0..4).filter(|p| t.hubps[*p]).map(|p| format!("{p}")).collect::<Vec<_>>().join(", HUBP"),
            t.address,
            if t.in_gop { ", inside the firmware's picture" } else { ", outside the firmware's picture" },
            lit.reads
        ),
        Verdict::NotDriving(why) => format!("display take-over: not driving: {why} (reads only: {} reads, nothing written)", lit.reads),
        Verdict::Gone(why) => format!("display take-over: {why} (reads only: {} reads, nothing written)", lit.reads),
    });
    if lit.stop.is_some() {
        return v;
    }
    v.push(format!(
        "display: CC_DC_PIPE_DIS {} (DMUB fused in: {}), DC_PINSTRAPS {}, {} of the reads answered all ones",
        hex(lit.top.pipe_dis),
        or(lit.top.dmub_fused_in()),
        hex(lit.top.pinstraps),
        lit.all_ones
    ));
    for k in 0..4 {
        let o = &lit.otg[k];
        match (o.enabled(), lit.mode(k)) {
            (Ok(true), Ok(m)) => v.push(mode_line(k, &m)),
            (Ok(true), Err(e)) => v.push(format!("crtc{k} (OTG{k}): on, mode unknown ({}); OTG_CONTROL {}", why(e), hex(o.control))),
            (Ok(false), _) => v.push(format!("crtc{k} (OTG{k}): off (OTG_CONTROL {})", hex(o.control))),
            (Err(e), _) => v.push(format!("crtc{k} (OTG{k}): unknown ({})", why(e))),
        }
    }
    for k in 0..4 {
        let p = &lit.plane[k];
        let state = match (p.powered(), p.clock_on(), p.blanked()) {
            (Ok(false), _, _) => String::from("power domain gated, not read"),
            (Err(e), _, _) => format!("power domain unknown ({})", why(e)),
            (Ok(true), Ok(false), _) => format!("powered, clock off (VTG {}, DCHUBP_CNTL {})", or(p.vtg()), hex(p.cntl)),
            (Ok(true), Ok(true), b) => {
                let fmt = p.format().map(|f| format_name(f).map_or(format!("format {f}"), |(n, _)| String::from(n)));
                format!(
                    "on crtc{}: {} blank, {}x{} at {}, pitch {} pixels, {}, tiling SW_MODE {}, surface at GPU {}, held: {}",
                    or(p.vtg()),
                    if b == Ok(false) { "not" } else { "IS" },
                    or(p.viewport().map(|v| v.0)),
                    or(p.viewport().map(|v| v.1)),
                    hex(p.viewport_start),
                    or(p.pitch()),
                    or(fmt),
                    or(p.sw_mode()),
                    p.address().map_or_else(|e| format!("unknown ({})", why(e)), |a| format!("{a:#x}")),
                    match p.held() {
                        Ok(None) => String::from("nothing"),
                        Ok(Some(w)) => String::from(w),
                        Err(e) => format!("unknown ({})", why(e)),
                    }
                )
            }
            (Ok(true), Err(e), _) => format!("powered, clock unknown ({})", why(e)),
        };
        v.push(format!("plane{k} (HUBP{k}): {state}; DPP_CONTROL {}, DET {}", hex(p.dpp), hex(p.det)));
    }
    let mpc: Vec<String> = (0..4).map(|k| format!("MPCC{k} OPP {} top {} / MPC_OUT{k} {}", hex(lit.mpcc[k].opp), hex(lit.mpcc[k].top), hex(lit.mpcc[k].out_mux))).collect();
    v.push(format!("mpc: {}", mpc.join("; ")));
    for (k, d) in lit.dig.iter().enumerate() {
        match d.enabled() {
            Ok(true) => v.push(format!(
                "encoder{k} (DIG{k}) {} from crtc{}, back end on; connector{k} DP link trained {}, stream {}",
                or(d.mode()),
                or(d.source()),
                or(d.trained()),
                or(d.stream_on())
            )),
            Ok(false) => v.push(format!("encoder{k} (DIG{k}): off")),
            Err(e) => v.push(format!("encoder{k} (DIG{k}): unknown ({})", why(e))),
        }
    }
    let dsc: Vec<String> = lit.dsc.iter().enumerate().map(|(k, d)| format!("DSC{k} {}", match (d.powered(), d.on()) {
        (Ok(false), _) => String::from("gated"),
        (_, Ok(true)) => String::from("ON"),
        (_, Ok(false)) => String::from("off"),
        (_, Err(e)) => format!("unknown ({})", why(e)),
    })).collect();
    v.push(format!("dsc: {}", dsc.join(", ")));
    v.push(format!("hpo: HPO_TOP_HW_CONTROL {} (the HPO encoders are not read)", hex(lit.top.hpo)));
    let dmub = match (lit.top.dmub_cntl, lit.top.dmub_cntl2) {
        (Ok(c), Ok(c2)) => {
            let (en, reset) = (dcn401_regs::dcn_4_1_0::f::DMCUB_CNTL__DMCUB_ENABLE.get(c), c2 & 1);
            format!("enable {en}, soft reset {reset}: {}", if reset == 1 || en == 0 { "held, not running" } else { "running" })
        }
        _ => String::from("state unknown"),
    };
    v.push(format!("dmub: DMCUB_CNTL {}, DMCUB_CNTL2 {}, DMCUB_SCRATCH0 {} ({dmub}; the stage dmub starts it)", hex(lit.top.dmub_cntl), hex(lit.top.dmub_cntl2), hex(lit.top.dmub_scratch0)));
    v.push(format!("clocks: DENTIST_DISPCLK_CNTL {}, DPPCLK_CTRL {}, OTG_PIXEL_RATE_DIV {}", hex(lit.top.dispclk), hex(lit.top.dppclk), hex(lit.top.pixel_rate_div)));
    // The KMS view in the 780M's snapshot words (`kms::Topology::lines`): what a DRM node would hand on.
    v.extend(view(lit).lines().into_iter().map(|l| format!("kms: {l}")));
    v
}
