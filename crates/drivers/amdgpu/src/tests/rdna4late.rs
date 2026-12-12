//! Wave 50 (PM): the stage `late` on the fake card against the trace's section late, GFXOFF's count and messages
//! under the model's rule that no GC register is reached while it is allowed (`fakelate`), the power messages'
//! gate, and the journal's words for the idle power.

use super::rdna4cp::n_of;
use super::rdna4fix::*;
use super::rdna4jobs::ready;
use crate::gpucore::psp::Hw;
use crate::rdna4::chainseq::{self, Chosen, Said};
use crate::rdna4::fakemodel::Model;
use crate::rdna4::gfxoff::{Due, GfxOff};
use crate::rdna4::stage::{Done, Session, Stage};
use crate::rdna4::thermalhw::{self, Sent};
use crate::rdna4::{lateseq, livepm};
use rdna4_core::thmgate::Power;
use rdna4_core::{cg12, gc12ring, hub41, smu14};
use std::sync::Arc;

/// The chain, the rungs, then `late`: it must pass, equal to Linux's unit.
pub(super) fn late() -> (Rig, Session, Model, Done) {
    let (rig, mut s, m) = ready();
    let (d, m) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(d.pass && d.refused.is_empty() && m.refused.is_empty(), "{}: {:?} {:?}", d.line, d.lines, m.refused);
    (rig, s, m, d)
}

pub(super) fn byte(rig: &Rig, r: rdna4_core::regmap::Reg) -> u32 {
    n_of(rig).byte(r).unwrap()
}

#[test]
fn the_late_stage_equals_linuxs_section_line_for_line() {
    let (rig, s, m, d) = late();
    let v = d.seq.as_ref().unwrap();
    assert_eq!((v.section, v.said, v.answers), ("late", Said::Equal, 0), "{}", v.line);
    assert!(v.line.contains("init.txt 9823-9893 and 9908-9950, line for line"), "{}", v.line);
    // Linux's unit: 71 lines (9823-9893) and 41 (9908-9950: ATHUB_MISC_CNTL's two reads are one line, RLC_SAFE_MODE's
    // two reads one wait).
    assert_eq!(lateseq::unit().unwrap().len(), 112);
    assert!(m.late.cg_done && m.late.pg_done && !m.late.allowed);
    assert_eq!(s.late.override_now, Some(0x40), "the override after Linux's five changes");
    let late = |r| m.late_peek(byte(&rig, r));
    assert_eq!((late(cg12::HDP_MEM_POWER_CTRL), late(cg12::HDP_CLK_CNTL), late(cg12::LSDMA_MEM_POWER_CTRL), late(cg12::RLC_CGCG_CGLS_CTRL)), (Some(0x9F59_9F59), Some(0xF), Some(1), Some(0x363F)));
    assert_eq!(m.cp.val(&n_of(&rig), gc12ring::CP_INT_CNTL_RING0), 0x85FC_0000, "the GUI-idle interrupts on");
    // The self-ring aperture names the card's own doorbell BAR.
    let bar2 = rig.facts.bar2.unwrap().phys;
    let wrote = |r| m.writes.iter().rev().find(|(b, _)| *b == byte(&rig, r)).map(|w| w.1);
    assert_eq!((wrote(cg12::SELFRING_BASE_LOW), wrote(cg12::SELFRING_BASE_HIGH), wrote(cg12::SELFRING_CNTL)), (Some(bar2 as u32), Some((bar2 >> 32) as u32), Some(3)));
    // GFXOFF's request of the boot is dropped: the Allow is due 100 ms later.
    let g = s.late.gfxoff_if_made().unwrap();
    assert_eq!((g.report().requests, g.report().gated), (0, true));
    assert!(s.summary().contains("late init done (clock gating on, RLC_CGTT_MGCG_OVERRIDE 0x40)"), "{}", s.summary());
}

