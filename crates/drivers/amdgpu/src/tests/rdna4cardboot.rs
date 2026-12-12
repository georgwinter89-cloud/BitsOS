//! Wave 45, item RT: the RX 9070 XT's start at boot (`rdna4::cardboot`) on the fake card: the whole chain and the
//! rungs, each stage equal to Linux's, the card idle at the end and the card's stage calls given back; a warm card
//! (a secure OS that runs, with or without its ring, a spent note of the kernel before this Reload, a value that
//! does not read) refused after the one look that reads; a card left half started below the secure OS reads cold; a stage that stops ends the start cleanly, with nothing after
//! it asked and the IH and the thermal taker still on; a missing reader, a thermal alert, the bound, a busy card,
//! no stick and a failed check each end it with their own reason.

use super::messung::fake;
use crate::devs::Key;
use crate::gpucore::psp::Hw;
use crate::gpucore::trail::Access;
use crate::rdna4::cardboot::{self, Fail, Outcome, Report};
use crate::rdna4::cardbootfake::{Clock, FakeChip};
use crate::rdna4::fakefiles::{model, warm};
use crate::rdna4::fakeih::ModelIo;
use crate::rdna4::fakemodel::{Model, STAGE_STACK};
use crate::rdna4::fakethermal::Alert;
use crate::rdna4::livestage::Claim;
use crate::rdna4::messfake::Spoil;
use crate::rdna4::messung::RUN;
use crate::rdna4::nbregs::NbRegs;
use crate::rdna4::regs14::Regs14;
use crate::rdna4::stage::Stage;
use crate::hw::boot::BOUND_NS;
use rdna4_core::bootnote::BootNote;
use rdna4_core::ih7;
use std::boxed::Box;
use std::format;
use std::string::String;
use std::vec::Vec;

/// A chip on `m` whose stage calls are held under a key of this test's own (tests run side by side).
fn chip(m: Model, key: u8) -> FakeChip {
    let mut c = FakeChip::new(Box::new(fake(m)));
    c.key = Key::new(0, key, 0, 0);
    c
}

fn start(c: &mut FakeChip) -> Report {
    let deadline = BOUND_NS;
    cardboot::run(c, deadline)
}

fn calls(c: &FakeChip) -> Vec<Stage> {
    c.fake.calls.iter().map(|(s, _)| *s).collect()
}

fn failed(r: &Report) -> Fail {
    match &r.outcome {
        Outcome::Failed { fail, .. } => *fail,
        Outcome::Up(_) => panic!("the start passed: {}", r.lines.join("\n")),
    }
}

fn model_of(c: &FakeChip) -> &Model {
    c.fake.m.as_ref().expect("the model is back")
}

fn released(c: &FakeChip) -> bool {
    Claim::take(c.key).is_some()
}

/// IH_RB_CNTL of ring 0 as the card holds it now.
fn ih_cntl(c: &mut FakeChip) -> u32 {
    let att = &c.fake.att;
    let n = NbRegs::from(&att.discovery, &Regs14::from(&att.discovery).unwrap()).unwrap();
    let b = n.byte(ih7::RB_CNTL).unwrap();
    c.fake.m.as_mut().unwrap().reg_read(b).unwrap()
}

/// What a stop must leave: the IH and the thermal taker on, nothing switched off; an alert after the stop is
/// still taken by the reader.
fn taker_still_on(c: &mut FakeChip) {
    let th = &c.fake.s.nb.ih.as_ref().expect("the IH stays").reader.thermal;
    assert!(th.alert_armed && th.sensors.is_some(), "{}", th.describe());
    let cntl = ih_cntl(c);
    assert!(ih7::f::RB_ENABLE.get(cntl) == 1 && ih7::f::ENABLE_INTR.get(cntl) == 1, "IH_RB_CNTL {cntl:#x}");
    let before = c.fake.s.nb.ih.as_ref().unwrap().reader.thermal.count;
    let sys = c.fake.s.nb.ih.as_ref().unwrap().place.sys;
    let m = c.fake.m.as_mut().unwrap();
    m.raise_thermal(Alert::High).unwrap();
    c.fake.s.nb.ih.as_mut().unwrap().reader.process(&mut ModelIo { m, sys });
    let after = c.fake.s.nb.ih.as_ref().unwrap().reader.thermal.count;
    assert_eq!(after[0], before[0] + 1, "the alert after the stop was not taken");
}

