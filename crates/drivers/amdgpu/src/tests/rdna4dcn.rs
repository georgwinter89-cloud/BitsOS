//! Wave 45 (DR): the display's read-only take-over against the fake card's display (`fakedcn`: the trace's first
//! reads, `linuxseq/dcn/lit.txt`, and the declared assumptions). The decode gives the mode the firmware lit, each
//! fact with the trace line it comes from; a gated pipe is never read; hostile answers end in a plain report; and
//! nothing in the item can write.

use crate::gpucore::disc::{Discovery, parse};
use crate::gpucore::psp::Hw;
use crate::rdna4::dcnbus::{DcnBus, Unread};
use crate::rdna4::dcnlit::{Ctx, Lit, OutMux, Verdict};
use crate::rdna4::dcnmap::{DcnMap, inst as i, one, refused};
use crate::rdna4::fakecard::FakeCard;
use crate::rdna4::fakedcn::{self, FakeDcn};
use crate::rdna4::fakemodel::MC_BASE;
use crate::rdna4::{dcnkms, dcntake, livedcn, policy};
use dcn401_regs::{Reg, dcn_4_1_0 as d};
use std::collections::BTreeSet;
use std::format;
use std::string::String;
use std::vec::Vec;

const PICTURE: u64 = 2560 * 1440 * 4;
const VRAM: u64 = 16_304 << 20;

fn disc() -> Discovery {
    parse(&FakeCard::measured().blob).expect("the measured blob parses")
}

fn map() -> DcnMap {
    DcnMap::from_disc(&disc()).expect("the measured table has a display")
}

fn ctx() -> Ctx {
    Ctx { vram_bytes: VRAM, mc_base: Some(MC_BASE), gop: Some((0, PICTURE)) }
}

/// The take-over over a fake display; the bytes it read.
fn take(dcn: &mut FakeDcn) -> (Lit, Vec<u32>) {
    let mut read = Vec::new();
    let lit = dcntake::take(&mut |b: u32| {
        read.push(b);
        Some(dcn.read(b).unwrap_or(0))
    }, &map(), ctx());
    (lit, read)
}

fn measured() -> FakeDcn {
    FakeDcn::measured(&disc())
}

/// Every fact of the firmware's lit state, each against the trace line it comes from (init: Linux's device init,
/// load: the whole trace's decode).
#[test]
fn the_trace_decodes_to_the_mode_the_firmware_lit() {
    let (lit, _) = take(&mut measured());
    assert_eq!(lit.stop, None);
    let m = lit.mode(0).expect("OTG0 runs a mode");
    let o = &lit.otg[0];
    for (what, ok, line) in [
        ("OTG0 on", o.enabled() == Ok(true), "init 2372: OTG0_OTG_CONTROL 0x00011201"),
        ("2560 active pixels", m.h_active == 2560, "init 2375: H blank 2672..112"),
        ("1440 active lines", m.v_active == 1440, "init 2374: V blank 1478..38"),
        ("H blank 2672..112", m.h_blank == (2672, 112), "init 2375"),
        ("V blank 1478..38", m.v_blank == (1478, 38), "init 2374"),
        ("H sync 32", m.h_sync == Ok(32), "load 22505: OTG0_OTG_H_SYNC_A 0x00200000"),
        ("V sync 5", m.v_sync == Ok(5), "load 22516: OTG0_OTG_V_SYNC_A 0x00050000"),
        ("4 pixels a clock", m.ppc == Ok(4), "load 22482: OTG0_OTG_H_TIMING_CNTL 0x00030000 (DIV_MODE_CURR 3)"),
        ("one OPP, OPP0", m.odm.map(|o| (o.count, o.opps[0])) == Ok((1, Some(0))), "init 2376: ODM0_OPTC_DATA_SOURCE_SELECT 0xfff00000"),
        ("DIO", m.out_mux == Ok(OutMux::Dio), "init 2372: OTG_OUT_MUX 0"),
        ("DTO integer 0", lit.pixel_int(0) == Ok(0), "load 22500: OTG_PIXEL_RATE_DIV 0x00008421"),
        ("DTO on", o.pixel_rate.map(|v| v & 0x10) == Ok(0x10), "load 22502: OTG0_PIXEL_RATE_CNTL 0x0001d090"),
        ("MPCC0 to OPP0", lit.mpcc[0].opp == Ok(0) && lit.mpcc[0].out_mux.map(|v| v & 0xf) == Ok(0), "init 2549, 2554"),
        ("DIG0 on, DP SST, from OTG0", lit.dig[0].enabled() == Ok(true) && lit.dig[0].mode() == Ok("DP SST") && lit.dig[0].source() == Ok(0), "init 2321-2322, load 22612"),
        ("DP0's stream on", lit.dig[0].stream_on() == Ok(true), "init 2873: DP0_DP_VID_STREAM_CNTL 0x00010201"),
        ("HUBP0 clock on", lit.plane[0].clock_on() == Ok(true), "init 2595: HUBP0_HUBP_CLK_CNTL 0x00f11111"),
        ("HUBP0 not blanked", lit.plane[0].blanked() == Ok(false), "init 2586: HUBP0_DCHUBP_CNTL 0x000f000a"),
        ("DMUB held (the secure processor's load)", lit.top.dmub_cntl == Ok(0x0008_00c6), "init 1961 (declared: row display-dmub)"),
        ("HPO idle", lit.top.hpo == Ok(0), "init 3068: HPO_TOP_HW_CONTROL 0"),
        ("a DMUB fused in", lit.top.dmub_fused_in() == Ok(true), "init 1884: CC_DC_PIPE_DIS 0x00010000 (DC_DMCUB_ENABLE)"),
    ] {
        assert!(ok, "{what}: {line}");
    }
    for k in 1..4 {
        assert_eq!(lit.otg[k].enabled(), Ok(false), "init 2538-2540: OTG{k}_OTG_CONTROL 0x00000200");
        assert_eq!(lit.mpcc[k].opp, Ok(0xf), "init 2558-2572: MPCC{k} idle");
        assert_eq!(lit.dig[k].enabled(), Ok(false), "init 2332-2353: DIG{k} off");
        assert_eq!(lit.plane[k].clock_on(), Ok(false), "init 2620-2670: HUBP{k} clock off");
    }
    for k in 0..4 {
        assert_eq!(lit.plane[k].vtg(), Ok(k as u8), "init 2586-2661: HUBP{k}'s VTG_SEL");
        assert_eq!(lit.plane[k].powered(), Ok(true), "init 2601-2676: DOMAIN{k} powered");
        assert_eq!((lit.dsc[k].powered(), lit.dsc[k].on()), (Ok(true), Ok(false)), "init 1885-1891, 2697-2760: DSC{k} powered and off");
    }
    // The declared surface: the GOP's picture.
    assert_eq!(lit.verdict(), Verdict::Ready(crate::rdna4::dcnlit::FlipTarget { otg: 0, hubps: [true, false, false, false], address: MC_BASE, pitch: 2560, format: 8, viewport: (2560, 1440), in_gop: true }));
    assert_eq!(lit.flip_target().map(|t| t.otg), Some(0));
}

