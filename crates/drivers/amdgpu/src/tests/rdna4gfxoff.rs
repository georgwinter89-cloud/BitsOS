//! Wave 50 (PM): GFXOFF's failure paths on the fake card, and the IH reader's way to GC with GFXOFF allowed
//! (`gfxih::Held`, `ihfault`): a fault of GFXHUB takes GFXOFF back before its status is read, or is counted unread.

use super::rdna4late::{allow, gfxoff};
use crate::gpucore::psp::Hw;
use crate::rdna4::fakeih::ModelIo;
use crate::rdna4::gfxih::Held;
use crate::rdna4::gfxoff::Due;
use crate::rdna4::stage::Session;
use rdna4_core::hub41::Kind;
use rdna4_core::smu14::msg;

#[test]
fn a_refused_allow_ends_gfxoff_for_the_boot_and_leaves_the_block_awake() {
    let (_, g, mut m) = gfxoff();
    let regs = m.regs.clone();
    m.pmfw.answer_with = Some((msg::ALLOW_GFXOFF, 0xFF));
    let t = m.now_us() + crate::gfxoff::DELAY_US;
    assert_eq!(g.allow_locked(&mut m, &regs, t), Due::Idle);
    assert!(g.off() && !g.asleep() && g.report().failures == 1 && g.report().allows == 0, "{}", g.describe());
    assert!(!m.late.allowed && g.describe().contains("AllowGfxOff"), "{}", g.describe());
    // No second Allow in this boot, and a hold needs no Disallow.
    m.pmfw.answer_with = None;
    let sent = m.messages.len();
    assert_eq!(g.due(t + 10 * crate::gfxoff::DELAY_US), Due::Idle);
    assert_eq!(g.allow_locked(&mut m, &regs, t + 10 * crate::gfxoff::DELAY_US), Due::Idle);
    assert!(g.hold_locked(&mut m, &regs) && m.messages.len() == sent);
    g.release(m.now_us());
}

#[test]
fn an_unanswered_allow_counts_as_asleep_and_ends_gfxoff_for_the_boot() {
    let (_, g, mut m) = gfxoff();
    let regs = m.regs.clone();
    m.smu_silent_on = Some(msg::ALLOW_GFXOFF);
    let t = m.now_us() + crate::gfxoff::DELAY_US;
    assert_eq!(g.allow_locked(&mut m, &regs, t), Due::Idle);
    assert!(g.off() && g.asleep() && g.report().failures == 1, "{}", g.describe());
    assert!(g.describe().contains("perhaps asleep"), "{}", g.describe());
    // It may still take effect: a hold tries the Disallow; the mailbox still waits for the Allow's answer, so the
    // Disallow does not go out and the block stays unread.
    m.smu_silent_on = None;
    assert!(!g.hold_locked(&mut m, &regs));
    g.release(m.now_us());
    assert!(g.report().failures == 2 && g.asleep(), "{}", g.describe());
    assert_eq!(g.due(m.now_us() + 10 * crate::gfxoff::DELAY_US), Due::Idle);
}

/// The model after the late stage with GFXOFF allowed and one fault of GFXHUB in its IH: (session, model, the
/// GFXOFF, the fault's status).
fn faulted() -> (Session, crate::rdna4::fakemodel::Model, std::sync::Arc<crate::rdna4::gfxoff::GfxOff>, u32) {
    let (_, mut s, mut m, _) = super::rdna4late::late();
    let g = s.late.gfxoff();
    allow(&g, &mut m);
    let status = 0x0000_0101;
    m.raise_fault(Kind::Gc, 0x1000, status, false).unwrap();
    (s, m, g, status)
}

#[test]
fn a_gfxhub_fault_takes_gfxoff_back_before_its_status_is_read() {
    let (mut s, mut m, g, status) = faulted();
    let regs = m.regs.clone();
    let ih = s.nb.ih.as_mut().unwrap();
    let (sys, reader) = (ih.place.sys, &mut ih.reader);
    reader.process(&mut Held::new(&mut ModelIo { m: &mut m, sys }, Some(&g), &regs));
    let f = reader.faults.last.unwrap();
    assert_eq!((reader.faults.count, reader.faults.unread, f.status), ([1, 0], 0, status), "{:?}", m.refused);
    assert_eq!(m.late.asleep_refused, 0, "nothing of GC was reached while allowed: {:?}", m.refused);
    assert!(m.messages.contains(&(msg::DISALLOW_GFXOFF, 0)) && !g.asleep() && g.report().disallows == 1);
    // The hold was given back: the Allow is due again after Linux's delay.
    assert_eq!(g.report().requests, 0);
    assert_eq!(g.due(m.now_us()), Due::AfterUs(crate::gfxoff::DELAY_US));
}

#[test]
fn a_reader_without_the_hold_reaches_a_powered_down_block_and_the_model_says_so() {
    let (mut s, mut m, g, _) = faulted();
    let ih = s.nb.ih.as_mut().unwrap();
    let (sys, reader) = (ih.place.sys, &mut ih.reader);
    reader.process(&mut ModelIo { m: &mut m, sys });
    assert_eq!((reader.faults.count, reader.faults.unread), ([1, 0], 1));
    assert!(m.late.asleep_refused >= 2 && g.asleep(), "the status and the clear were refused: {:?}", m.refused);
}

#[test]
fn a_fault_whose_disallow_fails_is_counted_and_gc_stays_unread() {
    let (mut s, mut m, g, _) = faulted();
    let regs = m.regs.clone();
    m.pmfw.answer_with = Some((msg::DISALLOW_GFXOFF, 0xFF));
    let ih = s.nb.ih.as_mut().unwrap();
    let (sys, reader) = (ih.place.sys, &mut ih.reader);
    reader.process(&mut Held::new(&mut ModelIo { m: &mut m, sys }, Some(&g), &regs));
    assert_eq!((reader.faults.count, reader.faults.unread), ([1, 0], 1));
    assert_eq!(m.late.asleep_refused, 0, "{:?}", m.refused);
    assert!(g.off() && g.report().requests == 0, "{}", g.describe());
}

#[test]
fn a_reload_disallow_that_fails_is_counted() {
    let (_, g, mut m) = gfxoff();
    let regs = m.regs.clone();
    allow(&g, &mut m);
    m.pmfw.answer_with = Some((msg::DISALLOW_GFXOFF, 0xFF));
    g.quiesce(&mut m, &regs);
    assert!(g.off() && g.asleep() && g.report().failures == 1 && g.report().disallows == 0, "{}", g.describe());
}
