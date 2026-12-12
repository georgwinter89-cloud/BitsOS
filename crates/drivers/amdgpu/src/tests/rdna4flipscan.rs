//! Wave 46 (DF): the RX 9070 XT's scanout pair (`dcnscan`) on the fake engine (`fakeflip`) over the take-over's fake
//! display: A0 -> A1 -> A0 lands on every lit HUBP (one, and two of an ODM split); a late flip and a refused write
//! drop their frame with the lock released; both windows go out for FBIO_BITSOS_SCANOUT; the console's presents
//! reach the shown buffer; the vblank clock is the OTG's; the restore puts A0 back only after a flip; the 780M's pace
//! check runs on it; the CRC is only read; and the plan refuses every surface that is not the firmware's plain
//! picture.

use crate::flip::Seq;
use crate::flip_test;
use crate::ktests_rdna4heap::BAR0;
use crate::rdna4::dcnmap::{DcnMap, inst as i};
use crate::rdna4::dcnscan::{Picture, Plan, VramFb};
use crate::rdna4::fakedcn::FakeDcn;
use crate::rdna4::fakeflip::{Access, odm_two};
use crate::ktests_rdna4heap::VRAM;
use crate::rdna4::dcnlit::Ctx;
use crate::rdna4::dcnmap::one;
use crate::rdna4::fakeflippair::{self as fp, LEN, PICTURE, Pair, STRIDE, W, mc, scanout_b};
use crate::rdna4::fakemodel::MC_BASE;
use crate::scanout::LATE_NS;
use dcn401_regs::dcn_4_1_0::f;
use gopfb::fbdev::flip::{DirectBuffer, FlipError};
use std::string::String;
use std::vec;
use std::vec::Vec;

fn rig_with(tweak: impl FnOnce(&mut FakeDcn, &DcnMap)) -> Pair {
    fp::pair(tweak).expect("the pair")
}

fn rig() -> Pair {
    rig_with(|_, _| {})
}

fn frame(v: u32) -> Vec<u32> {
    vec![v; (W * fp::H) as usize]
}

fn plan_with(tweak: impl FnOnce(&mut FakeDcn, &DcnMap), picture: Picture, a1: core::ops::Range<u64>) -> Result<Plan, String> {
    fp::plan_with(tweak, picture, a1).expect("the fake display").0
}

/// A0 -> A1 -> A0 on the firmware's one HUBP and on two of an ODM split: each lands, every lit HUBP scans the
/// buffer ordered, nothing stays pending, the frame counter moved, one trigger per flip, nothing refused.
#[test]
fn a_flip_to_a1_and_back_lands() {
    for two in [false, true] {
        let r = if two { rig_with(odm_two) } else { rig() };
        assert_eq!(r.hubps.len(), if two { 2 } else { 1 });
        assert!(r.shows(MC_BASE), "A0 at the start: {:x?}", r.shown());
        let f0 = r.s.vblank().unwrap().last.sequence;
        r.flip_to_ok(0x00ff_0000);
        assert!(r.shows(r.a1), "A1: {:x?}", r.shown());
        assert_eq!(r.s.shown(), 1);
        let mut px = [0u32; 4];
        let a1 = VramFb { vram: r.vram[1].clone(), start: 0, len: LEN };
        assert!(gopfb::FbTarget::read_pixels(&a1, 0, &mut px) && px == [0x00ff_0000; 4], "A1 holds the frame");
        r.flip_to_ok(0x0000_ff00);
        assert!(r.shows(MC_BASE), "A0 again: {:x?}", r.shown());
        assert!(r.s.vblank().unwrap().last.sequence > f0, "the frame counter moved");
        assert_eq!((r.e.triggers(), r.s.regs().refused(), r.e.refused().len(), r.locked()), (2, 0, 0, false));
        assert_eq!((r.s.state().ordered, r.s.state().landed, r.s.state().late), (2, 2, 0));
    }
}

/// A flip that never lands is given up after 50 ms: its frame is dropped, the lock is not left set, the next frame
/// flips.
#[test]
fn a_late_flip_is_dropped_and_the_next_one_flips() {
    let r = rig();
    r.e.set_stuck(true);
    let src = frame(3);
    let _ = r.s.begin(&src, W).unwrap();
    let seq = r.s.commit().unwrap();
    let t0 = r.e.now();
    assert_eq!(r.s.wait(seq), Err(FlipError::Late));
    assert!(r.e.now() - t0 >= LATE_NS - r.s.timing().period_ns(), "waited about 50 ms");
    assert!(!r.locked() && r.s.state().late == 1);
    r.e.set_stuck(false);
    r.flip_to_ok(4);
    assert_eq!(r.s.state().late, 1, "one late flip, one frame dropped");
}

