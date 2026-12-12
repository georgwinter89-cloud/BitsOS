//! Wave 46 (DU): the stage `dmub` on the fake card. It equals Linux's section, lays its windows into its memory
//! as Linux does, writes the VBIOS and the zeros Linux writes and nothing else of that memory, refuses before any
//! write what it cannot start as Linux would (a bad file, no VBIOS, a DMUB that runs), and keeps its place in the
//! chain and its memory for the boot. A DMUB that never says ready: `rdna4dmubsilent`.

use super::rdna4fix::*;
use super::rdna4nb::regs;
use crate::gpucore::fwload::stick_path;
use crate::gpucore::psp::Hw;
use crate::gpucore::trail::Access;
use crate::rdna4::chainseq::{self, Chosen};
use crate::rdna4::dmubstage::{self, BO};
use crate::rdna4::fakemodel::{MC_BASE, Model};
use crate::rdna4::linuxseq::{self, What, compare::Compare, fold::Bus};
use crate::rdna4::stage::{Done, Session, Stage};
use crate::rdna4::{dmubfw, dmubregs, vfct};
use std::collections::BTreeSet;
use std::string::String;
use std::vec::Vec;

pub(super) const DMCUB: &str = "amdgpu/dcn_4_0_1_dmcub.bin";

/// The chain up to `pmfw`, all passed: the card ready for the DMUB's start.
pub(super) fn ready() -> (Rig, Session, Model) {
    let rig = Rig::new();
    let mut st = ORDER.to_vec();
    st.push(Stage::Pmfw);
    let (s, m) = rig.up_to(&st);
    (rig, s, m)
}

pub(super) fn dmub(rig: &Rig, s: &mut Session, m: Model, stick: &mut Stick) -> (Done, Model) {
    let writes = m.writes.len();
    let (d, m) = rig.run(s, Stage::Dmub, m, stick);
    assert!(m.writes.len() >= writes);
    (d, m)
}

/// The values the stage wrote to a register, by name, in order.
fn wrote(m: &Model, name: &str) -> Vec<u32> {
    let r = dmubregs::written().into_iter().find(|r| r.name == name).unwrap();
    let byte = m.dmub.regs.byte(r).unwrap();
    m.writes.iter().filter(|(b, _)| *b == byte).map(|(_, v)| *v).collect()
}

fn addr(m: &Model, lo: &str, hi: &str) -> u64 {
    u64::from(*wrote(m, lo).last().unwrap()) | u64::from(*wrote(m, hi).last().unwrap()) << 32
}

#[test]
fn the_stage_equals_linuxs_section_with_its_windows_where_linux_lays_them_in_its_memory() {
    let (rig, mut s, m) = ready();
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(d.pass && d.refused.is_empty() && m.refused.is_empty(), "{} {:?} {:?}", d.line, d.lines, m.refused);
    assert_eq!(d.lines.last().unwrap(), "linuxseq dmub: equal");
    assert_eq!(d.line, "Grafikkarte 1 (zeigt das Bild): Steuerprogramm der Anzeige starten: fertig.");
    // The section alone, under its six address rules from the manager's own record and the reset's six updates.
    let l = s.layout.clone().unwrap();
    let rules = chainseq::rules("dmub", l.vram_bytes, Chosen { l: Some(&l), taken: s.bump.as_ref(), ..Chosen::default() }).unwrap();
    assert_eq!(rules.len(), 12);
    let sec = linuxseq::section("dmub").unwrap();
    let mut c = Compare::new(&sec, &rules).unwrap();
    c.feed_trail(&d.trail, d.trail_lost, &Bus::of(&regs(&rig))).unwrap();
    c.finish().unwrap();
    // One memory, taken by name, holding every window at the layout's place: the relative places Linux's are for
    // Linux's file (`dmub_windows_of_the_real_file_are_linuxs`), the fake file's own here.
    let (bo, layout) = (s.dmub.bo.clone().unwrap(), s.dmub.layout.unwrap());
    let taken = s.bump.as_ref().unwrap().taken.iter().find(|(w, _)| *w == BO).unwrap().1.clone();
    assert_eq!((taken.clone(), taken.end - taken.start), (bo.clone(), u64::from(layout.fb_size)));
    let base = l.mc(bo.start);
    for (lo, hi, w) in [("CW3", "CW3", 3), ("CW4", "CW4", 4), ("CW5", "CW5", 5), ("REGION5", "REGION5", 5), ("CW6", "CW6", 6), ("REGION6", "REGION6", 9)] {
        let (lo, hi) = if lo.starts_with("CW") { (std::format!("DMCUB_REGION3_{lo}_OFFSET"), std::format!("DMCUB_REGION3_{hi}_OFFSET_HIGH")) } else { (std::format!("DMCUB_{lo}_OFFSET"), std::format!("DMCUB_{hi}_OFFSET_HIGH")) };
        assert_eq!(addr(&m, &lo, &hi), base + u64::from(layout.base[w]), "{lo}");
    }
    // The tops are Linux's (the meta's sizes and the VBIOS's are Linux's), the release last, SCRATCH0 then 0x83.
    assert_eq!(wrote(&m, "DMCUB_REGION3_CW3_TOP_ADDRESS").last(), Some(&0x8300_e600));
    assert_eq!(wrote(&m, "DMCUB_REGION3_CW5_TOP_ADDRESS").last(), Some(&0x8501_0040));
    assert_eq!((wrote(&m, "DMCUB_CNTL"), wrote(&m, "DMCUB_CNTL2")), (std::vec![0x0009_00c6], std::vec![0]));
    assert!(s.passed(Stage::Dmub) && s.dmub.ready == Some((0x83, 43)) && m.dmub.running());
    assert!(d.lines.iter().any(|l| l == "dmub: SCRATCH0 0x00000083 after 43 reads 100 us apart: firmware DAL, mailbox ready"), "{:?}", d.lines);
}