#[test]
fn late_runs_once_and_only_after_ringtest() {
    let rig = Rig::new();
    let mut s = Session::default();
    let (_, m) = rig.pass(&mut s, model(), &mut Stick::full(), &Stage::CHAIN);
    let (d, m) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(!d.pass && d.line.contains("zuerst die Befehlsringe erproben") && d.trail.is_empty(), "{}", d.line);
    assert!(!s.late.tried && m.refused.is_empty());
    let (_, m) = rig.pass(&mut s, m, &mut Stick::full(), &[Stage::SdmaTest, Stage::RingTest]);
    let (d, m) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(d.pass, "{:?}", d.lines);
    let (again, _) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(!again.pass && again.line.contains("schon eingeschaltet") && again.trail.is_empty(), "{}", again.line);
}

#[test]
fn a_card_that_answers_otherwise_gets_linuxs_change_of_its_own_answer() {
    let (rig, mut s, mut m) = ready();
    // ATHUB's gating off where Linux's card had it on: Linux's two read-modify-writes then write it, one bit each.
    let athub = byte(&rig, cg12::ATHUB_MISC_CNTL);
    m.late_poke(athub, 0x5383_1508);
    let (d, m) = rig.run(&mut s, Stage::Late, m, &mut Stick::full());
    assert!(d.pass && m.refused.is_empty(), "{:?} {:?}", d.lines, m.refused);
    let writes: std::vec::Vec<u32> = m.writes.iter().filter(|(b, _)| *b == athub).map(|w| w.1).collect();
    assert_eq!(writes, [0x5383_1548, 0x5383_15C8]);
    let v = d.seq.unwrap();
    assert_eq!(v.said, Said::Differs, "a write Linux's card did not need is no line of the trace: {}", v.line);
    assert!(v.line.contains("ATHUB_MISC_CNTL"), "{}", v.line);
}

#[test]
fn the_self_ring_base_is_the_cards_own_doorbell_bar_and_no_other() {
    let (rig, _, _, d) = late();
    let regs = m_regs();
    let bar2 = rig.facts.bar2.unwrap();
    let judge = |at: Option<(u64, u64)>| chainseq::judge(&mut chainseq::Seen::new(), Stage::Late, true, &d.trail, 0, &regs, 0, Chosen { doorbells: at, ..Chosen::default() }).unwrap();
    assert_eq!(judge(Some((bar2.phys, bar2.bytes))).said, Said::Equal);
    let other = judge(Some((bar2.phys + bar2.bytes, bar2.bytes)));
    assert!(other.said == Said::Differs && other.line.contains("BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_BASE"), "{}", other.line);
    let none = judge(None);
    assert!(none.said == Said::Differs && none.line.contains("doorbell BAR is not known"), "{}", none.line);
}

fn m_regs() -> crate::rdna4::regs14::Regs14 {
    model().regs
}

/// GFXOFF after the late stage, on the model: (the session's GFXOFF, the model, its registers).
pub(super) fn gfxoff() -> (Rig, Arc<GfxOff>, Model) {
    let (rig, mut s, m, _) = late();
    (rig, s.late.gfxoff(), m)
}

pub(super) fn allow(g: &GfxOff, m: &mut Model) {
    let regs = m.regs.clone();
    let t = m.now_us() + crate::gfxoff::DELAY_US;
    assert_eq!(g.allow_locked(m, &regs, t), Due::Idle);
    assert!(m.late.allowed && g.asleep(), "{:?} {:?}", m.messages.last(), m.refused);
}

#[test]
fn gfxoff_is_allowed_100_ms_after_the_gate_and_never_with_a_hold() {
    let (_, g, mut m) = gfxoff();
    let regs = m.regs.clone();
    let t = m.now_us();
    assert_eq!((g.due(t), g.due(t + 99_999), g.due(t + 100_000)), (Due::AfterUs(100_000), Due::AfterUs(1), Due::Now));
    // A hold before the Allow sends nothing (nothing to take back) and keeps it from going out.
    let sent = m.messages.len();
    assert!(g.hold_locked(&mut m, &regs));
    assert_eq!((m.messages.len(), g.due(t + 200_000)), (sent, Due::Idle));
    assert_eq!(g.allow_locked(&mut m, &regs, t + 200_000), Due::Idle);
    assert!(!m.late.allowed && m.messages.len() == sent, "no Allow while held");
    g.release(t + 300_000);
    assert_eq!((g.due(t + 300_000), g.due(t + 400_000)), (Due::AfterUs(100_000), Due::Now), "the delay starts at the release");
    assert_eq!(g.allow_locked(&mut m, &regs, t + 400_000), Due::Idle);
    assert_eq!(m.messages.last(), Some(&(smu14::msg::ALLOW_GFXOFF, 0)));
    assert!(m.late.allowed && g.asleep() && g.report().allows == 1);
    assert_eq!(g.due(t + 900_000), Due::Idle, "asleep: no second Allow");
}