#[test]
fn the_start_runs_the_whole_chain_and_the_rungs_and_leaves_the_card_idle() {
    let mut c = chip(model(), 0x90);
    let r = start(&mut c);
    assert_eq!(r.outcome, Outcome::Up(crate::rdna4::cardbootfake::KEPT), "{}", r.lines.join("\n"));
    assert_eq!(r.ran, RUN);
    let mut want = std::vec![Stage::Alive];
    want.extend(RUN);
    assert_eq!(calls(&c), want, "one look, then the 22 stages, nothing else");
    for st in RUN {
        assert!(r.lines.iter().any(|l| *l == format!("{}: PASS, equal to Linux", st.name())), "{}: {}", st.name(), r.lines.join("\n"));
    }
    let m = model_of(&c);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    assert!(m.messages.iter().all(|(msg, _)| *msg != 0x32), "SetPptLimit went out");
    assert_eq!(m.quiet(), Ok(()), "the card is not idle at the end");
    assert!(r.deepest > 0 && r.deepest <= STAGE_STACK * 3 / 2 + 8192, "{} bytes", r.deepest);
    assert!(released(&c), "the card's stage calls were not given back");
    // The chain's line, then the last step (here the fake's: the session kept for the test), then the end.
    assert!(r.lines.last().is_some_and(|l| l.starts_with("boot: the chain stands (23 stages")), "the chain's line: {:?}", r.lines.last());
    assert!(r.ups[0].starts_with("fake: the chain's session is kept") && cardboot::end_lines(&r).last().unwrap().starts_with("boot: up on renderD0;"), "{:?} {:?}", r.ups, cardboot::end_lines(&r));
    assert_eq!(c.reader_asked, 1);
    assert!(cardboot::render(&r).starts_with("boot: PASS: up on renderD0"));
}

#[test]
fn a_warm_card_is_refused_after_the_one_look_that_reads() {
    // The one rule is C2PMSG_81: a secure OS that runs, with or without its ring left from before.
    for (what, m, key) in [("a secure OS that runs", warm(), 0x91), ("a secure OS with its ring left", model().stale_ring(), 0x92)] {
        let mut c = chip(m, key);
        let r = start(&mut c);
        assert_eq!(failed(&r), Fail::Warm, "{what}");
        assert!(r.ran.is_empty() && calls(&c) == [Stage::Alive], "{what}: {:?}", calls(&c));
        assert!(model_of(&c).writes.is_empty(), "{what}: a write reached the card");
        let Outcome::Failed { why, .. } = &r.outcome else { unreachable!() };
        assert!(why.starts_with("C2PMSG_81 is 0x") && why.contains("only after a full power-off"), "{what}: {why}");
        assert!(released(&c), "{what}");
    }
    assert_eq!(cardboot::console_line(Fail::Warm), cardboot::WARM_LINE);
}

#[test]
fn a_spent_note_of_the_kernel_before_the_reload_is_refused_before_any_write() {
    let mut c = chip(model(), 0x93);
    c.fake.s.boot_before = Some(BootNote { sent: 3, failed: None });
    let r = start(&mut c);
    assert_eq!(failed(&r), Fail::Warm);
    assert!(calls(&c) == [Stage::Alive] && model_of(&c).writes.is_empty(), "{:?}", calls(&c));
    // A note that says nothing went out is no reason.
    let mut c = chip(model(), 0x94);
    c.fake.s.boot_before = Some(BootNote::NOTHING);
    assert_eq!(start(&mut c).outcome, Outcome::Up(crate::rdna4::cardbootfake::KEPT));
}

#[test]
fn a_value_of_c2pmsg_81_that_does_not_read_is_refused() {
    let byte = 0x16_0144;
    assert!(cardboot::cold(&[Access::Read { byte, value: Some(0) }], byte).is_ok());
    for trail in [std::vec![Access::Read { byte, value: None }], std::vec![], std::vec![Access::Read { byte: byte + 4, value: Some(0) }]] {
        let (fail, why) = cardboot::cold(&trail, byte).unwrap_err();
        assert!(fail == Fail::Warm && why.contains("did not read"), "{trail:?}: {why}");
    }
    let (fail, _) = cardboot::cold(&[Access::Read { byte, value: Some(0x02e5_15c2) }], byte).unwrap_err();
    assert_eq!(fail, Fail::Warm);
}

#[test]
fn a_stage_that_stops_ends_the_start_there_with_the_ih_and_the_taker_still_on() {
    let mut c = chip(model(), 0x95);
    // GFXHUB's L2 control read with a bit Linux's card did not have: gchub writes another value than Linux's.
    c.fake.spoil = Some(Spoil { stage: Stage::GcHub, byte: 0x2825 * 4, nth: 1, xor: 0x10 });
    let r = start(&mut c);
    assert_eq!(failed(&r), Fail::Stage(Stage::GcHub), "{}", r.lines.join("\n"));
    assert_eq!(r.ran.last(), Some(&Stage::GcHub));
    assert_eq!(calls(&c).last(), Some(&Stage::GcHub), "a call after the stop");
    assert!(r.lines.iter().any(|l| l.contains("linuxseq") && l.contains("differs")), "{}", r.lines.join("\n"));
    assert!(cardboot::end_lines(&r).iter().any(|l| l.starts_with("boot: nothing more was written")));
    assert!(released(&c));
    taker_still_on(&mut c);
}