/// The firmware's rate is the open row `display-rate`: no read of the trace holds the totals or the DTO, so the
/// 59.950 Hz here is the fake's declared CVT-RB values read back (an assumed-value check, not a decode of the
/// trace); without the totals or the DTO the rate is unknown, never 0.
#[test]
fn the_assumed_rate_is_the_declared_values_and_unknown_without_them() {
    let (lit, _) = take(&mut measured());
    let m = lit.mode(0).unwrap();
    assert_eq!((m.h_total, m.v_total, m.pixel_hz, m.refresh_mhz), (Ok(2720), Ok(1481), Ok(u64::from(fakedcn::ASSUMED_PIXEL_HZ)), Ok(59_950)), "the assumed values of row display-rate");
    let map = map();
    for gone in [i::OTG_V_TOTAL[0], i::DTO_PHASE[0], i::DTO_MODULO[0]] {
        let mut dcn = measured();
        dcn.regs.remove(&map.byte(gone).unwrap());
        let mut bus = |b: u32| if Some(b) == map.byte(gone) { None } else { Some(dcn.read(b).unwrap_or(0)) };
        let lit = dcntake::take(&mut bus, &map, ctx());
        let m = lit.mode(0).expect("the active size is still known");
        assert_eq!((m.h_active, m.v_active), (2560, 1440));
        assert_eq!(m.refresh_mhz, Err(Unread::Failed), "{}", gone.name);
    }
}

/// The proof of the formula from the trace: DCN 4.01's DTO (INT x MODULO + PHASE) gives kwin's 279.96 Hz from
/// kwin's own writes.
#[test]
fn the_dto_formula_gives_kwins_rate_from_kwins_writes() {
    let map = map();
    // kwin's first modeset wrote INT 1 (OTG_PIXEL_RATE_DIV 0x8423), PHASE 0x201cac30, MODULO 0x2aea5400, H_TOTAL
    // 0xa9f, V_TOTAL 0x674 (trace-load 22498-22511).
    let mut dcn = measured();
    for (r, v) in [(one::PIXEL_RATE_DIV, 0x8423), (i::DTO_PHASE[0], 0x201c_ac30), (i::DTO_MODULO[0], 0x2aea_5400), (i::OTG_H_TOTAL[0], 0xa9f), (i::OTG_V_TOTAL[0], 0x674)] {
        dcn.set(&map, r, v);
    }
    let m = take(&mut dcn).0.mode(0).unwrap();
    assert_eq!((m.pixel_hz, m.h_total, m.v_total, m.refresh_mhz), (Ok(1_258_750_000), Ok(2720), Ok(1653), Ok(279_961)));
    assert_ne!(m.pixel_hz, Ok(0x201c_ac30), "the 780M's formula (PHASE alone) would give 538.75 MHz");
}