#[test]
fn no_gc_register_is_reached_while_gfxoff_is_allowed_but_under_a_hold() {
    let (rig, g, mut m) = gfxoff();
    let regs = m.regs.clone();
    allow(&g, &mut m);
    let grbm = byte(&rig, gc12ring::GRBM_STATUS);
    // The model's rule: a GC register while allowed answers nothing, and is counted; GFXHUB's fault registers and
    // the copy engines' are GC's too (Linux holds GFXOFF off around SDMA's register dump, sdma_v7_0.c:1640-1649).
    assert_eq!(m.reg_read(grbm), None);
    assert_eq!(m.late.asleep_refused, 1);
    for r in [hub41::GC.fault_status, hub41::GC.fault_cntl, rdna4_core::sdma7::CNTL, cg12::SDMA1_CNTL] {
        assert_eq!(m.reg_read(byte(&rig, r)), None, "{}", r.name);
    }
    assert!(!m.reg_write(byte(&rig, cg12::SDMA1_CNTL), 0), "a write while allowed");
    assert_eq!(m.late.asleep_refused, 6);
    // MMHUB's fault status is no GC register.
    assert!(m.reg_read(byte(&rig, hub41::MM.fault_status)).is_some());
    // A hold sends DisallowGfxOff first, reads, and gives the hold back: the Allow is due again 100 ms later.
    assert!(g.hold_locked(&mut m, &regs));
    assert!(m.reg_read(grbm).is_some());
    g.release(m.now_us());
    assert_eq!(m.messages.last(), Some(&(smu14::msg::DISALLOW_GFXOFF, 0)));
    assert!(!m.late.allowed && !g.asleep() && g.report().disallows == 1 && m.late.asleep_refused == 6);
    let t = m.now_us();
    assert_eq!(g.due(t), Due::AfterUs(100_000));
    assert_eq!(g.allow_locked(&mut m, &regs, t + 100_000), Due::Idle);
    assert!(m.late.allowed && g.report().allows == 2);
    assert!(m.refused.iter().all(|r| r.contains("while GFXOFF is allowed")), "{:?}", m.refused);
}

#[test]
fn a_failed_disallow_leaves_gc_unread_and_gfxoff_off_for_the_boot() {
    let (rig, g, mut m) = gfxoff();
    let regs = m.regs.clone();
    allow(&g, &mut m);
    m.pmfw.answer_with = Some((smu14::msg::DISALLOW_GFXOFF, 0xFF));
    let grbm = byte(&rig, gc12ring::GRBM_STATUS);
    assert!(!g.hold_locked(&mut m, &regs), "the hold says the block may be asleep");
    g.release(m.now_us());
    assert!(g.off() && g.report().failures == 1, "{}", g.describe());
    assert_eq!(m.late.asleep_refused, 0, "nothing of GC was reached");
    // The block counts as asleep: a stage's hold refuses, and no Allow goes out any more.
    assert!(g.asleep() && !g.hold_locked(&mut m, &regs));
    g.release(m.now_us());
    m.pmfw.answer_with = None;
    assert_eq!(g.due(m.now_us() + 10 * crate::gfxoff::DELAY_US), Due::Idle);
    assert!(m.reg_read(grbm).is_none() && g.describe().contains("off for this boot"), "{}", g.describe());
}