#[test]
fn the_dmubs_memory_holds_the_vbios_and_linuxs_zeros_and_nothing_else_of_it_is_written() {
    let (rig, mut s, mut m) = ready();
    // Where the stage will take its memory: the manager hands out lowest first, the same for the same size.
    let sizes = dmubfw::sizes(&dmubfw::parse(&dmcub()).unwrap(), VBIOS_BYTES as u32);
    let layout = dmubfw::layout(sizes).unwrap();
    let at = s.bump.clone().unwrap().take(BO, u64::from(layout.fb_size), 4096).unwrap().start;
    let junk = std::vec![0xA5u8; layout.fb_size as usize];
    assert!(m.mem_write(at, &junk));
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(d.pass && s.dmub.bo.clone().unwrap().start == at, "{:?}", d.lines);
    let window = |w: usize| {
        let mut b = std::vec![0u8; layout.size(w) as usize];
        m.vram_peek(at + u64::from(layout.base[w]), &mut b);
        b
    };
    assert_eq!(window(dmubfw::VBIOS), vbios());
    for w in [dmubfw::W_MAILBOX, dmubfw::TRACE, dmubfw::FW_STATE, dmubfw::SHARED_STATE] {
        assert!(window(w).iter().all(|b| *b == 0), "window {w}");
    }
    // The secure processor's program (window 0), the stack, scratch, IB, LSDMA and cursor windows are the DMUB's:
    // Linux writes none of them here.
    for w in [dmubfw::INST_CONST, dmubfw::W_STACK, 7, 8, 10, 11] {
        assert!(window(w).iter().all(|b| *b == 0xA5), "window {w}");
    }
    // The guard's memory is exactly this memory.
    let list = dmubstage::allow(&s);
    assert!(list.mem.is_empty(), "the plan is used up by the run");
}

#[test]
fn the_write_list_is_linuxs_44_registers_and_no_dmub_command_goes_out() {
    let (rig, mut s, m) = ready();
    let c = rig.ctx();
    dmubstage::prepare(&mut s, &c, &mut Stick::full());
    let list = dmubstage::allow(&s);
    let sec = linuxseq::section("dmub").unwrap();
    let linux: BTreeSet<u32> = sec.lines.iter().filter_map(|l| if let What::Write { dword, .. } = l.what { Some(dword * 4) } else { None }).collect();
    assert_eq!((list.regs.iter().copied().collect::<BTreeSet<u32>>(), list.regs.len()), (linux, 44));
    let (bo, fb) = (s.dmub.bo.clone().unwrap(), s.dmub.layout.unwrap().fb_size);
    assert_eq!(list.mem, [MC_BASE + bo.start..MC_BASE + bo.start + u64::from(fb)]);
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(d.pass);
    for name in ["DMCUB_INBOX1_WPTR", "DMCUB_GPINT_DATAIN1", "DMCUB_OUTBOX1_WPTR", "DMCUB_OUTBOX0_WPTR"] {
        assert!(wrote(&m, name).iter().all(|v| *v == 0), "{name}");
    }
}

