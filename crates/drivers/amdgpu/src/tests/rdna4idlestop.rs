//! Wave 58 (DI): stop instead of guess (Georg 25.11.). A DMUB answer that is not Linux's (a read pointer that never
//! reaches the write pointer within Linux's 100000 polls, one past the ring, a GPINT word never taken) stops the idle
//! path for the boot with its reason, nothing more is sent, and the flips go on as without it. A missing input (the
//! DMUB not started, fused off, never ready; DS's answers, a channel count of 0 among them; the card's revision; a lit
//! pipe; the frame; a picture of a mode the trace does not hold) stops it before anything is sent.

use crate::rdna4::dcnidle::{self, Cab, Inputs};
use crate::rdna4::dalstate::{Pstate, WmSet};
use crate::rdna4::idleseam::{Told, Unarmed};
use crate::rdna4::dmubinbox::MAX_WAIT_US;
use crate::rdna4::fakedmubring::Knobs;
use crate::rdna4::fakeflippair::{self as fp, Pair};
use crate::rdna4::fakeflip::Access;
use crate::rdna4::fakeidlerig::{self, Rig};

fn rig(k: impl FnOnce(&mut Knobs)) -> (Pair, Rig) {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let r = fakeidlerig::rig(&p).expect("the idle path armed");
    r.ring.set(k);
    (p, r)
}

/// ENTER and the hysteresis: the first allow goes out.
fn allow(p: &Pair, r: &Rig) -> Option<Option<u64>> {
    let f = p.s.timing().period_ns();
    r.idle.tick(p.e.now(), || true);
    r.idle.tick(p.e.now() + 4 * f, || true)
}

fn flips_still(p: &Pair) {
    let src = std::vec![7u32; (fp::W * fp::H) as usize];
    let b = p.s.begin(&src, fp::W).expect("begin");
    devmodel::display::DisplayDevice::present(b, &src, fp::W, (0, 0, fp::W, fp::H)).expect("present");
    let seq = p.s.commit().expect("the flip goes on without the idle path");
    p.s.wait(seq).expect("and lands");
}

#[test]
fn a_read_pointer_that_never_moves_stops_after_linuxs_bound() {
    let (p, r) = rig(|k| k.stuck = true);
    assert_eq!(allow(&p, &r), None, "the path stopped");
    let rptr_reads = r.ring.log().iter().filter(|a| matches!(a, Access::R(b, _) if *b == fakeidlerig::places(1).expect("places").rptr)).count();
    assert_eq!(rptr_reads as u32, MAX_WAIT_US + 1, "the execute's read and Linux's 100000 polls");
    let rep = r.idle.report().expect("the report");
    assert!(rep.stopped.as_ref().is_some_and(|w| w.contains("did not take the command within Linux's 100000 us")), "{rep:?}");
    let at = r.ring.log().len();
    assert_eq!(r.idle.tick(p.e.now() + 100 * p.s.timing().period_ns(), || true), None);
    assert_eq!(r.ring.log().len(), at, "the thread sends nothing more");
    // The allow's state is unknown: the first exit sends the disallow once more (not taken: lost), then nothing.
    drop(r.idle.busy(p.e.now()));
    assert_eq!(r.idle.report().map(|x| x.cab), Some(Cab::Lost));
    let at = r.ring.log().len();
    drop(r.idle.busy(p.e.now()));
    assert_eq!(r.ring.log().len(), at, "nothing more goes to the DMUB");
    flips_still(&p);
}

#[test]
fn a_read_pointer_past_the_ring_stops_at_once() {
    let (p, r) = rig(|k| k.rptr_bad = Some(0x2040));
    assert_eq!(allow(&p, &r), None);
    let rep = r.idle.report().expect("the report");
    assert!(rep.stopped.as_ref().is_some_and(|w| w.contains("past the ring")), "{rep:?}");
    assert_eq!(rep.cab, Cab::Unknown, "the write pointer went out before the bad read: the DMUB may have taken the allow");
    flips_still(&p);
}

#[test]
fn a_gpint_word_never_taken_stops_before_any_command() {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let mut k = Knobs::trace();
    k.gpint_stuck = true;
    let r = fakeidlerig::rig_with(&p, &fakeidlerig::inputs(&p), k);
    assert!(r.as_ref().is_err_and(|e| e.contains("not taken within 30 us")), "{:?}", r.as_ref().err());
    flips_still(&p);
}

#[test]
fn a_dmub_that_does_not_run_takes_nothing() {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let mut k = Knobs::trace();
    k.running = false;
    let r = fakeidlerig::rig_with(&p, &fakeidlerig::inputs(&p), k);
    assert!(r.is_err(), "the MALL configuration's read did not answer");
}

#[test]
fn every_missing_input_stops_before_anything_is_sent() {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let ok = fakeidlerig::inputs(&p);
    let cases: [(&str, Inputs); 15] = [
        ("not started", Inputs { dmub_passed: false, ..ok }),
        ("fused off", Inputs { dmub_unsupported: true, ..ok }),
        ("never said ready", Inputs { dmub_ready: false, ..ok }),
        ("power messages were not sent: the step dal did not run", Inputs { told: Err(Unarmed::NotRun), ..ok }),
        ("power messages were not sent: the step dal stopped", Inputs { told: Err(Unarmed::Stopped), ..ok }),
        ("no OK with a value to message 0x2", Inputs { told: Err(Unarmed::NoAnswer(0x2)), ..ok }),
        ("the firmware's mode is not one the step dal could replay", Inputs { told: Err(Unarmed::Mode), ..ok }),
        ("the hub runs on the firmware's watermarks", Inputs { told: Err(Unarmed::Watermarks(WmSet::Firmware)), ..ok }),
        ("p-state switching is not told, not allowed", Inputs { told: Err(Unarmed::Pstate(Pstate::NotTold)), ..ok }),
        ("revision (STRAP0) was not read", Inputs { rev_id: None, ..ok }),
        ("no lit pipe", Inputs { lit: 0, ..ok }),
        ("no lit pipe", Inputs { lit: 0x10, ..ok }),
        ("frame length is not known", Inputs { frame_ns: 0, ..ok }),
        ("gave no channel count", Inputs { told: Ok(Told { umc_channels: 0, ..fakeidlerig::TOLD }), ..ok }),
        ("not the trace's 2560 x 1440", Inputs { width: 1920, height: 1080, ..ok }),
    ];
    for (why, i) in cases {
        let r = fakeidlerig::rig_with(&p, &i, Knobs::trace());
        assert!(r.as_ref().is_err_and(|e| e.contains(why)), "{why}: {:?}", r.as_ref().err());
    }
    assert!(dcnidle::plan(&ok).is_ok());
}

/// A picture bigger than the cache's 16 ways is Linux's NOT_FIT: the allow says so, and the MALL is not used.
#[test]
fn a_picture_that_does_not_fit_sends_linuxs_not_fit() {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let i = Inputs { told: Ok(Told { umc_channels: 2, ..fakeidlerig::TOLD }), ..fakeidlerig::inputs(&p) };
    let r = fakeidlerig::rig_with(&p, &i, Knobs::trace()).expect("the idle path");
    assert_eq!(r.plan.mall_sel, 0);
    assert_eq!(r.ring.mall(0), 0x8, "USE_MALL_SEL 0, MALL_PREF_CMD_TYPE 1");
    allow(&p, &r);
    assert_eq!(r.ring.done(), [rdna4_core::dmubcmd::Sent::NotFit]);
    assert!(!r.ring.allowed());
}