#[test]
fn a_reload_takes_gfxoff_back_before_anything_else() {
    let (_, g, mut m) = gfxoff();
    let regs = m.regs.clone();
    allow(&g, &mut m);
    g.quiesce(&mut m, &regs);
    assert_eq!(m.messages.last(), Some(&(smu14::msg::DISALLOW_GFXOFF, 0)));
    assert!(!m.late.allowed && !g.asleep());
    // Not allowed: the hook sends nothing.
    let n = m.messages.len();
    g.quiesce(&mut m, &regs);
    assert_eq!(m.messages.len(), n);
}

#[test]
fn the_power_messages_pass_only_as_linux_sends_them_and_the_never_list_stays_shut() {
    let (_, _, mut m) = gfxoff();
    let regs = m.regs.clone();
    // DisallowGfxOff before any Allow: the model refuses, the answer says so.
    assert_eq!(thermalhw::send_power(&mut m, &regs, Power::DisallowGfxOff), Sent::NotSent);
    assert!(m.refused.last().is_some_and(|r| r.contains("DisallowGfxOff while not allowed")), "{:?}", m.refused);
    // Over the whole boot and these messages, no limit, frequency or voltage message went out (Linux's AUTO level
    // sends none on this card either; SetPptLimit and the rest are on the never list).
    let never: std::vec::Vec<u16> = rdna4_core::refuse::SMU_NEVER.iter().map(|x| x.0).collect();
    assert!(m.messages.iter().all(|(msg, _)| !never.contains(msg) && !(0x19..=0x1C).contains(msg) && *msg != 0x0A && *msg != 0x0B), "{:?}", m.messages);
}

#[test]
fn the_idle_event_says_power_clocks_temperatures_gfxoff_and_gating() {
    use crate::rdna4::fakethermal::IDLE;
    let m = rdna4_core::metrics14::Metrics { temps: rdna4_core::metrics14::Temps { edge: 38, hotspot: 41, mem: 50, ..IDLE.temps }, board_power: 31, throttle: 1 << 14 | 1, fan_rpm: 0, pcie_rate: 4, pcie_width: 16, ..IDLE };
    let g = GfxOff::new();
    let r = crate::rdna4::gfxoff::Report { asleep: true, gated: true, allows: 3, disallows: 2, ..g.report() };
    let t = livepm::idle_text(&m, &r, Some(0x40), [1200, 0], &crate::rdna4::dalstate::State::new());
    for want in ["power 26 W (board 31 W)", "gfx 69 MHz at 5 % busy", "memory 456 MHz at 3 % busy", "edge 38 C, hotspot 41 C, memory 50 C", "throttling TEMP_EDGE,PPT0", "pcie gen 4 x16", "gfxoff allowed (allow 3, disallow 2, failed 0, requests 1)", "clock gating on (RLC_CGTT_MGCG_OVERRIDE 0x40)", "page faults since the boot: gfxhub 1200, mmhub 0"] {
        assert!(t.contains(want), "{want}: {t}");
    }
    assert!(livepm::idle_text(&m, &g.report(), None, [0, 0], &crate::rdna4::dalstate::State::new()).contains("gfxoff not gated yet") && livepm::throttlers(0) == "none");
    assert_eq!(r.state(), "allowed");
    assert!(g.describe().starts_with("gfxoff: not gated yet"), "{}", g.describe());
    // The series in the gauges' units (klogd's sampler shows mW, kHz, millidegrees, hundredths of a percent).
    livepm::put(&m, true);
    let got: std::collections::BTreeMap<&str, u64> = klog::metrics::gauges().filter(|g| g.0.starts_with("gpu.rdna4.")).map(|g| (g.0, g.2)).collect();
    for (name, v) in [("gpu.rdna4.power", 26_000), ("gpu.rdna4.board_power", 31_000), ("gpu.rdna4.gfxclk", 69_000), ("gpu.rdna4.memclk", 456_000), ("gpu.rdna4.gfx_busy", 500), ("gpu.rdna4.temp.hotspot", 41_000), ("gpu.rdna4.throttle", 1 << 14 | 1), ("gpu.rdna4.gfxoff", 1)] {
        assert_eq!(got.get(name), Some(&v), "{name}: {got:?}");
    }
    livepm::clear();
    assert!(klog::metrics::gauges().all(|g| !g.0.starts_with("gpu.rdna4.")), "the series stop with the card");
}
