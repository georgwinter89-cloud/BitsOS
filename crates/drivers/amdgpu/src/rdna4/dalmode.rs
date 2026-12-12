//! Wave 58 (DS): the mode the firmware lit, which BitsOS flips on, against the mode of Linux's trace whose display
//! messages and watermarks the step `dal` would replay (plan/spec/gpu-rdna4.md section 6, "The display's word to
//! the power controller"). DC computed those values for kwin's mode (dml2, which BitsOS does not have); they hold
//! for another mode only if it is the same mode. So both sides are read the same way: the trace's display state at
//! its first SetUclkPstateAllow 1 (`linuxseq/dcn/dal-mode.txt`, part `state`) goes through the take-over's own
//! decoder (`dcntake::take`), and the two `Lit`s are compared field by field; so are the registers dml2 set for
//! each pipe of the trace's mode (`PIPE`: DLG, TTU, the requestor, the MALL), read raw on the card, because the
//! watermarks and the p-state switch hold only on a pipe set up as Linux's was. The answer names every field it
//! checked (`FIELDS`) and lists each one that differs with both values; an empty list is "equal". Not compared,
//! because neither the take-over nor the trace's state holds them: the scaler, the cursor, the MPC's blending, the
//! DP pixel format and link rate, and the OTG's DRR range (row `dal-mode`); what dml2 set from them shows in `PIPE`.

use super::dcnfix;
use super::dcnlit::{Ctx, Lit};
use super::dcnmap::DcnMap;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Debug;

/// kwin's final mode and the display messages around it (in the kernel too: the fake card's ktests read it).
pub const MODE: &str = include_str!("linuxseq/dcn/dal-mode.txt");

/// What the comparison checks, in its order. `plane_*` per plane, `pmfw` for the PMFW's tables (`dalrun`).
pub const FIELDS: [&str; 29] = [
    "otg",
    "out_mux",
    "h_active",
    "v_active",
    "h_total",
    "v_total",
    "h_blank",
    "v_blank",
    "h_sync",
    "v_sync",
    "ppc",
    "odm",
    "pixel_hz",
    "refresh_mhz",
    "dispclk",
    "dppclk",
    "dsc",
    "dsc_config",
    "dig_mode",
    "dp",
    "planes",
    "plane_format",
    "plane_pitch",
    "plane_sw_mode",
    "plane_viewport",
    "plane_dcc_tmz",
    "plane_det",
    "plane_mpc",
    "plane_pipe",
];

/// The registers dml2 sets for a pipe in the commit (`hubp401_program_requestor`, `_program_deadline`,
/// `_setup_mcache`, the MALL: hubp/dcn401/dcn401_hubp.c), by their name after `HUBP<n>_`, `HUBPREQ<n>_` or
/// `HUBPRET<n>_`; host/gaming-pc/gx-trace-dal.py puts the same ones into the fixture's state.
pub const PIPE: [&str; 40] = [
    "BLANK_OFFSET_0",
    "BLANK_OFFSET_1",
    "DST_DIMENSIONS",
    "DST_AFTER_SCALER",
    "PREFETCH_SETTINGS",
    "PREFETCH_SETTINGS_C",
    "VBLANK_PARAMETERS_0",
    "VBLANK_PARAMETERS_1",
    "VBLANK_PARAMETERS_2",
    "VBLANK_PARAMETERS_3",
    "VBLANK_PARAMETERS_4",
    "FLIP_PARAMETERS_0",
    "FLIP_PARAMETERS_1",
    "FLIP_PARAMETERS_2",
    "NOM_PARAMETERS_0",
    "NOM_PARAMETERS_1",
    "NOM_PARAMETERS_2",
    "NOM_PARAMETERS_3",
    "NOM_PARAMETERS_4",
    "NOM_PARAMETERS_5",
    "NOM_PARAMETERS_6",
    "NOM_PARAMETERS_7",
    "PER_LINE_DELIVERY",
    "PER_LINE_DELIVERY_PRE",
    "REF_FREQ_TO_PIX_FREQ",
    "DCN_TTU_QOS_WM",
    "DCN_GLOBAL_TTU_CNTL",
    "DCN_SURF0_TTU_CNTL0",
    "DCN_SURF0_TTU_CNTL1",
    "DCN_SURF1_TTU_CNTL0",
    "DCN_SURF1_TTU_CNTL1",
    "DCN_CUR0_TTU_CNTL0",
    "DCN_CUR0_TTU_CNTL1",
    "DCN_EXPANSION_MODE",
    "DCHUBP_REQ_SIZE_CONFIG",
    "DCHUBP_REQ_SIZE_CONFIG_C",
    "DCHUBP_MALL_CONFIG",
    "DCHUBP_MCACHEID_CONFIG",
    "DCSURF_VIEWPORT_MCACHE_SPLIT_COORDINATE",
    "HUBPRET_CONTROL",
];