/// A file the stage must not take, made from the fake's good one.
fn bad_files() -> Vec<(&'static str, Vec<u8>)> {
    let good = dmcub();
    let put = |at: usize, v: u32| {
        let mut b = good.clone();
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        b
    };
    let mut ver = good.clone();
    ver[10] = 1;
    std::vec![
        ("size_bytes is not the file's", put(0, good.len() as u32 + 4)),
        ("a header too short for bss_data_bytes", put(4, 36)),
        ("the array outside the file", put(24, good.len() as u32)),
        ("version 1.1", ver),
        ("inst_const_bytes past the file", put(32, good.len() as u32)),
        ("inst_const_bytes smaller than the PSP's header and footer", put(32, 0x1ff)),
        ("bss_data_bytes past the file", put(36, 4096)),
    ]
}

#[test]
fn a_file_with_a_bad_header_is_refused_before_any_write() {
    for (why, bytes) in bad_files() {
        assert!(dmubfw::parse(&bytes).is_err(), "{why}");
        let (rig, mut s, m) = ready();
        let mut stick = Stick::full();
        stick.0.insert(stick_path(DMCUB), bytes);
        let writes = m.writes.len();
        let (d, m) = dmub(&rig, &mut s, m, &mut stick);
        assert!(!d.pass && d.totals.writes == 0 && d.trail.is_empty() && m.writes.len() == writes && !s.dmub.tried, "{why}: {:?}", d.lines);
        assert!(d.line.contains("die Datei des Steuerprogramms der Anzeige passt nicht"), "{why}: {}", d.line);
        assert!(s.bump.as_ref().unwrap().taken.iter().all(|(w, _)| *w != BO), "{why}: memory taken");
    }
}

#[test]
fn a_vbios_that_is_missing_cut_foreign_or_no_atom_bios_is_refused_before_any_write() {
    let mut cut = vfct();
    cut.truncate(cut.len() - 40);
    let mut no_atom = vbios();
    no_atom[0x104] = b'X';
    let cases: Vec<(&str, Option<Vec<u8>>)> = std::vec![
        ("no VFCT", None),
        ("an image cut off", Some(cut)),
        ("another card's image", Some(vfct_with(&vbios(), 4, 0x7551))),
        ("no ATOM BIOS", Some(vfct_with(&no_atom, 4, 0x7550))),
        ("shorter than the table's head", Some(std::vec![0u8; 0x40])),
    ];
    for (why, table) in cases {
        let (rig, mut s, m) = ready();
        let mut stick = Stick::full();
        match table {
            Some(t) => stick.0.insert(String::from(vfct::PATH), t),
            None => stick.0.remove(vfct::PATH),
        };
        let writes = m.writes.len();
        let (d, m) = dmub(&rig, &mut s, m, &mut stick);
        assert!(!d.pass && d.totals.writes == 0 && d.trail.is_empty() && m.writes.len() == writes, "{why}: {:?}", d.lines);
        assert!(d.line.contains("Startprogramm der Karte"), "{why}: {}", d.line);
    }
    // The table's bus may differ (Linux matches by identity then); the stage says so and goes on.
    let (rig, mut s, m) = ready();
    let mut stick = Stick::full();
    stick.0.insert(String::from(vfct::PATH), vfct_with(&vbios(), 3, 0x7550));
    let (d, _) = dmub(&rig, &mut s, m, &mut stick);
    assert!(d.pass && d.lines.iter().any(|l| l.contains("the table's bus 0x3 differs: matched by identity as Linux does")), "{:?}", d.lines);
}

#[test]
fn the_wait_ends_on_the_dmubs_ready() {
    // Ready: 43 reads, 42 steps of 100 us between them.
    let (rig, mut s, m) = ready();
    let t0 = m.card.now_us;
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    let wait = d.trail.iter().find_map(|a| if let Access::Wait { reads, us, last, .. } = *a { Some((reads, us, last)) } else { None });
    assert_eq!(wait, Some((43, 4200, Some(0x83))));
    assert!(d.pass && m.card.now_us - t0 == 4200 && s.dmub.not_ready.is_none());
}

