//! Wave 47 (RD): the first desktop round's pieces on the fake card. The views over the fake start (`cardboot::run`
//! on `FakeChip`) name only rows of plan/spec/gpu-rdna4.md section 7, and the start's protocol is the
//! measurement's form with the display after exactly `pmfw` and `dmub`; a start that stops or is
//! refused still words its protocol. The test picture on the fake pair lands in scanout B, reads back as the
//! pattern, and the console's picture comes back on A0 bit for bit with the lock never left set; a flip that never
//! lands still orders the way back. The copy-engine check refuses every register but its own before reading
//! anything, judges the three outcomes, and writes only in outcome (c), only the old value back. The round
//! evaluator's fixture (host/tests/gx/fixtures/gpu-runde-fake.txt) is what these pieces write.

use super::messung::fake;
use crate::devs::Key;
use crate::rdna4::bootrec::BETWEEN;
use crate::rdna4::cardboot::{self, Boots, Fail, Outcome, Report};
use crate::rdna4::cardboot::Chip;
use crate::rdna4::cardbootfake::FakeChip;
use crate::rdna4::cardpicture::{self, Shown};
use crate::rdna4::copycheck::{self, Ended, Outcome as Check, Probe, TARGET, Target};
use crate::rdna4::fakefiles::{model, warm};
use crate::rdna4::fakeflippair::{self as fp, Pair, W};
use crate::rdna4::fakemodel::Model;
use crate::rdna4::ihhooks::HOOKS;
use crate::rdna4::messung::RUN;
use crate::rdna4::roundlive;
use crate::rdna4::roundview::{self, RoundFacts, VIEWS};
use std::boxed::Box;
use std::format;
use std::string::String;
use std::vec::Vec;

fn spec_keys() -> Vec<String> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../plan/spec/gpu-rdna4.md");
    let text = std::fs::read_to_string(&path).expect("the spec");
    let at = text.find("\n## 7.").expect("section 7");
    text[at..].lines().filter_map(|l| l.strip_prefix("| `")?.split_once('`').map(|(k, _)| String::from(k))).collect()
}

fn chip(m: Model, key: u8) -> FakeChip {
    let mut c = FakeChip::new(Box::new(fake(m)));
    c.key = Key::new(0, key, 0, 0);
    c
}

fn pair() -> Pair {
    fp::pair(|_, _| {}).expect("the pair")
}

/// The fake's reads for the views (the fake pair's flip state, the fake display's look now, the taker's line),
/// each counted when asked.
struct FakeReads {
    pair: Pair,
    look: Vec<String>,
    asked: std::cell::Cell<u32>,
}

impl FakeReads {
    fn ask(&self) {
        self.asked.set(self.asked.get() + 1);
    }
}

impl roundlive::Reads for FakeReads {
    fn thermal(&self) -> Result<Vec<String>, String> {
        self.ask();
        Ok(std::vec![String::from("thermal: the fake's taker")])
    }
    fn flip_state(&self) -> Result<Vec<String>, String> {
        self.ask();
        Ok(cardpicture::state_lines(&self.pair.s))
    }
    fn display_now(&self) -> Result<Vec<String>, String> {
        self.ask();
        Ok(self.look.clone())
    }
}

/// The facts the views get on the fake, through the card's own assembly (`roundlive::assemble`): the start's report
/// through a `Boots` of the test's own, the fake's reads; no node (the fake start makes none). With the reads, to
/// count what was asked.
fn facts_hung(c: &mut FakeChip, r: Report, hung: bool) -> (RoundFacts, FakeReads) {
    let boots = Boots::new("amdgpu.rdna4.boot.test");
    boots.begin(c.key).expect("begin");
    boots.end(c.key, r.clone());
    let answer = boots.answer(c.key, &HOOKS.of(c.key), None);
    let reads = FakeReads { pair: pair(), look: c.look(), asked: std::cell::Cell::new(0) };
    let kept = roundlive::Kept { card: String::from("card0"), boot: Some(r), answer, hung, holder: "no flip engine holds gopfb's slot" };
    (roundlive::assemble(kept, None, &reads), reads)
}

fn facts(c: &mut FakeChip, r: Report) -> RoundFacts {
    facts_hung(c, r, false).0
}

fn started(key: u8) -> (FakeChip, Report) {
    let mut c = chip(model(), key);
    let r = cardboot::run(&mut c, crate::hw::boot::BOUND_NS);
    assert_eq!(r.outcome, Outcome::Up(crate::rdna4::cardbootfake::KEPT), "{}", r.lines.join("\n"));
    (c, r)
}