/// Gate 6: a pipe whose domain is gated is not read; a HUBP without its clock keeps its surface unread.
#[test]
fn a_gated_pipe_is_never_read() {
    let map = map();
    let mut dcn = measured();
    dcn.set(&map, i::HUBP_DOMAIN[0], 0x8000_0000);
    let (lit, read) = take(&mut dcn);
    for r in [i::HUBP_CNTL[0], i::HUBP_CLK[0], i::DPP_CONTROL[0], i::ADDRESS[0], i::PITCH[0], i::FLIP_CONTROL[0]] {
        assert!(!read.contains(&map.byte(r).unwrap()), "{} read behind a gated domain", r.name);
    }
    assert_eq!(lit.plane[0].cntl, Err(Unread::Gated));
    assert!(matches!(lit.verdict(), Verdict::NotDriving(_)));
    let (_, read) = take(&mut measured());
    for k in 1..4 {
        assert!(!read.contains(&map.byte(i::ADDRESS[k]).unwrap()), "HUBP{k}'s surface read with its clock off");
        for r in [i::OTG_H_TOTAL[k], i::OTG_V_TOTAL[k], i::OTG_H_BLANK[k], i::OTG_H_SYNC[k], i::OTG_LOCK[k], i::ODM_WIDTH[k], i::PIXEL_RATE_CNTL[k], i::DTO_PHASE[k], i::DTO_MODULO[k]] {
            assert!(!read.contains(&map.byte(r).unwrap()), "{} read with OTG{k} off", r.name);
        }
        for r in [i::DIG_BE_CNTL[k], i::DIG_FE_CNTL[k], i::DP_LINK[k], i::DP_STREAM[k]] {
            assert!(!read.contains(&map.byte(r).unwrap()), "{} read with DIG{k}'s back end clock off", r.name);
        }
        assert!(!read.contains(&map.byte(i::MPCC_TOP[k]).unwrap()), "MPCC{k}'s TOP_SEL read while it is idle");
    }
    // The HPO encoders are never read (the trace never touches them; `dccg401_init` gates their clocks).
    let hpo: Vec<&str> = d::REGS.iter().filter(|r| r.name.starts_with("DP_STREAM_ENC") || r.name.starts_with("DP_LINK_ENC")).filter(|r| map.byte(**r).is_some_and(|b| read.contains(&b))).map(|r| r.name).collect();
    assert!(hpo.is_empty(), "{hpo:?}");
    let mut dcn = measured();
    dcn.set(&map, i::DSC_DOMAIN[2], 0x8000_0000);
    let (_, read) = take(&mut dcn);
    assert!(!read.contains(&map.byte(i::DSC_TOP[2]).unwrap()));
}

/// Gates 6 and 7 end in a plain report: a blanked plane, an OTG that is off, a pending flip, a held lock.
#[test]
fn what_is_not_driving_says_why() {
    let map = map();
    for (r, v, want) in [
        (i::HUBP_CNTL[0], 0x000f_000b, "no unblanked plane"),
        (i::OTG_CONTROL[0], 0x0001_1200, "no timing generator runs"),
        (i::FLIP_CONTROL[0], 0x100, "a flip is pending"),
        (i::FLIP_CONTROL[0], 0x1, "update lock is held"),
        (i::VMID[0], 3, "VMID other than 0"),
        (i::SURFACE_CONTROL[0], 0x2, "DCC or TMZ"),
        (i::OTG_LOCK[0], 0x101, "master update lock is held"),
        (i::ADDRESS_HIGH[0], 0x7f, "no unblanked plane"),
        (i::INUSE_HIGH[0], 0x7f, "in-use address differs"),
        (i::INUSE[0], 0x1000, "in-use address differs"),
    ] {
        let mut dcn = measured();
        dcn.set(&map, r, v);
        match take(&mut dcn).0.verdict() {
            Verdict::NotDriving(why) => assert!(why.contains(want), "{} {v:#x}: {why}", r.name),
            other => panic!("{} {v:#x}: {other:?}", r.name),
        }
    }
}

fn xorshift(s: &mut u64) -> u32 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s as u32
}

/// A card that is gone ends at the first read; zeros, all ones on some reads and random answers never panic.
#[test]
fn hostile_answers_end_in_a_plain_report() {
    let map = map();
    let mut n = 0;
    let lit = dcntake::take(&mut |_b: u32| {
        n += 1;
        Some(u32::MAX)
    }, &map, ctx());
    assert_eq!((n, lit.reads, lit.all_ones), (1, 1, 1));
    assert!(matches!(lit.verdict(), Verdict::Gone(_)));
    assert_eq!(dcnkms::lines(&lit).len(), 1);
    // All ones past the first read: nothing after it is read, and the verdict says so.
    let at = map.byte(i::OTG_CONTROL[0]).unwrap();
    let mut dcn = measured();
    let mut after = 0;
    let lit = dcntake::take(&mut |b: u32| {
        if after > 0 || b == at {
            after += 1;
            return Some(u32::MAX);
        }
        Some(dcn.read(b).unwrap_or(0))
    }, &map, ctx());
    assert_eq!((after, lit.all_ones), (1, 1), "a read after the first all ones");
    assert_eq!((lit.otg[0].control, lit.otg[1].control, lit.plane[0].domain), (Err(Unread::AllOnes), Err(Unread::Stopped), Err(Unread::Stopped)));
    assert!(matches!(lit.verdict(), Verdict::NotDriving(w) if w.contains("all ones")));
    let lit = dcntake::take(&mut |_b: u32| None, &map, ctx());
    assert!(matches!(lit.verdict(), Verdict::Gone(_)));
    let lit = dcntake::take(&mut |_b: u32| Some(0), &map, ctx());
    assert!(matches!(lit.verdict(), Verdict::NotDriving(_)), "a card of zeros");
    for seed in 1..400u64 {
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let lit = dcntake::take(&mut |_b: u32| if s % 7 == 0 { xorshift(&mut s); Some(u32::MAX) } else { Some(xorshift(&mut s)) }, &map, ctx());
        let _ = (lit.verdict(), dcnkms::lines(&lit), dcnkms::view(&lit));
    }
}