#[test]
fn a_dmub_that_runs_is_refused_before_any_write_and_one_fused_off_is_left_alone() {
    let (rig, mut s, mut m) = ready();
    m.dmub.left_running();
    let writes = m.writes.len();
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(!d.pass && d.totals.writes == 0 && m.writes.len() == writes && !s.dmub.tried, "{:?}", d.lines);
    assert_eq!(d.trail.iter().filter(|a| matches!(a, Access::Read { .. })).count(), 3, "CC_DC_PIPE_DIS, DMCUB_CNTL, DMCUB_CNTL2: {:?}", d.trail);
    assert!(d.line.contains("läuft schon: erst den Rechner ganz ausschalten") && d.lines.last().unwrap().starts_with("stopped: DMCUB_CNTL 0x000900c6"), "{:?}", d.lines);
    drop(m);
    // DC_DMCUB_ENABLE 0: Linux says "DMUB unsupported on ASIC" and starts the display without it.
    let (rig, mut s, mut m) = ready();
    let pipe = m.dmub.regs.byte(dcn401_regs::dcn_4_1_0::CC_DC_PIPE_DIS).unwrap();
    m.dcn.regs.insert(pipe, 0);
    let writes = m.writes.len();
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(d.pass && d.totals.writes == 0 && m.writes.len() == writes && s.dmub.unsupported && s.passed(Stage::Dmub), "{:?}", d.lines);
    assert!(d.lines.iter().any(|l| l.contains("the DMUB is fused off")), "{:?}", d.lines);
}

#[test]
fn the_stage_stands_between_pmfw_and_gcboot() {
    let rig = Rig::new();
    let (mut s, m) = rig.up_to(&ORDER);
    let writes = m.writes.len();
    let (d, m) = dmub(&rig, &mut s, m, &mut Stick::full());
    assert!(!d.pass && d.trail.is_empty() && m.writes.len() == writes && d.lines.last().unwrap().contains("dmub needs the pmfw stage of this boot"), "{:?}", d.lines);
    let (_, m) = rig.pass(&mut s, m, &mut Stick::full(), &[Stage::Pmfw]);
    let (d, m) = rig.run(&mut s, Stage::GcBoot, m, &mut Stick::full());
    assert!(!d.pass && d.trail.is_empty() && d.line.contains("zuerst das Steuerprogramm der Anzeige starten") && d.lines.last().unwrap().contains("gcboot needs the dmub stage of this boot"), "{:?}", d.lines);
    let (_, m) = rig.pass(&mut s, m, &mut Stick::full(), &[Stage::Dmub, Stage::GcBoot]);
    // The second card is told it stays untouched.
    let mut other = Rig::new();
    other.display = false;
    let (d, _) = other.run(&mut s, Stage::Dmub, m, &mut Stick::full());
    assert!(!d.pass && d.trail.is_empty() && d.line.contains("bleibt unberührt"), "{}", d.line);
}

#[test]
fn the_dmub_and_its_memory_outlast_a_rings_destroy_and_the_heap_never_hands_it_out() {
    let rig = Rig::new();
    let mut s = Session::default();
    let (_, m) = rig.pass(&mut s, model(), &mut Stick::full(), &Stage::CHAIN);
    let bo = s.dmub.bo.clone().unwrap();
    let (_, _) = rig.pass(&mut s, m, &mut Stick::full(), &[Stage::Destroy]);
    assert!(s.dmub.passed && s.dmub.bo == Some(bo.clone()) && s.bump.as_ref().unwrap().taken.iter().any(|(w, r)| *w == BO && *r == bo));
    // The heap: filled to the last page, nothing of it lies over the DMUB's memory.
    let mut heap = s.bump.clone().unwrap();
    for bytes in [256u64 << 20, 2 << 20, 4096] {
        while heap.create("filler", bytes, 4096, crate::rdna4::vramheap::Use::Kernel).is_ok() {}
    }
    assert!(heap.objects().ranges().all(|r| r.end <= bo.start || r.start >= bo.end));
}

