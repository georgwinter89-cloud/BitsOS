//! Wave 46 (DU), Georg 21.11. (row `dmub-stop`): a DMUB that never says ready is warned of and the start goes on
//! without it, as Linux (amdgpu_dm_dmub.c:252-254). The stage passes with the not-ready state on record, the chain
//! reaches its end, and nothing after the stage writes a DMUB register or the DMUB's memory.

use super::rdna4dmub::{dmub, ready};
use super::rdna4fix::*;
use crate::rdna4::fakemodel::Model;
use crate::rdna4::stage::{Session, Stage};
use dcn401_regs::dcn_4_1_0 as d;
use rdna4_core::ipfacts::hw;
use std::collections::BTreeSet;
use std::vec::Vec;

#[test]
fn a_dmub_that_never_says_ready_is_warned_of_and_the_stage_passes_as_linux() {
    // Never ready, or only half (0x80: the power's init done, the firmware's not).
    for half in [false, true] {
        let (rig, mut s, mut m) = ready();
        (m.dmub.silent, m.dmub.partial) = (!half, half);
        let t0 = m.card.now_us;
        let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
        let last = if half { 0x80 } else { 0 };
        assert!(d.pass && d.refused.is_empty() && m.refused.is_empty(), "{half}: {} {:?}", d.line, d.lines);
        assert_eq!(d.line, "Grafikkarte 1 (zeigt das Bild): Steuerprogramm der Anzeige starten: fertig.");
        let said = std::format!("dmub: SCRATCH0 {last:#010x} after 1001 reads 100 us apart: the DMUB did not say ready; the start goes on without it, as Linux (amdgpu_dm_dmub.c:252-254)");
        assert!(d.lines.iter().filter(|l| **l == said).count() == 1, "{:?}", d.lines);
        assert!(d.lines.iter().any(|l| l.starts_with("WAIT ") && l.contains(&std::format!(": 1001 reads in 100100 us, last {last:#010x}"))), "{:?}", d.lines);
        // Linux's accesses, the card's one answer not the trace's.
        assert!(d.lines.last().unwrap().starts_with("linuxseq dmub: equal; 1 answers of the card are not the trace's"), "{:?}", d.lines.last());
        assert_eq!(m.card.now_us - t0, 100_100);
        let cntl2 = m.dmub.regs.byte(d::DMCUB_CNTL2).unwrap();
        assert_eq!(m.writes.last(), Some(&(cntl2, 0)), "the release was the last write");
        assert!(s.passed(Stage::Dmub) && s.dmub.tried && s.dmub.ready.is_none() && s.dmub.not_ready == Some(last) && s.next() == Some(Stage::GcBoot));
        assert!(s.dmub.describe().starts_with(&std::format!("dmub released but never said ready (SCRATCH0 {last:#x} after 1001 reads")), "{}", s.dmub.describe());
        // A second dmub is refused before any access: once released, only a DMUB command stops it.
        let writes = m.writes.len();
        let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
        assert!(!d.pass && d.trail.is_empty() && m.writes.len() == writes && d.line.contains("meldete sich nicht: erst den Rechner ganz ausschalten"), "{}", d.line);
        // gcboot goes on.
        let (d, _) = rig.run(&mut s, Stage::GcBoot, m, &mut Stick::full());
        assert!(d.pass, "{} {:?}", d.line, d.lines);
    }
}

/// Every DMUB register's BAR5 byte (DMCUB_*, its interrupt control, MMHUBBUB's reset), by the card's DMU bases.
fn dmub_bytes(rig: &Rig) -> BTreeSet<u32> {
    let bases = &rig.att.discovery.find(hw::DMU, 0).unwrap().bases;
    d::REGS.iter().filter(|r| r.name.starts_with("DMCUB_") || r.name.starts_with("DMU_") || r.name.starts_with("HOST_INTERRUPT") || r.name == "MMHUBBUB_SOFT_RESET").filter_map(|r| r.bar5_byte(bases)).collect()
}

fn memory(m: &Model, s: &Session) -> Vec<u8> {
    let bo = s.dmub.bo.clone().unwrap();
    let mut b = std::vec![0u8; (bo.end - bo.start) as usize];
    m.vram_peek(bo.start, &mut b);
    b
}

#[test]
fn the_whole_chain_goes_on_past_a_silent_dmub_and_nothing_after_it_writes_to_the_dmub() {
    let rig = Rig::new();
    let mut s = Session::default();
    let mut m = model();
    m.dmub.silent = true;
    let at = Stage::CHAIN.iter().position(|st| *st == Stage::Dmub).unwrap();
    let (_, m) = rig.pass(&mut s, m, &mut Stick::full(), &Stage::CHAIN[..=at]);
    assert!(s.dmub.not_ready == Some(0) && s.passed(Stage::Dmub));
    let (writes, kept) = (m.writes.len(), memory(&m, &s));
    let (done, m) = rig.pass(&mut s, m, &mut Stick::full(), &Stage::CHAIN[at + 1..]);
    assert_eq!(done.len(), Stage::CHAIN.len() - at - 1);
    assert!(Stage::CHAIN.iter().all(|st| s.passed(*st)) && s.next().is_none(), "next {:?}", s.next());
    let regs = dmub_bytes(&rig);
    assert!(regs.len() > 100 && regs.contains(&m.dmub.regs.byte(d::DMCUB_INBOX1_WPTR).unwrap()));
    let later: Vec<_> = m.writes[writes..].iter().filter(|(b, _)| regs.contains(b)).collect();
    assert!(later.is_empty(), "written to the DMUB after its stage: {later:x?}");
    assert!(memory(&m, &s) == kept, "the DMUB's memory (its mailbox among it) changed after its stage");
    assert!(m.dmub.reads == 1001, "SCRATCH0 read again after the wait: {}", m.dmub.reads);
}