/// A pipe fused off (CC_DC_PIPE_DIS) is not read at all.
#[test]
fn a_fused_pipe_is_not_read() {
    let map = map();
    let mut dcn = measured();
    dcn.set(&map, one::PIPE_DIS, 0x0001_0008);
    let (lit, read) = take(&mut dcn);
    for r in [i::OTG_CONTROL[3], i::HUBP_DOMAIN[3], i::DIG_BE_CLK[3], i::MPCC_OPP[3]] {
        assert!(!read.contains(&map.byte(r).unwrap()), "{}", r.name);
    }
    assert_eq!(lit.otg[3].control, Err(Unread::Skipped));
    assert!(matches!(lit.verdict(), Verdict::Ready(_)), "pipe 0 still scans");
}

/// A harvested display (DC_FULL_DIS) or a fused pipe 0, which Linux asserts never happens: one read, then a plain
/// line.
#[test]
fn a_harvested_display_is_not_read() {
    let map = map();
    for (v, want) in [(0x0001_1000, "whole display is harvested"), (0x0001_0001, "pipe 0 is fused off"), (0x0000_1001, "harvested")] {
        let mut dcn = measured();
        dcn.set(&map, one::PIPE_DIS, v);
        let (lit, read) = take(&mut dcn);
        assert_eq!((read.len(), lit.reads), (1, 1), "{v:#x}");
        match lit.verdict() {
            Verdict::Gone(why) => assert!(why.contains(want), "{v:#x}: {why}"),
            other => panic!("{v:#x}: {other:?}"),
        }
        assert_eq!(dcnkms::lines(&lit).len(), 1);
    }
}

/// An OTG that is off has no ODM source, even though its register reads SEG0 0.
#[test]
fn an_otg_that_is_off_has_no_odm() {
    let (lit, _) = take(&mut measured());
    for k in 1..4 {
        assert_eq!(lit.otg[k].odm, Ok(0xfff0_0000), "init 2911-2931: ODM{k}_OPTC_DATA_SOURCE_SELECT");
        assert_eq!(lit.otg[k].odm(), Err(Unread::Skipped), "OTG{k}");
    }
}

/// `in_gop`, the flag a later flip trusts: false without a GOP, without an MC base, and for a surface outside the
/// firmware's picture; true only inside it.
#[test]
fn the_surface_is_the_gops_only_when_it_lies_inside_it() {
    let map = map();
    let target = |ctx: Ctx, high: u32, low: u32| {
        let mut dcn = measured();
        dcn.set(&map, i::ADDRESS_HIGH[0], high);
        dcn.set(&map, i::INUSE_HIGH[0], high);
        dcn.set(&map, i::ADDRESS[0], low);
        dcn.set(&map, i::INUSE[0], low);
        let lit = dcntake::take(&mut |b: u32| Some(dcn.read(b).unwrap_or(0)), &map, ctx);
        match lit.verdict() {
            Verdict::Ready(t) => t.in_gop,
            other => panic!("{ctx:?} {high:#x} {low:#x}: {other:?}"),
        }
    };
    let high = fakedcn::ASSUMED_SURFACE_HIGH;
    assert!(target(ctx(), high, 0));
    assert!(target(ctx(), high, (PICTURE - 4) as u32), "the picture's last pixel");
    assert!(!target(Ctx { gop: None, ..ctx() }, high, 0), "no GOP known");
    assert!(!target(Ctx { gop: Some((0x10_0000, PICTURE)), ..ctx() }, high, 0), "before the picture");
    assert!(!target(ctx(), high, PICTURE as u32), "past the picture's end");
    let lit = dcntake::take(&mut |b: u32| Some(measured().read(b).unwrap_or(0)), &map, Ctx { mc_base: None, ..ctx() });
    assert!(matches!(lit.verdict(), Verdict::NotDriving(_)), "no MC base: the surface is in no known VRAM");
    assert!(!lit.in_vram(MC_BASE));
}