#[test]
fn a_stop_inside_the_rings_rungs_ends_the_start_cleanly() {
    let mut c = chip(model(), 0x96);
    let att = &c.fake.att;
    let mec = NbRegs::from(&att.discovery, &Regs14::from(&att.discovery).unwrap()).unwrap().byte(rdna4_core::gc12::CP_MEC_RS64_CNTL).unwrap();
    // MEC halted behind the driver's back: a compute queue's doorbell runs nothing and its IB test's fence never comes.
    c.before = Some((Stage::RingTest, Box::new(move |m: &mut Model| {
        let v = m.reg_read(mec).unwrap();
        assert!(m.reg_write(mec, rdna4_core::gc12cp::halt_mec(v)));
    })));
    let r = start(&mut c);
    assert_eq!(failed(&r), Fail::Stage(Stage::RingTest), "{}", r.lines.join("\n"));
    // Wave 50: `late` stands after ringtest and is not asked after its stop.
    assert_eq!(r.ran, RUN[..RUN.len() - 1], "every stage up to ringtest was asked, ringtest last");
    assert!(released(&c));
    taker_still_on(&mut c);
}

#[test]
fn no_reader_after_ih_stops_the_start_before_the_secure_processor() {
    let mut c = chip(model(), 0x97);
    c.reader = Err(String::from("the thread could not be made"));
    let r = start(&mut c);
    assert_eq!(failed(&r), Fail::Reader);
    assert_eq!(r.ran.last(), Some(&Stage::Ih));
    assert_eq!(calls(&c), [Stage::Alive, Stage::Nbif, Stage::Gmc, Stage::Ih]);
    let Outcome::Failed { why, .. } = &r.outcome else { unreachable!() };
    assert!(why.contains("the thermal taker would hear nothing") && why.contains("could not be made"), "{why}");
}

#[test]
fn a_thermal_alert_during_the_start_stops_it() {
    let mut c = chip(model(), 0x98);
    // The card reports a rising temperature just before the copy engines' rungs, whose own reader takes it.
    c.before = Some((Stage::SdmaTest, Box::new(|m: &mut Model| m.raise_thermal(Alert::High).unwrap())));
    let r = start(&mut c);
    assert_eq!(failed(&r), Fail::Thermal, "{}", r.lines.join("\n"));
    assert_eq!(r.ran.last(), Some(&Stage::SdmaTest));
}

#[test]
fn no_stage_starts_past_the_bound() {
    // From the start the clock is past the bound: the checks read, no stage runs.
    let mut c = chip(model(), 0x99);
    c.clock = Clock::Fake { now: 0, step: BOUND_NS };
    let r = start(&mut c);
    assert_eq!(failed(&r), Fail::Late);
    assert!(r.ran.is_empty() && calls(&c) == [Stage::Alive] && model_of(&c).writes.is_empty(), "{:?}", calls(&c));
    // The bound passes in the middle: the stages before it ran, none after it began.
    let mut c = chip(model(), 0x9a);
    c.clock = Clock::Fake { now: 0, step: BOUND_NS / 12 };
    let r = start(&mut c);
    assert_eq!(failed(&r), Fail::Late, "{}", r.lines.join("\n"));
    assert!(!r.ran.is_empty() && r.ran.len() < RUN.len(), "{:?}", r.ran);
    assert_eq!(calls(&c).len(), r.ran.len() + 1);
    assert!(released(&c));
}

#[test]
fn a_held_card_no_stick_or_a_failed_check_touch_nothing() {
    let mut c = chip(model(), 0x9b);
    let held = Claim::take(c.key).unwrap();
    assert_eq!(failed(&start(&mut c)), Fail::Busy);
    assert!(calls(&c).is_empty());
    drop(held);
    let mut c = chip(model(), 0x9c);
    c.stick_in = u32::MAX;
    assert_eq!(failed(&start(&mut c)), Fail::NoStick);
    assert!(calls(&c).is_empty() && c.claim.is_none());
    // The stick comes after a few looks: the start waits for it.
    let mut c = chip(model(), 0x9d);
    c.stick_in = 5;
    assert_eq!(start(&mut c).outcome, Outcome::Up(crate::rdna4::cardbootfake::KEPT));
    assert_eq!(c.stick_looks, 6);
    for (what, key) in [("treiber", 0x9e), ("anzeige", 0x9f)] {
        let mut c = chip(model(), key);
        if what == "treiber" {
            c.fake.driver = None;
        } else {
            c.fake.display = false;
        }
        let r = start(&mut c);
        assert_eq!(failed(&r), Fail::Refused, "{what}");
        let Outcome::Failed { why, .. } = &r.outcome else { unreachable!() };
        assert!(why.starts_with(&format!("preflight {what}: ")), "{why}");
        assert!(calls(&c).is_empty() && released(&c), "{what}");
    }
}

