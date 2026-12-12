//! Wave 58 (DS): the firmware's mode against the trace's (`dalmode`): both read by the take-over's own decoder; an
//! equal mode, the fake's firmware mode with exactly the fields that differ, one test per field so each name in
//! the line is proved, and a PMFW whose clock tables are not the trace's.

use super::rdna4dal::{card, kwins_mode, map, step};
use crate::rdna4::dalmode::{self, FIELDS};
use crate::rdna4::dcnmap::{inst as i, one};
use crate::rdna4::fakemodel::Model;
use crate::rdna4::dcnlit::Lit;
use dcn401_regs::Reg;
use dcn401_regs::dcn_4_1_0::f as ff;
use rdna4_core::dalsmc::msg;
use std::vec::Vec;

fn lit(m: &mut Model) -> Lit {
    let map = map(m);
    crate::rdna4::dcntake::take(&mut |b: u32| crate::gpucore::psp::Hw::reg_read(m, b), &map, crate::rdna4::dcnlit::Ctx::default())
}

fn differ(m: &mut Model) -> Vec<(&'static str, Option<usize>)> {
    let linux = dalmode::lit_of(&dalmode::trace_state().unwrap(), &map(m));
    let pipe = dalmode::pipe_regs().unwrap();
    let ours: Vec<Option<u32>> = pipe.iter().map(|r| crate::gpucore::psp::Hw::reg_read(m, r.byte)).collect();
    dalmode::compare(&lit(m), &ours, &linux, &pipe).iter().map(|d| (d.field, d.plane)).collect()
}

/// The trace's own state, decoded: kwin's 2560x1440 at 279.961 Hz, 2720 x 1653, two HUBPs on ODM 2:1 with DSC,
/// 64 bits a pixel (format 0x1a). No number is written here that the decoder did not read from the fixture.
#[test]
fn the_traces_mode_decodes_as_kwins() {
    let mut m = card();
    let map = map(&m);
    let linux = dalmode::lit_of(&dalmode::trace_state().unwrap(), &map);
    let k = linux.lit_otg().unwrap();
    let md = linux.mode(k).unwrap();
    assert_eq!((md.h_active, md.v_active, md.h_total, md.v_total, md.pixel_hz, md.refresh_mhz), (2560, 1440, Ok(2720), Ok(1653), Ok(1_258_750_000), Ok(279_961)));
    assert_eq!(md.odm.map(|o| o.count), Ok(2));
    assert_eq!((linux.plane[0].format(), linux.plane[1].format(), linux.plane[0].pitch(), linux.plane[0].viewport()), (Ok(0x1a), Ok(0x1a), Ok(2560), Ok((1280, 1440))));
    assert!(linux.dsc[0].on() == Ok(true) && linux.dsc[1].on() == Ok(true));
    kwins_mode(&mut m);
    assert!(differ(&mut m).is_empty(), "{:?}", differ(&mut m));
}

/// The fake's firmware mode (the measured card's CVT-RB, which the real card's 59.950 Hz confirms) differs from
/// the trace's in exactly these fields, and the journal's line names them with both values.
#[test]
fn the_firmwares_mode_is_not_the_traces() {
    let mut m = card();
    assert_eq!(differ(&mut m), [("v_total", None), ("v_blank", None), ("odm", None), ("pixel_hz", None), ("refresh_mhz", None), ("dppclk", None), ("dsc", None), ("dp", None), ("planes", None)]);
    let st = step(&mut m);
    let w = dalmode::words(&st.differs());
    assert!(w.contains("v_total=1481/1653") && w.contains("refresh_mhz=59950/279961") && w.contains("dsc=[]/[0, 1]") && w.contains("planes=[0]/[0, 1]"), "{w}");
}