fn view(f: &RoundFacts, name: &str) -> String {
    roundview::answer(f, name, None).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn every_view_names_rows_of_section_7_only() {
    let keys = spec_keys();
    let (mut c, r) = started(0xA0);
    let f = facts(&mut c, r);
    for v in &VIEWS {
        let text = view(&f, v.name);
        assert!(text.starts_with(&format!("round {} on card0: ", v.name)), "{text}");
        let rows = text.lines().nth(1).and_then(|l| l.strip_prefix("rows: ")).expect("the rows line");
        for k in rows.split(' ').filter(|k| *k != "-") {
            assert!(keys.iter().any(|x| x == k), "view {}: {k} is no row of section 7", v.name);
        }
    }
    assert!(roundview::answer(&f, "everything", None).is_err_and(|e| e.contains("one of start, protocol")));
}

#[test]
fn the_start_view_says_the_outcome_the_bound_and_each_stage() {
    let (mut c, r) = started(0xA1);
    let f = facts(&mut c, r);
    let s = view(&f, "start");
    assert!(s.contains("\nstart: up on renderD0, 23 stages asked, ") && s.contains(" of the 30000 ms bound, deepest stage "), "{s}");
    assert!(s.contains("\nanswer: boot: PASS: up on renderD0 after "), "{s}");
    for st in RUN {
        assert!(s.contains(&format!("\nanswer: {}: PASS, equal to Linux\n", st.name())), "{}: {s}", st.name());
    }
    assert!(s.contains("\nstart: the card hung since: no\n"));
}

#[test]
fn the_protocol_is_the_measurements_form_with_the_display_after_pmfw_and_dmub() {
    let (mut c, r) = started(0xA2);
    let f = facts(&mut c, r);
    let p = view(&f, "protocol");
    let starts: Vec<&str> = p.lines().filter_map(|l| l.strip_prefix("START ")).map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(starts, RUN.iter().map(|s| s.name()).collect::<Vec<_>>());
    assert_eq!(p.lines().filter(|l| l.starts_with("WEITER ") && l.ends_with(" gleich wie Linux")).count(), 23, "{p}");
    for key in ["KOPF format=1", "KOPF stufen=nbif,gmc,", "ZEIT gmc us=", "VERGLEICH gmc section=mmhub said=equal answers=0", "SPURINFO gmc accesses=", "THERMO pmfw urteil ok ", "ENDE nach=late "] {
        assert!(p.contains(key), "{key}");
    }
    let after: Vec<&str> = p.lines().filter(|l| l.starts_with("BLICK display nach=") && l.ends_with(" writes=0 us=0")).map(|l| &l[19..l.len() - 14]).collect();
    let mut want = std::vec!["vorher"];
    want.extend(BETWEEN.iter().map(|s| s.name()));
    want.push("ende");
    assert_eq!(after, want, "the looks: before, after each stage of BETWEEN, after the last");
    assert_eq!(BETWEEN.map(|s| s.name()), ["pmfw", "dmub"], "only after the stages whose state Linux's trace reads the display in");
    assert!(p.lines().any(|l| l.starts_with("BLICK display nach=dmub dmub: ")), "the look after dmub names the DMUB");
    let one = roundview::answer(&f, "protocol", Some("gmc")).unwrap();
    assert_eq!(one.matches("\nSTART ").count(), 1);
    assert!(one.contains("START gmc nr=2 ") && !one.contains("ENDE "), "one stage with its head");
    assert!(roundview::answer(&f, "protocol", Some("nope")).is_err());
}

#[test]
fn a_start_that_stops_or_is_refused_still_words_its_protocol() {
    let mut c = chip(model(), 0xA3);
    c.reader = Err(String::from("not started"));
    let r = cardboot::run(&mut c, crate::hw::boot::BOUND_NS);
    assert!(matches!(r.outcome, Outcome::Failed { fail: Fail::Reader, .. }));
    let f = facts(&mut c, r);
    let p = view(&f, "protocol");
    assert!(p.contains("\nSTOPP ih kein Faden liest die Meldungen der Karte | ih passed, but no thread reads"), "{p}");
    assert!(p.contains("\nENDE nach=ih t_ms=") && p.contains(" angehalten bei reader: "), "{p}");
    assert!(view(&f, "start").contains("\nstart: stopped at reader, 3 stages asked"));
    let mut c = chip(warm(), 0xA4);
    let r = cardboot::run(&mut c, crate::hw::boot::BOUND_NS);
    let f = facts(&mut c, r);
    let p = view(&f, "protocol");
    assert!(!p.contains("\nSTART ") && p.contains("\nENDE nach=vorpruefung ") && p.contains(" angehalten bei warm: C2PMSG_81 is 0x"), "{p}");
    let d = view(&f, "display");
    assert!(!d.contains("look after"), "a refused start looked after nothing: {d}");
}

#[test]
fn the_dmub_and_thermal_views_take_their_lines_from_the_start() {
    let (mut c, r) = started(0xA5);
    let f = facts(&mut c, r);
    let d = view(&f, "dmub");
    assert!(d.contains("\ndmub stage: dmub: SCRATCH0 0x00000083 after "), "{d}");
    assert!(d.contains("\nlook before: dmub: ") && d.contains("\nlook after: dmub: "), "{d}");
    let t = view(&f, "thermal");
    assert!(t.contains("\nstart: THERMO pmfw urteil ok ") && t.contains("\nthermal now: thermal: the fake's taker"), "{t}");
}

#[test]
fn a_hung_card_is_not_read_by_the_views() {
    let (mut c, r) = started(0xA7);
    let (_, fine) = facts_hung(&mut c, r.clone(), false);
    assert_eq!(fine.asked.get(), 3, "a card that did not hang: the taker, the flip pair and the display are each read once");
    let (h, reads) = facts_hung(&mut c, r, true);
    assert_eq!(reads.asked.get(), 0, "the assembly read a hung card");
    assert!(view(&h, "thermal").contains("\nthermal now: not read: the card hung: none of its registers is read or written any more"), "{}", view(&h, "thermal"));
    let d = view(&h, "display");
    assert!(d.contains("\nlook now: not read: the card hung: ") && d.contains("\nlook before: ") && d.contains("\nlook after dmub: "), "the start's looks stay, the one now is not taken: {d}");
    assert!(!d.lines().any(|l| l.starts_with("look now: ") && !l.starts_with("look now: not read: ")), "{d}");
    assert!(view(&h, "flip").contains("\nflip: none: the card hung: "), "{}", view(&h, "flip"));
    assert!(view(&h, "start").contains("\nstart: the card hung since: yes\n"));
}

fn base() -> Vec<u32> {
    (0..W * fp::H).map(|i| 0x0010_2030 + i).collect()
}

/// The picture on the pair; whether every lit HUBP scanned scanout B while Georg looks.
fn show(p: &Pair) -> (Shown, bool) {
    let pat = cardpicture::pattern(W, fp::H).unwrap();
    let held = std::cell::Cell::new(None);
    let r = cardpicture::show(&p.s, &base(), &pat, &|| held.set(Some(p.shows(p.a1))), &|| Some(()));
    (r, held.get().expect("the hold came"))
}

#[test]
fn the_test_picture_lands_in_scanout_b_and_the_console_comes_back_on_a0() {
    let p = pair();
    let (r, on_b) = show(&p);
    assert!(on_b && r.landed && r.back && r.failed == 0, "{:?}", r.lines);
    assert!(p.shows(crate::rdna4::fakemodel::MC_BASE), "A0 shown at the end");
    assert_eq!((p.e.triggers(), p.s.regs().refused(), p.e.refused().len(), p.e.locked()), (2, 0, 0, false));
    assert_eq!((p.s.state().ordered, p.s.state().landed, p.s.state().late), (2, 2, 0));
    let mut a0 = std::vec![0u32; (W * fp::H) as usize];
    assert!(p.s.read_window(0, (0, 0, W, fp::H), &mut a0) && a0 == base(), "the console's picture on A0 bit for bit");
    let mut b = std::vec![0u32; (W * fp::H) as usize];
    assert!(p.s.read_window(1, (0, 0, W, fp::H), &mut b));
    assert!(b == cardpicture::pattern(W, fp::H).unwrap(), "scanout B holds the whole pattern");
    let t = r.text(8);
    assert!(t.contains("scanout B read back at 5 of 5 points equal to the pattern") && t.ends_with("row round-picture: the pattern was shown from scanout B for 8 s, the console's picture back from A0, 0 steps failed; Georg says what he saw\n"), "{t}");
}

#[test]
fn the_pattern_has_its_corners_frame_and_bars() {
    let (w, h) = (2560, 1440);
    assert_eq!([cardpicture::pixel(10, 10, w, h), cardpicture::pixel(w - 10, 10, w, h), cardpicture::pixel(10, h - 10, w, h), cardpicture::pixel(w - 10, h - 10, w, h)], cardpicture::CORNERS);
    assert!([(0, 700), (w - 1, 700), (1200, 0), (1200, h - 1), (1280, 720)].iter().all(|(x, y)| cardpicture::pixel(*x, *y, w, h) == cardpicture::WHITE));
    assert_eq!(cardpicture::pixel(200, 1000, w, h), cardpicture::BARS[0]);
    assert_eq!(cardpicture::pixel(2400, 300, w, h), cardpicture::BARS[7]);
}

#[test]
fn a_flip_that_never_lands_still_orders_the_way_back() {
    let p = pair();
    p.e.set_stuck(true);
    let (r, on_b) = show(&p);
    assert!(!on_b && !r.landed && r.failed > 0, "{:?}", r.lines);
    assert!(r.lines.iter().any(|l| l.contains("the flip to scanout B (order 1) did not land (Late)")), "{:?}", r.lines);
    assert!(r.lines.iter().any(|l| l.contains("the flip back to A0 (order 2) did not land")), "the way back was ordered: {:?}", r.lines);
    assert!(!p.e.locked(), "the lock is not left set");
    p.e.set_stuck(false);
    assert!(r.text(8).contains("row round-picture: the pattern was NOT shown as ordered"));
}

#[test]
fn the_holds_bound_is_one_for_the_tool_and_the_console_command() {
    let p = |s: &str| crate::tools_round::picture_args(&mcp::Json::parse(s).unwrap());
    assert_eq!(p("{}").ok(), Some((false, 8)));
    assert_eq!(p(r#"{"test":"show"}"#).ok(), Some((true, 8)));
    assert_eq!(p(r#"{"test":"show","hold_s":60}"#).ok(), Some((true, 60)));
    for bad in [r#"{"hold_s":61}"#, r#"{"hold_s":"8"}"#, r#"{"hold_s":-1}"#, r#"{"test":"crc"}"#, r#"{"test":1}"#] {
        assert!(p(bad).is_err(), "{bad} was taken");
    }
    let b = crate::tools_round::bild_args;
    assert_eq!((b(&[]), b(&["0"]), b(&["60"])), (Ok(8), Ok(0), Ok(60)));
    assert!(b(&["61"]).is_err_and(|e| e.contains("up to 60")) && b(&["acht"]).is_err() && b(&["-1"]).is_err() && b(&["8", "9"]).is_err());
    assert_eq!(crate::tools_round::HOLD_MAX_S, 60, "as long as the 780M's longest flip test holds the screen");
}

/// The card hangs while Georg looks: its hang door is shut from then on (the gate), so the picture takes no step
/// after the hold; the hang's thread gives the firmware's picture back instead.
#[test]
fn a_hang_during_the_hold_takes_no_step_after_it() {
    let p = pair();
    let pat = cardpicture::pattern(W, fp::H).unwrap();
    let (shut, at) = (std::cell::Cell::new(false), std::cell::Cell::new(0));
    let hold = || {
        shut.set(true);
        at.set(p.e.log().len());
    };
    let r = cardpicture::show(&p.s, &base(), &pat, &hold, &|| (!shut.get()).then_some(()));
    assert!(r.landed && !r.back && r.failed == 1, "{:?}", r.lines);
    assert_eq!(r.lines.last().map(String::as_str), Some("picture: the card hung: the flip back to A0 was not taken; the hang's thread shows the firmware's picture"));
    assert_eq!(p.e.log().len(), at.get(), "a step after the hang reached the display");
    assert_eq!(p.s.state().ordered, 1, "the way back was ordered on a hung card");
}

#[test]
fn a_card_that_hung_before_gets_nothing_flipped_or_read() {
    let p = pair();
    let at = p.e.log().len();
    let r = cardpicture::show(&p.s, &base(), &cardpicture::pattern(W, fp::H).unwrap(), &|| panic!("no hold"), &|| None::<()>);
    assert!(r.failed == 1 && !r.landed && p.s.state().ordered == 0 && p.e.log().len() == at, "{:?}", r.lines);
}

#[test]
fn frames_of_another_size_flip_nothing() {
    let p = pair();
    let r = cardpicture::show(&p.s, &[0; 4], &[0; 4], &|| panic!("no hold"), &|| Some(()));
    assert!(r.failed == 1 && p.s.state().ordered == 0, "{:?}", r.lines);
}

fn disc() -> crate::gpucore::disc::Discovery {
    fp::disc().unwrap()
}

#[test]
fn the_copy_check_aims_only_at_its_own_register() {
    let d = disc();
    let t = copycheck::aim("GRBM_SCRATCH_REG7", &d).expect("its register");
    assert_eq!(t.byte(), d.reg(TARGET.hw_id, 0, 0, 0x0de7).unwrap() * 4);
    for (name, why) in [("SCRATCH_REG0", "user-config scratch"), ("SDMA0_PUB_DUMMY_REG0", "public by name"), ("SDMA0_QUEUE0_RB_CNTL", "the copy engine itself"), ("GRBM_SCRATCH_REG6", "only GRBM_SCRATCH_REG7"), ("MP1_SMN_C2PMSG_66", "not proven harmless"), ("PCIE_INDEX2", "not proven harmless"), ("grbm_scratch_reg7", "not proven harmless")] {
        let e = copycheck::aim(name, &d).unwrap_err();
        assert!(e.contains("refused") && e.contains(why) && e.ends_with("nothing was read or written"), "{name}: {e}");
    }
    let ib = copycheck::ib(t, 0x1234_5678).unwrap();
    assert_eq!(&ib[..3], &[amdgpu_fmt::sdma7::frame::WREG, t.byte(), 0x1234_5678], "SDMA 7's register write with the byte address");
    assert_eq!(ib.len() % amdgpu_fmt::ring::SDMA_IB_ALIGN_DW as usize, 0);
}

#[test]
fn the_copy_checks_ib_is_linuxs_register_write_padded_with_plain_nops() {
    let t = copycheck::aim("GRBM_SCRATCH_REG7", &disc()).unwrap();
    // sdma_v7_0.c:1209-1211 with sdma_v6_0_0_pkt_open.h (sdma_v7_0.c:40): SDMA_OP_SRBM_WRITE 14 at bits 7:0 (:39,
    // :110-111), the register's dword offset shifted to its byte, the value; then pad_ib (:1151-1159) without burst
    // NOPs: SDMA_OP_NOP 0 up to a multiple of 8 dwords.
    assert_eq!(copycheck::ib(t, 0xffff_ffbd).unwrap(), [14, t.byte(), 0xffff_ffbd, 0, 0, 0, 0, 0]);
}

#[test]
fn the_check_writes_no_register_bitsos_refuses() {
    assert_eq!((TARGET.name, TARGET.base_index, TARGET.offset), ("GRBM_SCRATCH_REG7", 0, 0x0de7));
    for v in [0, 0x42, copycheck::marker(0x42), copycheck::marker(0), 0x0002_0000, 0x0003_0000] {
        assert_eq!(rdna4_core::refuse::write_refused(TARGET, v), None, "{v:#x}: the restore's CPU write would be a refused one");
    }
}

/// BAR5 as the restore sees it.
struct Bar {
    writes: std::sync::Mutex<Vec<(u32, u32)>>,
    takes: bool,
}

impl crate::rdna4::runhw::RegIo for Bar {
    fn read32(&self, _: u32) -> Option<u32> {
        None
    }
    fn write32(&self, byte: u32, value: u32) -> bool {
        self.writes.lock().unwrap().push((byte, value));
        self.takes
    }
}

#[test]
fn the_restore_writes_the_one_register_and_says_when_it_did_not_take() {
    let t = copycheck::aim("GRBM_SCRATCH_REG7", &disc()).unwrap();
    let bar = Bar { writes: std::sync::Mutex::new(Vec::new()), takes: true };
    assert_eq!(copycheck::OneReg { io: &bar }.write(t, 0x42), Ok(()));
    assert_eq!(*bar.writes.lock().unwrap(), [(t.byte(), 0x42)]);
    let bar = Bar { writes: std::sync::Mutex::new(Vec::new()), takes: false };
    assert!(copycheck::OneReg { io: &bar }.write(t, 0x42).is_err_and(|e| e.contains("failed")));
}

#[test]
fn the_check_runs_only_with_its_confirmation_on_a_card_that_did_not_hang_and_has_a_node() {
    let need = |c, h, n| copycheck::ready(c, h, n).unwrap_err();
    assert!(need(None, false, true).starts_with("confirm must name the register"), "no confirmation");
    assert!(need(None, true, false).starts_with("confirm must name the register"), "the confirmation is asked first");
    assert_eq!(need(Some("GRBM_SCRATCH_REG7"), true, true), format!("{}: nothing was run", roundlive::HUNG));
    assert_eq!(need(Some("GRBM_SCRATCH_REG7"), true, false), format!("{}: nothing was run", roundlive::HUNG));
    assert_eq!(need(Some("GRBM_SCRATCH_REG7"), false, false), format!("{}: nothing was run", roundlive::NO_NODE));
    assert_eq!(copycheck::ready(Some("SCRATCH_REG0"), false, true), Ok("SCRATCH_REG0"), "which name is aim's to judge");
}

#[test]
fn a_register_that_changes_by_itself_is_not_written() {
    let t = copycheck::aim("GRBM_SCRATCH_REG7", &disc()).unwrap();
    let mut p = probe(true, Ended::Ran);
    p.drift = 1;
    let (o, lines) = copycheck::check(&mut p, t);
    assert_eq!((o, p.runs, p.writes.len()), (Check::Unclear, 0, 0), "{lines:?}");
    assert!(lines[0].contains("changed by itself (0x00000042, then 0x00000043)") && lines[0].ends_with("nothing was run"), "{lines:?}");
}

/// The card as the check sees it, for each outcome.
struct FakeProbe {
    value: u32,
    lands: bool,
    ended: Ended,
    runs: u32,
    writes: Vec<u32>,
    /// What each read adds to the value (a firmware that uses the register).
    drift: u32,
}

impl Probe for FakeProbe {
    fn read(&mut self, _: Target) -> Option<u32> {
        let v = self.value;
        self.value = self.value.wrapping_add(self.drift);
        Some(v)
    }
    fn run(&mut self, ib: &[u32]) -> Result<Ended, String> {
        self.runs += 1;
        if self.lands {
            self.value = ib[2];
        }
        Ok(self.ended)
    }
    fn restore(&mut self, _: Target, v: u32) -> Result<(), String> {
        self.writes.push(v);
        self.value = v;
        Ok(())
    }
}

fn probe(lands: bool, ended: Ended) -> FakeProbe {
    FakeProbe { value: 0x0000_0042, lands, ended, runs: 0, writes: Vec::new(), drift: 0 }
}

#[test]
fn the_copy_check_judges_the_three_outcomes_and_writes_only_after_a_write_that_landed() {
    let t = copycheck::aim("GRBM_SCRATCH_REG7", &disc()).unwrap();
    for (lands, ended, want) in [(false, Ended::Ran, Check::Quiet), (false, Ended::Hung, Check::Stopped), (true, Ended::Ran, Check::Landed), (false, Ended::Error(62), Check::Unclear), (false, Ended::Open, Check::Unclear)] {
        let mut p = probe(lands, ended);
        let (o, lines) = copycheck::check(&mut p, t);
        assert_eq!(o, want, "{lines:?}");
        assert_eq!(p.runs, 1);
        assert_eq!(p.writes, if want == Check::Landed { std::vec![0x42] } else { Vec::new() }, "{want:?}");
        assert_eq!(p.value, 0x42, "the value is the card's own at the end");
    }
    let (o, lines) = copycheck::check(&mut probe(false, Ended::Hung), t);
    let text = copycheck::text(o, &lines);
    assert!(text.contains("copycheck: (b) the copy engine refused the write (GRBM_SCRATCH_REG7 stayed 0x00000042) and stopped") && text.ends_with("row job-sdma-priv-hang: Stopped\nrow round-copycheck: Stopped\n"), "{text}");
    assert!(lines[0].contains("asked to write 0xffffffbd"), "the marker is every bit the other way: {}", lines[0]);
}

#[test]
fn a_program_copy_job_stays_refused() {
    assert!(!crate::rdna4::cardinfo::PROGRAM_COPY_JOBS, "the check gives programs no copy jobs");
}

/// The journal of a good round on the fake card, in the `log` tool's form (`#<seq> [time] L subsystem name fields |
/// message`): the lines the views do not carry.
const JOURNAL: &str = "\
#101 [    9.100000] I gx rdna4.boot.start card=0 bound_s=30 at_ms=9100
#170 [   10.900000] I gx rdna4.jobs_rung line=\"rung job-gfx: PASS: ring gfx_0.0.0\"
#171 [   10.950000] I gx rdna4.jobs_up card=0 rings=6 | the card's job half runs: six rings, the job rungs passed
#172 [   11.000000] I gx rdna4.backend line=gfx1201 | -
#173 [   11.100000] I gx rdna4.node_up minor=128 | the RX 9070 XT answers on the render node
#174 [   11.200000] I dcn flip.card_ready card=0 otg=0 pipes=1 period_ns=16680 refresh_mhz=59950 | the RX 9070 XT flips between the firmware's picture and scanout B
#180 [   11.300000] I gx rdna4.boot.up card=0 minor=128 stages=23 after_ms=2200 deepest=13000 at_ms=11300 | the RX 9070 XT is up: its chain, its node and its flip stand
#300 [   60.000000] I dcn flip.card_picture landed=true back=true failed=0 hold_s=8
#400 [   90.000000] W gx rdna4.copycheck_start register=GRBM_SCRATCH_REG7 | the copy engine is asked to write a register a program may not write
#401 [   92.000000] E gx rdna4.lost card=0 why=ring sdma0 | the card hung: the picture is gone, nothing recovers it, the PC needs a restart
#402 [   92.010000] E gx rdna4.hang_shown card=0 | the card hung: the firmware's picture is shown again with the console's line; restart the PC
#403 [   92.100000] W gx rdna4.copycheck outcome=Stopped
";

/// The stack figures depend on where the test's thread stack lies: they are written as 0, as the measurement's
/// fixtures write them.
fn plain(t: &str) -> String {
    let zero = |l: &str, key: &str| match l.find(key) {
        Some(i) => {
            let rest = &l[i + key.len()..];
            let n = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            format!("{}{key}0{}", &l[..i], &rest[n..])
        }
        None => String::from(l),
    };
    t.lines().map(|l| if l.starts_with("STAPEL ") { format!("{} bytes=0", l.rsplit_once(' ').unwrap().0) } else { zero(l, "deepest stage ") }).map(|l| l + "\n").collect()
}

/// The round file as the desk puts it together: each MCP answer under its call, then the journal.
fn round_file() -> String {
    let (mut c, r) = started(0xAE);
    let f = facts(&mut c, r);
    let mut out = String::from("RUNDE format=1\n");
    for v in &VIEWS {
        out.push_str(&format!("=== gpu_round {{\"view\":\"{}\"}} ===\n", v.name));
        out.push_str(&plain(&view(&f, v.name)));
    }
    out.push_str("=== gpu_picture {\"test\":\"show\",\"hold_s\":8} ===\n");
    out.push_str(&show(&pair()).0.text(8));
    out.push_str("=== gpu_copycheck {\"confirm\":\"GRBM_SCRATCH_REG7\"} ===\n");
    let (o, lines) = copycheck::check(&mut probe(false, Ended::Hung), copycheck::aim("GRBM_SCRATCH_REG7", &disc()).unwrap());
    out.push_str(&copycheck::text(o, &lines));
    out.push_str("=== log {} ===\n");
    out.push_str(JOURNAL);
    out
}

#[test]
fn the_round_evaluators_fixture_is_what_the_pieces_write() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../host/tests/gx/fixtures/gpu-runde-fake.txt");
    let text = round_file();
    assert!(text.lines().filter(|l| l.starts_with("STAPEL ")).all(|l| l.ends_with(" bytes=0")) && text.contains("deepest stage 0 bytes"));
    if std::env::var("BITSOS_RUNDE_WRITE").as_deref() == Ok("1") {
        std::fs::write(&path, &text).expect("writing the fixture");
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(kept == text, "{} is not what the pieces write now: BITSOS_RUNDE_WRITE=1 cargo test -p amdgpu the_round_evaluators_fixture", path.display());
}

/// The ktests `gx.rdna4.round.*` on the host.
#[test]
fn the_round_ktests_on_the_host() {
    for (name, t) in [("views", crate::ktests_rdna4round::views as fn() -> ktest::TestResult), ("picture", crate::ktests_rdna4round::picture), ("copycheck", crate::ktests_rdna4round::copy_check), ("no_card", crate::ktests_rdna4round::no_card)] {
        if let Err(e) = t() {
            panic!("gx.rdna4.round.{name}: {e:?}");
        }
    }
}