#[test]
fn a_card_left_half_started_below_the_secure_os_reads_cold_and_its_ih_is_started_again() {
    // A kernel before ran to `ih` and was not Reloaded through its hooks: C2PMSG_81 is 0, the IH ring is on.
    let mut c = chip(model().ih_left_on(), 0x8f);
    assert_eq!(ih7::f::RB_ENABLE.get(ih_cntl(&mut c)), 1);
    let r = start(&mut c);
    // Linux's ih init switches both rings off before it programs them (ih_v7_0_irq_init, `toggle(false)` first),
    // so the stage writes Linux's values over what was left.
    assert_eq!(r.outcome, Outcome::Up(crate::rdna4::cardbootfake::KEPT), "{}", r.lines.join("\n"));
    assert!(r.lines.iter().any(|l| l.starts_with("preflight cold: ok")));
    assert_eq!(model_of(&c).quiet(), Ok(()));
    // A bit left that Linux's writes do not clear: the stage writes another value than Linux's and stops there.
    let mut c = chip(model().ih_left_on(), 0x8b);
    let att = &c.fake.att;
    let ring1 = NbRegs::from(&att.discovery, &Regs14::from(&att.discovery).unwrap()).unwrap().byte(ih7::RB_CNTL_RING1).unwrap();
    c.fake.spoil = Some(Spoil { stage: Stage::Ih, byte: ring1, nth: 1, xor: 0x2_0000 });
    let r = start(&mut c);
    assert_eq!(failed(&r), Fail::Stage(Stage::Ih), "{}", r.lines.join("\n"));
    assert!(r.lines.iter().any(|l| l.contains("linuxseq ih: differs")), "{}", r.lines.join("\n"));
}

#[test]
fn the_boots_answer_says_how_the_start_went_its_hooks_and_the_hang() {
    use crate::rdna4::cardboot::Boots;
    use crate::rdna4::hang::{ANSWER_LINE, Hang};
    use crate::rdna4::ihhooks::{Hooks, IvHook};
    static BOOTS: Boots = Boots::new("test.boots");
    struct Fences;
    impl IvHook for Fences {
        fn name(&self) -> &'static str {
            "fences"
        }
        fn take(&self, _: &rdna4_core::ih7::Iv, _: Option<&rdna4_core::fault12::Fault>) {}
    }
    let key = Key::new(0, 0x8e, 0, 0);
    let none = Hooks::default();
    assert!(BOOTS.answer(key, &none, None).starts_with("boot: the card's start did not run in this boot"));
    BOOTS.begin(key).unwrap();
    assert_eq!(BOOTS.begin(key).unwrap_err(), "the card's start ran in this boot already");
    assert!(BOOTS.answer(key, &none, None).starts_with("boot: the card's start is running"));
    let mut c = chip(model(), 0x8e);
    BOOTS.end(key, start(&mut c));
    let hang = Hang::new();
    let a = BOOTS.answer(key, &none, Some(&hang));
    assert!(a.starts_with("boot: PASS: up on renderD0") && a.contains("boot: no IH hooks registered") && !a.contains(ANSWER_LINE), "{a}");
    assert!(BOOTS.begin(key).is_err(), "a second start after the first ended");
    let mut hooks = Hooks::default();
    hooks.add(0x14, 0xb5, std::sync::Arc::new(Fences));
    assert!(hang.lost(0, "a job did not end"));
    let a = BOOTS.answer(key, &hooks, Some(&hang));
    assert!(a.contains("boot: IH hooks: fences (client 0x14, source 0xb5)"), "{a}");
    assert!(a.ends_with(&format!("{ANSWER_LINE}\n")), "{a}");
    // A failed start: its first line says FAIL and the stage.
    let other = Key::new(0, 0x8d, 0, 0);
    BOOTS.begin(other).unwrap();
    let mut c = chip(warm(), 0x8d);
    BOOTS.end(other, start(&mut c));
    assert!(BOOTS.answer(other, &none, None).starts_with("boot: FAIL at warm: C2PMSG_81 is 0x"));
    // A start whose thread never came is forgotten: it may begin again.
    let third = Key::new(0, 0x8c, 0, 0);
    BOOTS.begin(third).unwrap();
    BOOTS.forget(third);
    assert!(BOOTS.begin(third).is_ok());
}