/// Each field, changed alone on kwin's mode, is named, and nothing else is.
#[test]
fn each_field_that_differs_is_named() {
    let f = dcn401_regs::dcn_4_1_0::f::HUBPREQ0_DCSURF_SURFACE_CONTROL__PRIMARY_SURFACE_DCC_EN;
    let cases: [(&str, Reg, fn(u32) -> u32, &[(&str, Option<usize>)]); 13] = [
        ("h_total", i::OTG_H_TOTAL[0], |v| v + 8, &[("h_total", None), ("refresh_mhz", None)]),
        ("v_total", i::OTG_V_TOTAL[0], |v| v + 1, &[("v_total", None), ("refresh_mhz", None)]),
        ("h_blank", i::OTG_H_BLANK[0], |v| v + 1, &[("h_active", None), ("h_blank", None)]),
        ("h_sync", i::OTG_H_SYNC[0], |v| v + (1 << 16), &[("h_sync", None)]),
        ("v_sync", i::OTG_V_SYNC[0], |v| v + (1 << 16), &[("v_sync", None)]),
        ("ppc", i::OTG_H_TIMING[0], |v| ff::OTG0_OTG_H_TIMING_CNTL__OTG_H_TIMING_DIV_MODE_CURR.put(v, 0), &[("ppc", None)]),
        ("odm", i::ODM_SOURCE[0], |_| 0x0000_0000, &[("odm", None)]),
        ("pixel_hz", i::DTO_PHASE[0], |v| v + 10_000_000, &[("pixel_hz", None), ("refresh_mhz", None)]),
        ("out_mux", i::OTG_CONTROL[0], |v| ff::OTG0_OTG_CONTROL__OTG_OUT_MUX.put(v, 2), &[("out_mux", None)]),
        ("dsc", i::DSC_TOP[1], |_| 0, &[("dsc", None)]),
        ("plane_format", i::SURFACE_CONFIG[1], |_| 8, &[("plane_format", Some(1))]),
        ("plane_pitch", i::PITCH[0], |v| v + 64, &[("plane_pitch", Some(0))]),
        ("plane_sw_mode", i::TILING[0], |v| ff::HUBP0_DCSURF_TILING_CONFIG__SW_MODE.put(v, 0), &[("plane_sw_mode", Some(0))]),
    ];
    let mut named = std::collections::BTreeSet::new();
    for (what, r, change, want) in cases {
        let mut m = card();
        kwins_mode(&mut m);
        let map = map(&m);
        let b = map.byte(r).unwrap();
        let v = m.dcn.regs[&b];
        m.dcn.regs.insert(b, change(v));
        assert_eq!(differ(&mut m), want, "{what}");
        named.extend(want.iter().map(|w| w.0));
    }
    let pipe1 = dalmode::pipe_regs().unwrap().into_iter().find(|r| r.plane == 1).unwrap();
    for (what, b, change, want) in [
        ("dispclk", map(&card()).byte(one::DISPCLK).unwrap(), (|v| v ^ 1) as fn(u32) -> u32, ("dispclk", None)),
        ("dppclk", map(&card()).byte(one::DPPCLK).unwrap(), |v| v ^ 1, ("dppclk", None)),
        ("dsc_config", map(&card()).byte(i::DSCC_CONFIG1[0]).unwrap(), |v| v ^ 0x10, ("dsc_config", None)),
        ("dp", map(&card()).byte(i::DP_STREAM[0]).unwrap(), |v| v ^ 0x100, ("dp", None)),
        ("plane_det", map(&card()).byte(i::DET_CTRL[0]).unwrap(), |v| v + 1, ("plane_det", Some(0))),
        ("plane_mpc", map(&card()).byte(i::MPCC_OPP[1]).unwrap(), |v| v ^ 2, ("plane_mpc", Some(1))),
        ("plane_pipe", pipe1.byte, |v| v ^ 1, ("plane_pipe", Some(1))),
    ] {
        let mut m = card();
        kwins_mode(&mut m);
        let v = m.dcn.regs[&b];
        m.dcn.regs.insert(b, change(v));
        assert_eq!(differ(&mut m), [want], "{what}");
        named.insert(want.0);
    }
    for (what, r, value, want) in [
        ("plane_viewport", i::VIEWPORT[0], 0x05a0_0a00u32, ("plane_viewport", Some(0))),
        ("plane_dcc_tmz", i::SURFACE_CONTROL[0], 0x202 & !f.mask, ("plane_dcc_tmz", Some(0))),
        ("dig_mode", i::DIG_BE_CLK[0], ff::DIG0_DIG_BE_CLK_CNTL__DIG_BE_MODE.put(0x810, 3), ("dig_mode", None)),
    ] {
        let mut m = card();
        kwins_mode(&mut m);
        let b = map(&m).byte(r).unwrap();
        m.dcn.regs.insert(b, value);
        assert_eq!(differ(&mut m), [want], "{what}");
        named.insert(want.0);
    }
    let mut m = card();
    kwins_mode(&mut m);
    let b = map(&m).byte(i::HUBP_CNTL[1]).unwrap();
    let v = m.dcn.regs[&b];
    m.dcn.regs.insert(b, v | 1);
    assert_eq!(differ(&mut m), [("planes", None)], "a blanked HUBP");
    let mut m = card();
    kwins_mode(&mut m);
    let b = map(&m).byte(i::OTG_CONTROL[0]).unwrap();
    m.dcn.regs.insert(b, 0);
    assert_eq!(differ(&mut m), [("otg", None)], "no lit timing generator");
    let b = map(&m).byte(one::PIXEL_RATE_DIV).unwrap();
    assert!(m.dcn.regs.contains_key(&b));
    named.extend(["planes", "otg", "v_active", "v_blank"]);
    // v_active and v_blank move together with the blank's start: one case covers both names.
    let mut m = card();
    kwins_mode(&mut m);
    let b = map(&m).byte(i::OTG_V_BLANK[0]).unwrap();
    let v = m.dcn.regs[&b];
    m.dcn.regs.insert(b, v + (1 << 16));
    assert_eq!(differ(&mut m), [("v_active", None), ("v_blank", None)]);
    assert_eq!(named.len(), FIELDS.len(), "every field of FIELDS is proved: {named:?}");
}

/// A PMFW whose clock table is not the trace's: DC's questions end at that answer (Linux's next question would
/// depend on it), the tables count as not the trace's, and even kwin's mode gets only the messages without a mode.
#[test]
fn a_pmfw_table_that_is_not_the_traces_withholds_the_modes_messages() {
    let mut m = card();
    kwins_mode(&mut m);
    let at = m.dal.answers.get_mut(&(msg::GET_DPM_FREQ_BY_INDEX, 0x0009_0001)).unwrap();
    at.1 = Some(0x8000_0709);
    let st = step(&mut m);
    assert!(!st.mode_equal() && st.stop.is_none(), "{}", st.describe());
    let t = st.tables.clone().unwrap();
    assert_eq!((t.field, t.linux.as_str()), ("pmfw", "0x80000708"), "{t:?}");
    let asked: Vec<u16> = m.dal.messages.iter().map(|x| x.0).collect();
    assert_eq!(asked, [2, 3, 4, 0x0b, 0x0b, 0x0b, 5, 6, 8, msg::NUM_OF_DISPLAYS]);
    assert!(st.seq.starts_with("linuxseq dal: the same as Linux's as far as the step came: 6 messages"), "{}", st.seq);
    assert!(dalmode::words(&st.differs()).contains("pmfw="), "{}", st.describe());
}