/// A second `fw` in one boot would have `fwrest` load the DMUB's program over a DMUB this boot wrote: refused
/// before any access, whether the DMUB said ready or not; the model refuses that load on its own account.
#[test]
fn a_second_fw_is_refused_once_the_dmub_was_written_and_the_model_refuses_its_load() {
    let upto: Vec<Stage> = Stage::CHAIN.iter().copied().take_while(|st| *st != Stage::GcBoot).collect();
    let again = [Stage::Destroy, Stage::Ring, Stage::Toc, Stage::Tmr];
    for silent in [false, true] {
        let rig = Rig::new();
        let mut s = Session::default();
        let mut m = model();
        m.dmub.silent = silent;
        let (_, m) = rig.all(&mut s, m, &mut Stick::full(), &upto);
        // A silent DMUB passes as Linux's (warned of), and is as written as one that said ready.
        assert!(s.dmub.tried && s.dmub.passed && s.dmub.not_ready.is_some() == silent && s.dmub.ready.is_some() != silent, "{silent}: {}", s.dmub.describe());
        let (_, mut m) = rig.pass(&mut s, m, &mut Stick::full(), &again);
        m.writes.clear();
        let (d, m) = rig.run(&mut s, Stage::Fw, m, &mut Stick::full());
        assert!(!d.pass && d.trail.is_empty() && m.writes.is_empty() && m.refused.is_empty() && s.loaded.is_empty(), "{silent}: {} {:?}", d.line, d.lines);
        assert!(d.line.contains("erst den Rechner ganz ausschalten") && d.lines.last().unwrap().contains("GPINT STOP_FW"), "{silent}: {:?}", d.lines);
        if silent {
            continue;
        }
        // A session that forgot the DMUB's start: `fw` and the autoload go through, the model refuses the DMUB's
        // program over the DMUB the driver started.
        s.dmub = dmubstage::State::new();
        let (_, m) = rig.pass(&mut s, m, &mut Stick::full(), &[Stage::Fw, Stage::Autoload]);
        let (d, m) = rig.run(&mut s, Stage::FwRest, m, &mut Stick::full());
        assert!(!d.pass && m.refused.len() == 1 && m.refused[0].starts_with("LOAD_IP_FW of the DMUB's program over a DMUB the driver started"), "{} {:?}", d.line, m.refused);
        assert!(m.dmub.running(), "the model put a started DMUB back in reset");
    }
}

/// A DMUB fused off is never written, so a later ring's `fwrest`, which loads its program anew, makes its start
/// due again, in the same memory.
#[test]
fn over_a_fused_off_dmub_a_later_load_makes_its_start_due_again_in_the_same_memory() {
    let rig = Rig::new();
    let mut s = Session::default();
    let mut m = model();
    m.fuse_dmub_off();
    let upto: Vec<Stage> = Stage::CHAIN.iter().copied().take_while(|st| *st != Stage::GcBoot).collect();
    let (_, m) = rig.pass(&mut s, m, &mut Stick::full(), &upto);
    let bo = s.dmub.bo.clone().unwrap();
    assert!(s.dmub.unsupported && !s.dmub.tried && s.passed(Stage::Dmub));
    let (_, m) = rig.pass(&mut s, m, &mut Stick::full(), &[Stage::Destroy, Stage::Ring, Stage::Toc, Stage::Tmr, Stage::Fw, Stage::Autoload, Stage::FwRest, Stage::Ta]);
    assert!(!s.passed(Stage::Dmub) && !s.dmub.unsupported && s.dmub.vbios.is_some());
    let (d, _) = rig.pass(&mut s, m, &mut Stick::full(), &[Stage::Pmfw, Stage::Dmub]);
    assert!(d[1].lines.iter().any(|l| l.contains("the DMUB is fused off")), "{:?}", d[1].lines);
    assert!(s.dmub.bo == Some(bo.clone()) && s.passed(Stage::Dmub));
    assert_eq!(s.bump.as_ref().unwrap().taken.iter().filter(|(w, r)| *w == BO && *r == bo).count(), 1);
}

/// The fake holds the driver to Linux's start: nothing before the secure processor's load, no DMUB command, no
/// release before every window, mailbox and boot option, nothing once it runs.
#[test]
fn the_fake_refuses_what_linuxs_start_would_not_do() {
    use dcn401_regs::dcn_4_1_0 as d;
    let mut cold = model();
    let cntl = cold.dmub.regs.byte(d::DMCUB_CNTL).unwrap();
    assert!(!cold.reg_write(cntl, 0x0009_00c6) && cold.refused[0].contains("before the secure processor loaded its program"), "{:?}", cold.refused);
    let (_, _, mut m) = ready();
    for (r, v, why) in [(d::DMCUB_INBOX1_WPTR, 0x40, "a DMUB command"), (d::DMCUB_GPINT_DATAIN1, 1, "a DMUB command"), (d::DMCUB_CNTL, 0x0009_00c6, "the release before"), (d::DMCUB_CNTL2, 0, "not enabled")] {
        let before = m.refused.len();
        assert!(!m.reg_write(m.dmub.regs.byte(r).unwrap(), v) && m.refused[before].contains(why), "{}: {:?}", r.name, &m.refused[before..]);
    }
    // Once it runs, nothing more.
    let (rig, mut s, m) = ready();
    let (_, mut m) = dmub(&rig, &mut s, m, &mut Stick::full());
    let before = m.refused.len();
    assert!(!m.reg_write(m.dmub.regs.byte(d::DMCUB_SCRATCH14).unwrap(), 0) && m.refused[before].contains("while the DMUB runs"));
}