/// Every register the take-over may read: the instance arrays and the singles (and the MMHUB base the look reads).
fn take_list() -> Vec<Reg> {
    let mut v: Vec<Reg> = std::vec![one::PIPE_DIS, one::PINSTRAPS, one::PIXEL_RATE_DIV, one::DISPCLK, one::DPPCLK, one::HPO_TOP, one::DMCUB_CNTL, one::DMCUB_CNTL2, one::DMCUB_SCRATCH0];
    for a in [
        i::OTG_CONTROL, i::OTG_H_TOTAL, i::OTG_V_TOTAL, i::OTG_H_BLANK, i::OTG_V_BLANK, i::OTG_H_SYNC, i::OTG_V_SYNC, i::OTG_H_TIMING, i::OTG_LOCK, i::OTG_DOUBLE_BUFFER,
        i::ODM_SOURCE, i::ODM_WIDTH, i::ODM_INPUT, i::VTG_CONTROL, i::PIXEL_RATE_CNTL, i::DTO_PHASE, i::DTO_MODULO, i::MPCC_OPP, i::MPCC_TOP, i::MPC_OUT,
        i::HUBP_CNTL, i::HUBP_CLK, i::SURFACE_CONFIG, i::TILING, i::VIEWPORT, i::VIEWPORT_START, i::PITCH, i::ADDRESS, i::ADDRESS_HIGH, i::SURFACE_CONTROL,
        i::FLIP_CONTROL, i::FLIP_CONTROL2, i::VMID, i::INUSE, i::INUSE_HIGH, i::DPP_CONTROL, i::DET_CTRL, i::DIG_BE_CLK, i::DIG_BE_EN, i::DIG_BE_CNTL,
        i::DIG_FE_CNTL, i::DP_LINK, i::DP_STREAM, i::DSC_TOP, i::DSCC_CONFIG1, i::DSC_FORWARD, i::HUBP_DOMAIN, i::DSC_DOMAIN,
    ] {
        v.extend(a);
    }
    v
}

/// Each register of the list has its place inside BAR5, no other name of the header shares its dword (202 dwords
/// carry two or three names, none of these), none is refused, and instance k's fields are instance 0's.
#[test]
fn the_take_overs_registers_are_placed_and_unshared() {
    let map = map();
    let list = take_list();
    let mut dwords = BTreeSet::new();
    for r in &list {
        let b = map.byte(*r).unwrap_or_else(|| panic!("{} has no place", r.name));
        assert!(dwords.insert(b / 4), "{} read twice", r.name);
        let sharing: Vec<&str> = d::REGS.iter().filter(|o| o.name != r.name && map.dword(**o) == map.dword(*r)).map(|o| o.name).collect();
        assert!(sharing.is_empty(), "{} shares its dword with {sharing:?}", r.name);
    }
    assert_eq!(list.len(), 9 + 48 * 4);
    // Strides are not written in code: each array's instance k lies at instance 0 plus k strides of the header.
    for a in [i::OTG_CONTROL, i::HUBP_CNTL, i::ADDRESS, i::DIG_BE_CLK, i::MPCC_OPP, i::DSC_TOP] {
        let s = map.dword(a[1]).unwrap() - map.dword(a[0]).unwrap();
        assert!((1..4).all(|k| map.dword(a[k]) == Some(map.dword(a[0]).unwrap() + s * k as u32)), "{}", a[0].name);
    }
    use d::f;
    for (a, b) in [
        (f::OTG0_PIXEL_RATE_CNTL__DP_DTO0_ENABLE, f::OTG3_PIXEL_RATE_CNTL__DP_DTO3_ENABLE),
        (f::OTG0_OTG_CONTROL__OTG_MASTER_EN, f::OTG2_OTG_CONTROL__OTG_MASTER_EN),
        (f::HUBP0_HUBP_CLK_CNTL__HUBP_CLOCK_ENABLE, f::HUBP1_HUBP_CLK_CNTL__HUBP_CLOCK_ENABLE),
        (f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_PENDING, f::HUBPREQ3_DCSURF_FLIP_CONTROL__SURFACE_FLIP_PENDING),
        (f::DIG0_DIG_FE_CNTL__DIG_SOURCE_SELECT, f::DIG3_DIG_FE_CNTL__DIG_SOURCE_SELECT),
        (f::DOMAIN0_PG_STATUS__DOMAIN_PGFSM_PWR_STATUS, f::DOMAIN19_PG_STATUS__DOMAIN_PGFSM_PWR_STATUS),
        (f::DSCRM0_DSCRM_DSC_FORWARD_CONFIG__DSCRM_DSC_FORWARD_EN, f::DSCRM2_DSCRM_DSC_FORWARD_CONFIG__DSCRM_DSC_FORWARD_EN),
        (f::DP0_DP_LINK_CNTL__DP_LINK_TRAINING_COMPLETE, f::DP1_DP_LINK_CNTL__DP_LINK_TRAINING_COMPLETE),
    ] {
        assert_eq!(a, b);
    }
    // What a read must not touch is refused by name, and has no place.
    for r in [d::AZF0ENDPOINT0_AZALIA_F0_CODEC_ENDPOINT_INDEX, d::AZF0ENDPOINT0_AZALIA_F0_CODEC_ENDPOINT_DATA, d::DP_AUX0_AUX_SW_DATA, d::DC_GPIO_DDC1_A, d::DMCUB_INBOX1_RPTR] {
        assert!(refused(r) && map.byte(r).is_none(), "{}", r.name);
    }
    assert!(list.iter().all(|r| !refused(*r)));
}