/// A write the engine refuses inside the order: the frame is dropped (Late), the lock released, no trigger; the
/// next frame flips.
#[test]
fn a_refused_write_drops_the_frame_with_the_lock_released() {
    let r = rig();
    let addr = r.map.hubp[0].addr;
    r.e.set_refuse(Some(addr));
    let src = frame(5);
    let _ = r.s.begin(&src, W).unwrap();
    assert_eq!(r.s.commit(), Err(FlipError::Late));
    assert!(!r.locked() && r.e.triggers() == 0 && r.s.state().late == 1);
    assert_eq!(r.s.shown(), 0, "A0 is still the one shown");
    r.e.set_refuse(None);
    r.flip_to_ok(6);
    assert!(r.shows(r.a1));
}

/// FBIO_BITSOS_SCANOUT's two windows: the picture at BAR0's offset and scanout B, each with the GOP's stride in
/// bytes; a program's flip to the hidden one lands, one to the shown one writes nothing.
#[test]
fn both_windows_go_out_and_a_programs_flip_lands() {
    let r = rig();
    let b = scanout_b().unwrap();
    assert_eq!(r.s.direct_buffer(0), Some(DirectBuffer { phys: BAR0.phys, len: LEN, stride: STRIDE * 4 }));
    assert_eq!(r.s.direct_buffer(1), Some(DirectBuffer { phys: BAR0.phys + b.start, len: LEN, stride: STRIDE * 4 }));
    let d = r.s.direct_begin().unwrap();
    assert_eq!(d.window, 1);
    let at = r.e.log().len();
    assert_eq!(r.s.direct_flip(0), Ok(0), "the shown buffer: no flip");
    assert_eq!(r.e.log().len(), at, "nothing read or written");
    let seq = r.s.direct_flip(1).unwrap();
    r.s.wait(seq).unwrap();
    assert!(r.shows(r.a1));
}

/// The console writes the buffer shown, before and after a flip; the screen reads back what is there.
#[test]
fn presents_reach_the_shown_buffer_and_read_back() {
    let r = rig();
    let src = frame(0x0012_3456);
    r.s.present_shown(&src, W, (0, 0, 8, 2)).unwrap();
    let mut got = vec![0u32; 16];
    assert!(r.s.read_window(0, (0, 0, 8, 2), &mut got) && got.iter().all(|p| *p == 0x0012_3456));
    r.flip_to_ok(1);
    r.s.present_shown(&frame(0x0065_4321), W, (0, 0, 8, 2)).unwrap();
    assert!(r.s.read_window(1, (0, 0, 8, 2), &mut got) && got.iter().all(|p| *p == 0x0065_4321), "A1 is shown now");
    assert!(!r.s.read_window(0, (0, 0, W + 1, 1), &mut got), "outside the size shown");
}

/// The vblank clock: the OTG's frame counter and its line through the firmware mode's timing (2720 x 1481 at
/// 241.5 MHz, the take-over's assumed values).
#[test]
fn the_vblank_clock_is_the_otgs() {
    let r = rig();
    let v0 = r.s.vblank().unwrap();
    assert_eq!((v0.period_ns, v0.refresh_mhz), (r.s.timing().period_ns(), 59_950));
    r.e.advance(3 * v0.period_ns);
    let v1 = r.s.vblank().unwrap();
    assert_eq!(v1.last.sequence, v0.last.sequence + 3);
    assert!(v1.last.time_ns > v0.last.time_ns);
}

/// The Quiesce restore writes nothing before a flip, and after one orders A0 with the type found.
#[test]
fn restore_puts_a0_back_only_after_a_flip() {
    let r = rig();
    r.s.restore().unwrap();
    assert!(r.e.log().is_empty(), "nothing touched without a flip");
    r.flip_to_ok(9);
    r.s.restore().unwrap();
    r.e.advance(r.s.timing().period_ns());
    assert!(r.shows(MC_BASE) && r.s.shown() == 0);
}

/// The 780M's hardware check `pace` on the card's pair: one flip a frame, none late.
#[test]
fn the_pace_check_runs_on_the_card() {
    let r = rig();
    let base = frame(0);
    let mut src = frame(0);
    let (e, e2) = (r.e.clone(), r.e.clone());
    let p = flip_test::pace(&r.s, &move || e.now(), &move |ns| e2.advance(ns), &base, &mut src, 30, false, &|| false);
    assert_eq!((p.flips, p.late, p.error), (30, 0, None), "{}", p.text(false, r.s.timing().period_ns()));
}

