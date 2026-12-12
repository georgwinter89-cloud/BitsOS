//! Wave 46 (DU): the stage `dmub`'s plan, the checks it makes before any access: the file must be the one the
//! secure processor loaded in this boot, that load must be on record, a DMUB started in this boot is not started
//! again, and the DMUB's memory goes back to the VRAM manager only while the card was never told of it.

use super::rdna4dmub::{DMCUB, dmub, ready};
use super::rdna4fix::*;
use crate::gpucore::fwload::stick_path;
use crate::rdna4::dmubfw;
use crate::rdna4::dmubstage::BO;
use crate::rdna4::fakefiles;
use crate::rdna4::fwlist::Id;
use crate::rdna4::stage::{Done, Session};
use std::vec::Vec;

/// Refused before any access: no read, no write, no memory taken.
fn untouched(d: &Done, s: &Session, plain: &str, detail: &str) {
    assert!(!d.pass && d.trail.is_empty() && d.totals.writes == 0 && !s.dmub.tried, "{:?}", d.lines);
    assert!(d.line.contains(plain) && d.lines.last().unwrap().contains(detail), "{} {:?}", d.line, d.lines.last());
    assert!(s.bump.as_ref().unwrap().taken.iter().all(|(w, _)| *w != BO), "memory taken");
}

/// The dword at `at` of the file set to `v`.
fn with(mut b: Vec<u8>, at: usize, v: u32) -> Vec<u8> {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    b
}

#[test]
fn a_valid_file_that_is_not_the_one_the_secure_processor_loaded_is_refused_before_any_access() {
    // `inst_const_bytes` (@32 of `dmcub_firmware_header_v1_0`) half of what the secure processor got: a file that
    // parses, with Linux's defaults for want of a meta.
    let other = with(fakefiles::dmcub(), 32, 4096);
    assert!(dmubfw::parse(&other).is_ok_and(|f| f.inst_const_bytes == 4096 && f.meta.is_none()));
    let (rig, mut s, m) = ready();
    let mut stick = Stick::full();
    stick.0.insert(stick_path(DMCUB), other);
    let (d, _) = dmub(&rig, &mut s, m, &mut stick);
    untouched(&d, &s, "ist nicht die geladene", "inst_const_bytes 0x1000, the secure processor got 0x2000");
}

#[test]
fn without_the_secure_processors_load_of_its_program_on_record_the_stage_is_refused() {
    let (rig, mut s, m) = ready();
    s.loaded.retain(|x| x.0 != Id::Dmcub);
    let (d, _) = dmub(&rig, &mut s, m, &mut Stick::full());
    untouched(&d, &s, "zuerst das Video- und Bildprogramm laden", "LOAD_IP_FW 51) is not on record");
}

#[test]
fn a_second_start_after_a_pass_is_refused_by_the_plan_before_any_read() {
    let (rig, mut s, m) = ready();
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(d.pass);
    let taken = s.bump.as_ref().unwrap().taken.clone();
    let writes = m.writes.len();
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(!d.pass && d.trail.is_empty() && m.writes.len() == writes && d.line.contains("läuft schon"), "{} {:?}", d.line, d.lines);
    assert!(d.lines.last().unwrap().contains("dmub ran in this boot: a second run is refused"), "{:?}", d.lines.last());
    assert_eq!(s.bump.as_ref().unwrap().taken, taken, "memory taken or given back");
}

#[test]
fn memory_the_card_was_never_told_of_goes_back_when_another_size_is_needed() {
    // A DMUB the VBIOS left running: the plan took the memory, the stage stopped at its first look, nothing written.
    let (rig, mut s, mut m) = ready();
    m.dmub.left_running();
    let (d, mut m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(!d.pass && !s.dmub.tried && d.totals.writes == 0, "{:?}", d.lines);
    let first = s.dmub.bo.clone().unwrap();
    // Held again, and a file whose meta asks for a trace buffer 64 KiB larger (`trace_buffer_size`, 8 bytes into
    // the meta block): the old range goes back, a larger one is taken, and only it is on record.
    let file = fakefiles::dmcub();
    let meta = file.windows(4).position(|w| w == dmubfw::META_MAGIC.to_le_bytes()).unwrap();
    let trace = u32::from_le_bytes(file[meta + 8..meta + 12].try_into().unwrap());
    let larger = with(file, meta + 8, trace + 0x10000);
    m.dmub.psp_load_of(&larger);
    let mut stick = Stick::full();
    stick.0.insert(stick_path(DMCUB), larger);
    let (d, _) = dmub(&rig, &mut s, m, &mut stick);
    assert!(d.refused.is_empty() && s.dmub.tried, "{:?}", d.lines);
    let second = s.dmub.bo.clone().unwrap();
    assert_eq!(second.end - second.start, first.end - first.start + 0x10000);
    let mine: Vec<_> = s.bump.as_ref().unwrap().taken.iter().filter(|(w, _)| *w == BO).map(|(_, r)| r.clone()).collect();
    assert_eq!(mine, [second]);
}