/// One of the trace's per-pipe registers at the allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PipeReg {
    pub plane: usize,
    pub name: &'static str,
    pub byte: u32,
    pub value: u32,
}

/// The pipe a register of `PIPE` belongs to, by its name.
fn pipe_of(name: &str) -> Option<usize> {
    let rest = ["HUBPREQ", "HUBPRET", "HUBP"].iter().find_map(|p| name.strip_prefix(p))?;
    let (n, reg) = rest.split_once('_')?;
    let n: usize = n.parse().ok().filter(|n| *n < 4)?;
    PIPE.contains(&reg).then_some(n)
}

/// The trace's per-pipe registers at the allow.
pub fn pipe_regs() -> Result<Vec<PipeReg>, String> {
    Ok(dcnfix::part(MODE, "state")?.filter_map(dcnfix::state).filter_map(|(name, byte, value)| Some(PipeReg { plane: pipe_of(name)?, name, byte, value })).collect())
}

/// One field that differs: BitsOS's value, then Linux's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Differ {
    pub field: &'static str,
    /// The plane's HUBP for the `plane_*` fields.
    pub plane: Option<usize>,
    pub ours: String,
    pub linux: String,
}

impl Differ {
    /// `field=ours/linux`, the plane's number after `plane`.
    pub fn word(&self) -> String {
        match self.plane {
            Some(p) => format!("plane{}{}={}/{}", p, self.field.trim_start_matches("plane"), self.ours, self.linux),
            None => format!("{}={}/{}", self.field, self.ours, self.linux),
        }
    }
}

/// The differences in one line, `-` for none.
pub fn words(d: &[Differ]) -> String {
    if d.is_empty() {
        return String::from("-");
    }
    d.iter().map(Differ::word).collect::<Vec<_>>().join(" ")
}

/// The trace's display registers at the allow: (BAR5 byte, value).
pub fn trace_state() -> Result<BTreeMap<u32, u32>, String> {
    let file: BTreeMap<u32, u32> = dcnfix::part(MODE, "state")?.filter_map(dcnfix::state).map(|(_, b, v)| (b, v)).collect();
    if file.is_empty() {
        return Err(String::from("dal-mode.txt holds no display state"));
    }
    Ok(file)
}

/// The trace's display as the take-over reads it, from its state at the allow (`trace_state`); a register the trace
/// never touched before it reads as failed.
pub fn lit_of(state: &BTreeMap<u32, u32>, map: &DcnMap) -> Lit {
    super::dcntake::take(&mut |b: u32| state.get(&b).copied(), map, Ctx::default())
}

fn show<T: Debug>(v: &T) -> String {
    let s = format!("{v:?}");
    // `Ok(2720)` reads as 2720, an unread value as what kept it unread.
    s.strip_prefix("Ok(").and_then(|r| r.strip_suffix(')')).map_or(s.clone(), String::from)
}

/// The HUBPs that scan on OTG `otg`: powered, clocked, not blanked, on that timing generator.
fn planes(lit: &Lit, otg: usize) -> Vec<usize> {
    (0..4).filter(|p| {
        let pl = &lit.plane[*p];
        pl.powered() == Ok(true) && pl.clock_on() == Ok(true) && pl.blanked() == Ok(false) && pl.vtg() == Ok(otg as u8)
    }).collect()
}

fn dscs(lit: &Lit) -> Vec<usize> {
    (0..4).filter(|k| lit.dsc[*k].on() == Ok(true)).collect()
}

fn lit_dig(lit: &Lit) -> Option<usize> {
    (0..4).find(|k| lit.dig[*k].enabled() == Ok(true))
}

fn dig_mode(lit: &Lit) -> Option<&'static str> {
    lit_dig(lit).and_then(|k| lit.dig[k].mode().ok())
}

/// The DP link's and the stream's control of the lit DIG.
fn dp(lit: &Lit) -> Option<(super::dcnbus::Val, super::dcnbus::Val)> {
    lit_dig(lit).map(|k| (lit.dig[k].dp_link, lit.dig[k].dp_stream))
}

/// The on DSCs' first configuration word and the DSC's forwarding.
fn dsc_config(lit: &Lit) -> Vec<(super::dcnbus::Val, super::dcnbus::Val)> {
    dscs(lit).into_iter().map(|k| (lit.dsc[k].config1, lit.dsc[k].forward)).collect()
}

/// The registers of `pipe` of plane `p` whose value on the card (`ours`, `pipe`'s order) is not the trace's:
/// (ours, Linux's) as `NAME=value` lists, equal when none differs.
fn pipe_words(p: usize, ours: &[Option<u32>], pipe: &[PipeReg]) -> (String, String) {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for (r, o) in pipe.iter().zip(ours.iter().chain(core::iter::repeat(&None))).filter(|(r, _)| r.plane == p) {
        if *o != Some(r.value) {
            a.push(format!("{}={}", r.name, o.map_or(String::from("unread"), |v| format!("{v:#x}"))));
            b.push(format!("{}={:#x}", r.name, r.value));
        }
    }
    (a.join(","), b.join(","))
}