/// The CRC is read as `optc1_get_crc` reads it and never switched on: None while CRC_EN is 0.
#[test]
fn the_crc_is_only_read() {
    let r = rig();
    let fm = r.map;
    let seq = crate::rdna4::dcnflip::Dcn401 { map: fm };
    assert_eq!(seq.crc_read(r.s.regs(), 0), Ok(None));
    r.e.set(fm.otg[0].crc_cntl, 1);
    r.e.set(fm.otg[0].crc_rg, 0xbbbb_aaaa);
    r.e.set(fm.otg[0].crc_b, 0xcccc);
    assert_eq!(seq.crc_read(r.s.regs(), 0), Ok(Some(0xaaaa_bbbb_cccc)));
    assert!(r.e.log().iter().all(|a| matches!(a, Access::R(..))), "only reads");
    assert_eq!(seq.frame_count(r.s.regs(), 0).map(|_| ()), Ok(()));
}

/// The plan refuses, each with its line, what a flip of the address alone cannot show: a surface off the picture or
/// at its address but not known as the GOP's, a tiled one, another format, another pitch, a pending flip, an
/// immediate flip type, a second HUBP on another surface, a second buffer too small, over A0 or past VRAM, no timing,
/// a take-over that is not ready (the OTG's lock held) or found no display.
#[test]
fn the_plan_refuses_what_is_no_plain_picture() {
    let b = mc(&scanout_b().unwrap());
    let set = |r: [dcn401_regs::Reg; 4], p: usize, v: u32| move |d: &mut FakeDcn, m: &DcnMap| d.set(m, r[p], v);
    let cases: Vec<(&str, &str, Result<Plan, String>)> = vec![
        ("off the picture", "not the firmware", plan_with(|d, m| { d.set(m, i::ADDRESS[0], 0x1000_0000); d.set(m, i::INUSE[0], 0x1000_0000) }, PICTURE, b.clone())),
        ("tiled", "tiled", plan_with(set(i::TILING, 0, f::HUBP0_DCSURF_TILING_CONFIG__SW_MODE.put(0, 1)), PICTURE, b.clone())),
        ("another format", "format", plan_with(set(i::SURFACE_CONFIG, 0, 10), PICTURE, b.clone())),
        ("a pending flip", "not ready", plan_with(set(i::FLIP_CONTROL, 0, f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_PENDING.mask), PICTURE, b.clone())),
        ("another pitch", "pitch", plan_with(|_, _| {}, Picture { stride: 1920, ..PICTURE }, b.clone())),
        ("HUBP1 elsewhere", "HUBP1", plan_with(|d, m| { odm_two(d, m); d.set(m, i::ADDRESS[1], 0x40_0000); d.set(m, i::INUSE[1], 0x40_0000) }, PICTURE, b.clone())),
        ("A1 too small", "cannot hold", plan_with(|_, _| {}, PICTURE, b.start..b.start + (1 << 20))),
        ("A1 over A0", "cannot hold", plan_with(|_, _| {}, PICTURE, MC_BASE..MC_BASE + b.end - b.start)),
        ("no pixel clock", "pixel clock", plan_with(set(i::DTO_MODULO, 0, 0), PICTURE, b.clone())),
        ("an immediate flip type", "immediately", plan_with(set(i::FLIP_CONTROL, 0, f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_TYPE.put(0, 1)), PICTURE, b.clone())),
        ("not the GOP's", "not the firmware", fp::plan_in(|_, _| {}, Ctx { vram_bytes: VRAM, mc_base: Some(MC_BASE), gop: None }, PICTURE, b.clone()).unwrap().0),
        ("A1 past VRAM", "cannot hold", plan_with(|_, _| {}, PICTURE, MC_BASE + VRAM..MC_BASE + VRAM + PICTURE.bytes())),
        ("A1 ending past VRAM", "cannot hold", plan_with(|_, _| {}, PICTURE, MC_BASE + VRAM - PICTURE.bytes() / 2..MC_BASE + VRAM + PICTURE.bytes() / 2)),
        ("the OTG's lock held", "not ready", plan_with(set(i::OTG_LOCK, 0, f::OTG0_OTG_MASTER_UPDATE_LOCK__OTG_MASTER_UPDATE_LOCK.mask), PICTURE, b.clone())),
        ("no display", "not ready", plan_with(|d, m| d.set(m, one::PIPE_DIS, u32::MAX), PICTURE, b.clone())),
    ];
    for (what, want, r) in cases {
        assert!(r.as_ref().is_err_and(|e| e.contains(want)), "{what}: {:?}", r.map(|p| p.found));
    }
    assert!(plan_with(|_, _| {}, PICTURE, b).is_ok(), "the firmware's own picture is taken");
}


impl Pair {
    fn flip_to_ok(&self, v: u32) -> u64 {
        self.flip_to(v).unwrap()
    }

    fn locked(&self) -> bool {
        self.e.locked()
    }
}
