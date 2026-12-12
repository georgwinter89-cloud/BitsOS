//! Round 3 (25.11.2026): on the card's first boot by BitsOS the stage `dmub` found window 7 other than Linux's boot
//! had (0x87000c88), wrote back what it read with the enable cleared, as Linux's REG_UPDATE does, and the trail
//! check stopped at that write. The reset's tops are now held against the stage's own read (`Rule::Update`): a
//! card holding another window passes, a write that is not its read with the enable cleared still stops, and a rule
//! that does not fit Linux's own lines is refused.

use super::rdna4dmub::{dmub, ready};
use super::rdna4fix::*;
use super::rdna4nb::regs;
use crate::rdna4::chainseq::{self, Chosen};
use crate::rdna4::linuxseq::compare::{Compare, Kind};
use crate::rdna4::linuxseq::fold::{Bus, Did, fold};
use crate::rdna4::linuxseq::rules::Rule;
use crate::rdna4::linuxseq::{self, Section};
use crate::rdna4::stage::{Done, Session};
use dcn401_regs::dcn_4_1_0 as d;
use std::vec::Vec;

/// The stage on a card whose window 7 holds `held` when the stage starts.
fn with_cw7(held: u32) -> (Rig, Session, Done, u32, Vec<u32>) {
    let (rig, mut s, mut m) = ready();
    let cw7 = m.dmub.regs.byte(d::DMCUB_REGION3_CW7_TOP_ADDRESS).unwrap();
    m.dmub.vals.insert(cw7, held);
    let (done, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    let wrote = m.writes.iter().filter(|(b, _)| *b == cw7).map(|(_, v)| *v).collect();
    (rig, s, done, cw7, wrote)
}

fn rules(s: &Session) -> Vec<Rule> {
    let l = s.layout.clone().unwrap();
    chainseq::rules("dmub", l.vram_bytes, Chosen { l: Some(&l), taken: s.bump.as_ref(), ..Chosen::default() }).unwrap()
}

fn rule_error(sec: &Section, rule: Rule) -> std::string::String {
    match Compare::new(sec, &[rule]) {
        Ok(_) => panic!("the rule was taken"),
        Err(e) => e.text,
    }
}

#[test]
fn a_window_7_other_than_linuxs_is_written_back_with_its_enable_cleared_and_the_stage_passes() {
    // Empty as on round 3's boot (as far as the write shows), and enabled with no address.
    for held in [0, 0x8000_0000] {
        let (_, s, d, _, wrote) = with_cw7(held);
        assert!(d.pass && d.refused.is_empty(), "{held:#x}: {} {:?}", d.line, d.lines);
        // Both resets: the first clears the enable of what the card held, the second writes back what the first left.
        assert_eq!(wrote, std::vec![0, 0], "{held:#x}");
        let verdict = d.lines.last().unwrap();
        assert!(verdict.starts_with("linuxseq dmub: equal; 2 answers of the card are not the trace's"), "{held:#x}: {verdict}");
        assert_eq!(rules(&s).iter().filter(|r| matches!(r, Rule::Update { .. })).count(), 6);
    }
}

#[test]
fn a_write_that_is_not_the_stages_own_read_with_the_enable_cleared_still_stops() {
    let (rig, s, d, cw7, _) = with_cw7(0);
    let mut did = fold(&d.trail, &Bus::of(&regs(&rig))).unwrap();
    // Linux's value where the stage read 0: what the stage would write if it copied the trace instead of the card.
    let first = did.iter().position(|a| matches!(a, Did::Write { dword, .. } if *dword == cw7 / 4)).unwrap();
    let Did::Write { value, .. } = &mut did[first] else { unreachable!() };
    *value = 0x0700_0c88;
    let (sec, rules) = (linuxseq::section("dmub").unwrap(), rules(&s));
    let mut c = Compare::new(&sec, &rules).unwrap().answers_kept();
    let e = c.feed(&did).unwrap_err();
    assert_eq!(e.kind, Kind::Value, "{}", e.text);
    assert!(e.text.contains("the stage read 0x00000000 and writes 0x07000c88, not 0x00000000"), "{}", e.text);
}

#[test]
fn an_update_rule_must_fit_linuxs_own_reads_and_writes_of_its_register() {
    let sec = linuxseq::section("dmub").unwrap();
    // Linux writes the offset without reading it first: nothing there for the rule to speak for.
    let t = rule_error(&sec, Rule::Update { reg: "DMCUB_REGION3_CW3_OFFSET", mask: 1 << 31, set: 0, why: "test" });
    assert!(t.contains("never writes it right after reading it"), "{t}");
    // Linux clears bit 31, not bit 0.
    let t = rule_error(&sec, Rule::Update { reg: "DMCUB_REGION3_CW3_TOP_ADDRESS", mask: 1, set: 0, why: "test" });
    assert!(t.contains("Linux reads 0x8301ffff and writes 0x0301ffff, not that read with the bits 0x1 set to 0x0"), "{t}");
}