/// Each rule of `refused` on its own, over the whole header: every register a rule names is refused and has no
/// place, and for each rule a register exists that only it catches (so dropping it fails here).
#[test]
fn each_refusal_rule_holds_over_the_whole_header() {
    let map = map();
    let prefixes = ["AZ", "DP_AUX", "DC_GPIO", "DMCUB_INBOX", "DMCUB_OUTBOX", "DC_I2C"];
    let by_prefix = |r: &Reg| prefixes.iter().filter(|p| r.name.starts_with(**p)).count();
    let suffix = |r: &Reg| r.name.ends_with("_INDEX") || r.name.ends_with("_DATA");
    for r in d::REGS.iter().filter(|r| by_prefix(*r) > 0 || suffix(*r)) {
        assert!(refused(*r) && map.byte(*r).is_none(), "{} is not refused", r.name);
    }
    for p in prefixes {
        let only = d::REGS.iter().find(|r| r.name.starts_with(p) && by_prefix(*r) == 1 && !suffix(*r));
        assert!(only.is_some(), "no register that only the prefix {p} refuses");
    }
    for end in ["_INDEX", "_DATA"] {
        let only = d::REGS.iter().find(|r| r.name.ends_with(end) && by_prefix(*r) == 0);
        assert!(only.is_some(), "no register that only the suffix {end} refuses");
    }
    for r in [d::DMCUB_OUTBOX1_RPTR, d::DC_I2C_CONTROL, d::DMCUB_INBOX1_RPTR] {
        assert!(refused(r) && map.byte(r).is_none(), "{}", r.name);
    }
}

/// The registers the take-over reads on the measured state that are no first read of the trace: those of a live
/// block Linux never read at all (only wrote), and those Linux read only after it wrote them or their block. Both
/// are exactly the lists of section 7's row `display-reads`, each name there. Everything else it reads there is a
/// first read of the trace (`lit.txt`) or one of the DMUB's three.
#[test]
fn the_reads_that_are_no_first_read_of_the_trace_are_the_declared_ones() {
    let map = map();
    let (_, read) = take(&mut measured());
    let traced: BTreeSet<&str> = fakedcn::LIT.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_whitespace().nth(2)).collect();
    let name = |b: u32| d::REGS.iter().find(|r| map.byte(**r) == Some(b)).map(|r| r.name).unwrap();
    let mut untraced: Vec<&str> = read.iter().map(|b| name(*b)).filter(|n| !traced.contains(n) && !n.starts_with("DMCUB_")).collect();
    untraced.sort_unstable();
    let never = [i::OTG_H_TOTAL[0], i::OTG_V_TOTAL[0], i::DTO_PHASE[0], i::DTO_MODULO[0], i::MPCC_TOP[0], i::ADDRESS[0], i::ADDRESS_HIGH[0], i::VIEWPORT[0], i::VIEWPORT_START[0]];
    let later = [i::OTG_LOCK[0], i::DP_LINK[0], i::SURFACE_CONFIG[0], i::TILING[0], i::PITCH[0], i::SURFACE_CONTROL[0], i::FLIP_CONTROL[0], i::VMID[0], i::INUSE[0], i::INUSE_HIGH[0]];
    let declared: Vec<Reg> = never.iter().chain(later.iter()).copied().collect();
    let mut want: Vec<&str> = declared.iter().map(|r| r.name).collect();
    want.sort_unstable();
    assert_eq!(untraced, want);
    let spec = include_str!("../../../../../plan/spec/gpu-rdna4.md");
    let row = spec.lines().find(|l| l.starts_with("| `display-reads` |")).expect("the row display-reads");
    for n in want {
        assert!(row.contains(n), "row display-reads does not name {n}");
    }
}

/// The fixture holds the trace's first reads, each as the dword the crate places its name at; the fake answers
/// them, and every declared assumption names its row of section 7.
#[test]
fn the_fake_display_is_the_trace_plus_the_declared_rows() {
    let map = map();
    let lines: Vec<&str> = fakedcn::LIT.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(lines.len(), 98);
    for l in &lines {
        let t: Vec<&str> = l.split_whitespace().collect();
        let r = dcn401_regs::by_name("dcn_4_1_0", t[2]).unwrap_or_else(|| panic!("{l}"));
        assert_eq!(format!("{:#x}", map.dword(r).unwrap()), t[3], "{l}");
        assert!(t[0].starts_with("init:") || t[0].starts_with("load:"), "{l}");
        assert!(matches!(t[5], "before" | "kept"), "{l}");
    }
    assert_eq!(fakedcn::lit_lines().count(), 98);
    let spec = include_str!("../../../../../plan/spec/gpu-rdna4.md");
    for (r, _, row, why) in fakedcn::assumed() {
        assert!(spec.contains(&format!("| `{row}` |")), "{}: row {row} is not in section 7", r.name);
        assert!(!why.is_empty() && map.byte(r).is_some(), "{}", r.name);
        assert!(!lines.iter().any(|l| l.split_whitespace().nth(2) == Some(r.name)), "{} is in the trace and assumed too", r.name);
    }
}