/// Every field of `FIELDS` of `ours` against `linux`; empty when the modes are equal. `ours_pipe` are the card's
/// reads of `pipe` (the trace's per-pipe registers), in its order.
pub fn compare(ours: &Lit, ours_pipe: &[Option<u32>], linux: &Lit, pipe: &[PipeReg]) -> Vec<Differ> {
    let mut out = Vec::new();
    let mut put = |field: &'static str, plane: Option<usize>, a: String, b: String| {
        if a != b {
            out.push(Differ { field, plane, ours: a, linux: b });
        }
    };
    let (Some(ko), Some(kl)) = (ours.lit_otg(), linux.lit_otg()) else {
        put("otg", None, show(&ours.lit_otg()), show(&linux.lit_otg()));
        return out;
    };
    put("otg", None, show(&ko), show(&kl));
    match (ours.mode(ko), linux.mode(kl)) {
        (Ok(a), Ok(b)) => {
            put("out_mux", None, show(&a.out_mux), show(&b.out_mux));
            put("h_active", None, show(&a.h_active), show(&b.h_active));
            put("v_active", None, show(&a.v_active), show(&b.v_active));
            put("h_total", None, show(&a.h_total), show(&b.h_total));
            put("v_total", None, show(&a.v_total), show(&b.v_total));
            put("h_blank", None, show(&a.h_blank), show(&b.h_blank));
            put("v_blank", None, show(&a.v_blank), show(&b.v_blank));
            put("h_sync", None, show(&a.h_sync), show(&b.h_sync));
            put("v_sync", None, show(&a.v_sync), show(&b.v_sync));
            put("ppc", None, show(&a.ppc), show(&b.ppc));
            put("odm", None, show(&a.odm.map(|o| (o.count, o.opps))), show(&b.odm.map(|o| (o.count, o.opps))));
            put("pixel_hz", None, show(&a.pixel_hz), show(&b.pixel_hz));
            put("refresh_mhz", None, show(&a.refresh_mhz), show(&b.refresh_mhz));
        }
        (a, b) => put("h_total", None, show(&a.map(|_| "decodes")), show(&b.map(|_| "decodes"))),
    }
    put("dispclk", None, show(&ours.top.dispclk), show(&linux.top.dispclk));
    put("dppclk", None, show(&ours.top.dppclk), show(&linux.top.dppclk));
    put("dsc", None, show(&dscs(ours)), show(&dscs(linux)));
    if dscs(ours) == dscs(linux) {
        put("dsc_config", None, show(&dsc_config(ours)), show(&dsc_config(linux)));
    }
    put("dig_mode", None, show(&dig_mode(ours)), show(&dig_mode(linux)));
    put("dp", None, show(&dp(ours)), show(&dp(linux)));
    let (pa, pb) = (planes(ours, ko), planes(linux, kl));
    put("planes", None, show(&pa), show(&pb));
    if pa == pb {
        for p in pa {
            let (a, b) = (&ours.plane[p], &linux.plane[p]);
            put("plane_format", Some(p), show(&a.format()), show(&b.format()));
            put("plane_pitch", Some(p), show(&a.pitch()), show(&b.pitch()));
            put("plane_sw_mode", Some(p), show(&a.sw_mode()), show(&b.sw_mode()));
            put("plane_viewport", Some(p), show(&a.viewport()), show(&b.viewport()));
            put("plane_dcc_tmz", Some(p), show(&dcc_tmz(a)), show(&dcc_tmz(b)));
            put("plane_det", Some(p), show(&a.det), show(&b.det));
            let mpc = |l: &Lit| (l.mpcc[p].opp, l.mpcc[p].top, l.mpcc[p].out_mux);
            put("plane_mpc", Some(p), show(&mpc(ours)), show(&mpc(linux)));
            // A plane the trace holds no pipe register of cannot be equal: nothing would have been compared.
            let (o, l) = if pipe.iter().any(|r| r.plane == p) { pipe_words(p, ours_pipe, pipe) } else { (String::from("-"), String::from("none in the trace")) };
            put("plane_pipe", Some(p), o, l);
        }
    }
    out
}

/// PRIMARY_SURFACE_DCC_EN and _TMZ of the surface control.
fn dcc_tmz(p: &super::dcnlit::Plane) -> Result<(u32, u32), super::dcnbus::Unread> {
    use dcn401_regs::dcn_4_1_0::f;
    p.surface_control.map(|sc| (f::HUBPREQ0_DCSURF_SURFACE_CONTROL__PRIMARY_SURFACE_DCC_EN.get(sc), f::HUBPREQ0_DCSURF_SURFACE_CONTROL__PRIMARY_SURFACE_TMZ.get(sc)))
}