/// The flip fixture of wave 46 (DF) holds Linux's order: the OTG lock, per HUBP the flip registers with the
/// address's high half before its low half, the unlock, the manual trigger; the DMUB's lock only as comments.
#[test]
fn the_flip_fixture_is_linuxs_order() {
    let flip = include_str!("../rdna4/linuxseq/dcn/flip.txt");
    let w: Vec<(String, u32)> = flip.lines().filter(|l| !l.starts_with('#')).filter_map(|l| {
        let t: Vec<&str> = l.split_whitespace().collect();
        (t[1] == "W").then(|| (String::from(t[2]), u32::from_str_radix(t[4].trim_start_matches("0x"), 16).unwrap()))
    }).collect();
    let at = |n: &str, v: u32| w.iter().position(|(a, b)| a == n && *b == v).unwrap_or_else(|| panic!("{n} {v:#x}"));
    let (lock, unlock, trig) = (at("OTG0_OTG_MASTER_UPDATE_LOCK", 1), at("OTG0_OTG_MASTER_UPDATE_LOCK", 0), at("OTG0_OTG_TRIGA_MANUAL_TRIG", 1));
    for h in 0..2 {
        let (hi, lo) = (at(&format!("HUBPREQ{h}_DCSURF_PRIMARY_SURFACE_ADDRESS_HIGH"), 0x83), at(&format!("HUBPREQ{h}_DCSURF_PRIMARY_SURFACE_ADDRESS"), 0xde00_0000));
        assert!(lock < hi && hi + 1 == lo && lo < unlock, "HUBP{h}");
    }
    assert!(unlock < trig);
    assert!(flip.lines().filter(|l| l.contains("DMCUB_")).all(|l| l.starts_with("# dmub ")));
}

/// The KMS view and the look's lines in the 780M's words (the totals, the pixel clock and the rate are the fake's
/// assumed values of row `display-rate`, the surface those of `display-surface`; the rest is the trace's).
#[test]
fn the_kms_view_and_the_lines() {
    let (lit, _) = take(&mut measured());
    let t = dcnkms::view(&lit);
    assert_eq!((t.crtcs[0].enabled, t.crtcs[0].h_active, t.crtcs[0].v_active), (true, 2560, 1440));
    assert_eq!((t.crtcs[0].h_total, t.crtcs[0].v_total, t.crtcs[0].refresh_mhz), (2720, 1481, Some(59_950)), "the assumed values of row display-rate");
    assert!(t.planes[0].visible && t.planes[0].address == MC_BASE && t.planes[0].pitch == 2560 && !t.planes[1].visible);
    assert_eq!((t.encoders.len(), t.encoders[0].crtc, t.connectors[0].kind), (1, Some(0), crate::kms::ConnectorKind::DisplayPort));
    assert!(t.connectors[0].link_trained && t.connectors[0].stream_on);
    let text = dcnkms::lines(&lit).join("\n");
    for want in [
        "display take-over: ready, OTG0 with HUBP0, surface at GPU 0x8000000000, inside the firmware's picture (reads only:",
        "crtc0 (OTG0): 2560x1440 of 2720x1481, h blank 2672..112 (sync 32), v blank 1478..38 (sync 5), 4 pixels a clock, ODM 1 OPP (OPP0), output DIO, pixel clock 241500000 Hz, 59.950 Hz",
        "crtc1 (OTG1): off (OTG_CONTROL 0x00000200)",
        "plane0 (HUBP0): on crtc0: not blank, 2560x1440 at 0x00000000, pitch 2560 pixels, ARGB8888, tiling SW_MODE 0, surface at GPU 0x8000000000, held: nothing",
        "plane1 (HUBP1): powered, clock off (VTG 1",
        "encoder0 (DIG0) DP SST from crtc0, back end on; connector0 DP link trained true, stream true",
        "dsc: DSC0 off, DSC1 off, DSC2 off, DSC3 off",
        "display: CC_DC_PIPE_DIS 0x00010000 (DMUB fused in: true)",
        "hpo: HPO_TOP_HW_CONTROL 0x00000000 (the HPO encoders are not read)",
        "kms: crtc0 (OTG0): 2560x1440 of 2720x1481, pixel clock 241500000 Hz, 59.950 Hz",
        "kms: plane0 (HUBP0) on crtc0: 2560x1440 pitch 2560 format 8 at GPU 0x8000000000",
        "kms: connector0 DisplayPort on encoder0: link trained true, stream true",
        "dmub: DMCUB_CNTL 0x000800c6, DMCUB_CNTL2 0x00000001",
        "held, not running; the stage dmub starts it",
    ] {
        assert!(text.contains(want), "{want}\n{text}");
    }
}

/// A `Hw` that records every write it is asked for: the look behind it asks for none.
struct Planted {
    dcn: FakeDcn,
    writes: Vec<(u32, u32)>,
    mem_writes: usize,
}

impl Hw for Planted {
    fn reg_read(&mut self, byte: u32) -> Option<u32> {
        Some(self.dcn.read(byte).unwrap_or(0))
    }
    fn reg_write(&mut self, byte: u32, value: u32) -> bool {
        self.writes.push((byte, value));
        true
    }
    fn mem_read(&mut self, _at: u64, _buf: &mut [u8]) -> bool {
        true
    }
    fn mem_write(&mut self, _at: u64, _data: &[u8]) -> bool {
        self.mem_writes += 1;
        true
    }
    fn now_us(&mut self) -> u64 {
        0
    }
    fn delay_us(&mut self, _us: u64) {}
}

/// A bus with nothing but `read`: were a write method ever added to `DcnBus`, this impl would no longer compile.
struct OnlyRead;

impl DcnBus for OnlyRead {
    fn read(&mut self, _byte: u32) -> Option<u32> {
        Some(0)
    }
}

/// Nothing in the item can write: the bus has no write, the sources call none, and the whole look run against the
/// model, the bare fake card and a planted writer leaves every write log empty and reads only its own list.
#[test]
fn nothing_in_the_item_writes() {
    let _ = dcntake::take(&mut OnlyRead, &map(), ctx());
    for (file, text) in [
        ("rdna4/dcnmap.rs", include_str!("../rdna4/dcnmap.rs")),
        ("rdna4/dcnbus.rs", include_str!("../rdna4/dcnbus.rs")),
        ("rdna4/dcntake.rs", include_str!("../rdna4/dcntake.rs")),
        ("rdna4/dcnlit.rs", include_str!("../rdna4/dcnlit.rs")),
        ("rdna4/dcnkms.rs", include_str!("../rdna4/dcnkms.rs")),
        ("rdna4/livedcn.rs", include_str!("../rdna4/livedcn.rs")),
        ("rdna4/fakedcn.rs", include_str!("../rdna4/fakedcn.rs")),
    ] {
        let code: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
        for call in policy::FORBIDDEN_CALLS {
            for lead in [".", "::"] {
                assert!(!code.contains(&format!("{lead}{call}(")), "{file} calls {call}");
            }
        }
        assert!(!code.contains("unsafe"), "{file}");
    }
    let disc = disc();
    let mut m = crate::rdna4::fakefiles::model();
    let (lit, lines) = livedcn::look_on(&mut m, &disc, VRAM, Some((0, PICTURE)));
    assert!(matches!(lit.as_ref().map(|l| l.verdict()), Some(Verdict::Ready(_))), "{lines:?}");
    assert!(m.writes.is_empty() && m.refused.is_empty() && m.card.tried.is_empty(), "{:?} {:?}", m.writes, m.refused);
    // Every byte read is one of the take-over's registers or the MMHUB base; the model answered each from its
    // display file (no other face shadows a display register).
    let map = map();
    let mut allowed: BTreeSet<u32> = take_list().iter().filter_map(|r| map.byte(*r)).collect();
    allowed.insert(crate::rdna4::regs14::Regs14::from(&disc).unwrap().fb_base);
    let read: Vec<u32> = m.dcn.reads.iter().chain(m.card.reg_reads.iter()).copied().collect();
    assert!(read.iter().all(|b| allowed.contains(b)), "{:x?}", read.iter().filter(|b| !allowed.contains(b)).collect::<Vec<_>>());
    let fresh = measured();
    for (b, v) in &fresh.regs {
        assert_eq!(m.reg_read(*b), Some(*v), "byte {b:#x}");
    }
    let mut bare = FakeCard::measured();
    let (_, lines) = livedcn::look_on(&mut bare, &disc, VRAM, None);
    assert!(bare.tried.is_empty() && lines[0].starts_with("display take-over: not driving"), "{lines:?}");
    let mut p = Planted { dcn: measured(), writes: Vec::new(), mem_writes: 0 };
    let (lit, _) = livedcn::look_on(&mut p, &disc, VRAM, Some((0, PICTURE)));
    assert!(p.writes.is_empty() && p.mem_writes == 0 && lit.is_some());
}

/// The second card is never looked at; a card that is not attached says so.
#[test]
fn the_look_on_a_card_without_its_attach() {
    use crate::devs::{Device, Family, Key};
    let other = Device::detached(Key::new(0, 7, 0, 0), 1, Family::Rdna4, false);
    assert_eq!(livedcn::look(other), ["display: the second card stays untouched (only the card with the picture is looked at)"]);
    let lone = Device::detached(Key::new(0, 4, 0, 0), 0, Family::Rdna4, true);
    assert_eq!(livedcn::look(lone), ["display: the card is not attached: nothing read"]);
}

/// While a stage call of the card holds its Claim the look reads nothing; the look holds the Claim itself while it
/// runs and gives it back, so a stage call can begin after it.
#[test]
fn the_look_waits_for_no_stage_call_and_blocks_none_after_it() {
    use crate::devs::{Device, Family, Key};
    use crate::rdna4::livestage::Claim;
    let key = Key::new(0, 5, 0, 0);
    let dev = Device::detached(key, 0, Family::Rdna4, true);
    let call = Claim::take(key).expect("no call runs");
    assert_eq!(livedcn::look(dev), ["display: a stage call of this card is running; nothing read"]);
    drop(call);
    assert_eq!(livedcn::look(dev), ["display: the card is not attached: nothing read"]);
    assert!(Claim::take(key).is_some(), "the look kept the card's Claim");
}
