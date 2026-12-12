//! Wave 58 (DS): the boot's step `dal` on the fake card: what Linux's DC tells the PMFW through the display's own
//! mailbox, held against the trace's messages (`linuxseq/dcn/dal-init.txt`, `dal-mode.txt`) message for message;
//! the firmware's mode, which gets none of the mode's messages; kwin's with Linux's commit, which told the DMUB its
//! FAMS2 config and so gets none either; kwin's with a commit that told the DMUB nothing, which gets Linux's commit
//! with the hub's watermarks before the allow; the watermark table; the idle event's words.

use crate::gpucore::disc::parse;
use crate::rdna4::dalstate::{Pstate, Sent, State, WmSet};
use crate::rdna4::dcnfix;
use crate::rdna4::dcnlit::Ctx;
use crate::rdna4::dcnmap::DcnMap;
use crate::rdna4::dalrun::Trace;
use crate::rdna4::guard::Mc;
use crate::rdna4::fakefiles;
use crate::rdna4::fakemodel::{MC_BASE, Model};
use crate::rdna4::{dalmode, dalrun, dalseq};
use rdna4_core::dalsmc::{self, msg};
use rdna4_core::nbreg;
use std::vec::Vec;

/// Where the tests put the watermark table: a page of VRAM outside the picture.
pub(super) const TABLE: u64 = MC_BASE + (300 << 20);

pub(super) fn map(m: &Model) -> DcnMap {
    DcnMap::from_disc(&parse(&m.card.blob).expect("the measured blob parses")).expect("the measured table has a display")
}

/// The card with its secure OS running (the HDP flush remapped, as after the chain).
pub(super) fn card() -> Model {
    fakefiles::warm()
}

/// The step on `m` with Linux's trace, the table at `TABLE`.
pub(super) fn step(m: &mut Model) -> State {
    step_on(m, &Trace::linux().unwrap())
}

/// The step on `m` with `trace`.
pub(super) fn step_on(m: &mut Model, trace: &Trace) -> State {
    let (regs, map) = (m.regs.clone(), map(m));
    let ctx = Ctx { vram_bytes: m.vram_bytes(), mc_base: Some(MC_BASE), gop: Some((0, 2560 * 1440 * 4)) };
    let (memsize, bytes) = (m.regs.memsize, m.vram_bytes());
    dalrun::on_card(&mut Mc { hw: m, base: MC_BASE, bytes }, &regs, &map, ctx, trace, TABLE, (nbreg::REMAPPED_MEM_FLUSH_BYTE, memsize))
}

/// Linux's trace as if its commit had told the DMUB nothing (Linux with FAMS off, amdgpu.dcdebugmask=0x20000): the
/// one trace on which kwin's mode gets the whole commit.
pub(super) fn quiet() -> Trace {
    let mut t = Trace::linux().unwrap();
    t.fams2.clear();
    t
}

/// kwin's mode and the step on a commit that told the DMUB nothing.
pub(super) fn step_quiet(m: &mut Model) -> State {
    step_on(m, &quiet())
}

/// kwin's final mode on the fake display: the trace's display state at the allow in its register file.
pub(super) fn kwins_mode(m: &mut Model) {
    for (_, b, v) in dcnfix::part(dalmode::MODE, "state").unwrap().filter_map(dcnfix::state) {
        m.dcn.regs.insert(b, v);
    }
}

/// The trace's messages folded as `dalseq` folds them: a run of ReturnHardMinStatus is its last one.
fn folded(u: &[dcnfix::Msg]) -> Vec<(u16, u32)> {
    let mut out: Vec<(u16, u32)> = Vec::new();
    for m in u {
        if m.msg == msg::RETURN_HARD_MIN_STATUS && out.last().is_some_and(|l| l.0 == msg::RETURN_HARD_MIN_STATUS) {
            continue;
        }
        out.push((m.msg, m.arg));
    }
    out
}

/// What reached the fake PMFW, the table's address messages as the trace names them (Linux's GART address).
fn reached(m: &Model, unit: &[dcnfix::Msg]) -> Vec<(u16, u32)> {
    let addr = |n: u16| unit.iter().find(|u| u.msg == n).map(|u| u.arg).unwrap();
    m.dal.messages.iter().map(|(n, a, _)| match *n {
        msg::SET_DAL_DRAM_ADDR_HIGH | msg::SET_DAL_DRAM_ADDR_LOW => (*n, addr(*n)),
        _ => (*n, *a),
    }).collect()
}

/// On the firmware's mode (the fake's CVT-RB 60 Hz, ARGB8888, one pipe, no DSC) the PMFW gets DC's questions, the
/// watermark table and NumOfDisplays 1, Linux's messages in Linux's order, and nothing that carries a mode: no
/// hard minimum, no Active/IdleUclkFclk, no p-state switch, no hub write.
#[test]
fn the_firmwares_mode_gets_only_the_messages_without_a_mode() {
    let mut m = card();
    let st = step(&mut m);
    let unit = dalseq::unit(false).unwrap();
    assert_eq!(reached(&m, &unit), folded(&unit));
    assert_eq!(unit.len(), 35 + 3 + 1);
    assert_eq!(unit.last().map(|u| (u.msg, u.arg)), Some((msg::NUM_OF_DISPLAYS, 1)));
    assert!(!st.mode_equal() && st.stop.is_none() && st.tables.is_none(), "{}", st.describe());
    assert_eq!((st.pstate, st.wm, st.hub_writes), (Pstate::NotTold, WmSet::Firmware, 0));
    assert!(m.dal.hub_writes.is_empty() && m.dal.refused.is_empty() && m.refused.is_empty(), "{:?} {:?}", m.dal.refused, m.refused);
    for never in [msg::SET_HARD_MIN_BY_FREQ, msg::ACTIVE_UCLK_FCLK, msg::IDLE_UCLK_FCLK, msg::SET_UCLK_PSTATE_ALLOW, msg::SET_MIN_DEEP_SLEEP_DCFCLK, msg::RETURN_HARD_MIN_STATUS] {
        assert!(m.dal.messages.iter().all(|(n, _, _)| *n != never), "{never:#x} went on the firmware's mode");
    }
    assert!(st.seq.starts_with("linuxseq dal: equal: 39 messages"), "{}", st.seq);
    // Every message went through the gate as Linux sends it: each answered as the trace answered.
    assert!(m.dal.messages.iter().zip(unit.iter()).all(|((_, _, a), u)| *a == u.answer));
}

/// kwin's mode with Linux's own commit: it told the DMUB its FAMS2 config twice (prepare and optimize), whose bytes
/// are dml2's and in memory. The step sends none of the mode's messages, writes no hub register, and the line names
/// the DMUB's part with the trace's load lines.
#[test]
fn kwins_mode_with_linuxs_fams2_commit_gets_only_the_messages_without_a_mode() {
    let mut m = card();
    kwins_mode(&mut m);
    let st = step(&mut m);
    assert!(st.mode.as_ref().is_some_and(Vec::is_empty), "the mode is the trace's: {}", st.describe());
    assert!(!st.mode_equal() && st.stop.is_none(), "{}", st.describe());
    let unit = dalseq::unit(false).unwrap();
    assert_eq!(reached(&m, &unit), folded(&unit));
    assert_eq!((st.pstate, st.wm, st.hub_writes), (Pstate::NotTold, WmSet::Firmware, 0));
    assert!(m.dal.hub_writes.is_empty() && m.dal.refused.is_empty());
    assert_eq!(dalmode::words(&st.differs()), "fams2=none/2 DMUB commands (load 25494,26497)");
}

/// On kwin's mode, with a commit that told the DMUB nothing, the PMFW gets Linux's commit of the plane: the prepare
/// (UCLK held at its top, the p-state switch off), the hub's whole burst, then SetUclkPstateAllow 1 as the first
/// message after it and the optimize.
#[test]
fn kwins_mode_gets_linuxs_commit_with_the_watermarks_before_the_allow() {
    for pending in [0, 1, 4] {
        let mut m = card();
        kwins_mode(&mut m);
        m.dal.pending = pending;
        let st = step_quiet(&mut m);
        let unit = dalseq::unit(true).unwrap();
        let mut got = reached(&m, &unit);
        got.dedup_by(|a, b| a.0 == msg::RETURN_HARD_MIN_STATUS && b.0 == msg::RETURN_HARD_MIN_STATUS);
        assert_eq!(got, folded(&unit), "pending {pending}");
        assert!(st.mode_equal() && st.stop.is_none(), "{}", st.describe());
        assert_eq!((st.pstate, st.wm, st.hub_writes), (Pstate::Allowed, WmSet::Trace, 43));
        assert!(m.dal.watermarks_in_place() && m.dal.refused.is_empty() && m.refused.is_empty(), "{:?}", m.dal.refused);
        assert!(st.seq.starts_with("linuxseq dal: equal: 56 messages"), "{}", st.seq);
        // Order on the bus: SetUclkPstateAllow 0, then every hub write, then SetUclkPstateAllow 1.
        let at = |b: u32, v: u32| m.writes.iter().position(|w| *w == (b, v)).unwrap();
        let hub: Vec<usize> = m.dal.hub_writes.iter().map(|w| m.writes.iter().position(|x| x == w).unwrap()).collect();
        let allow: Vec<usize> = m.writes.iter().enumerate().filter(|(_, w)| **w == (m.regs.dal_message, u32::from(msg::SET_UCLK_PSTATE_ALLOW))).map(|(i, _)| i).collect();
        assert_eq!(allow.len(), 2);
        assert!(allow[0] < hub[0] && hub.iter().all(|h| *h < allow[1]), "the burst lies between the disallow and the allow");
        assert!(at(m.regs.dal_argument, 1) < allow[1]);
    }
}

/// The table: Linux's 112 bytes at the page the step made, flushed through HDP, named by SetDalDramAddrHigh and
/// Low; the PMFW's transfer of it is TransferTableDram2Smu 2.
#[test]
fn the_watermark_table_is_linuxs_at_the_address_named() {
    let mut m = card();
    let st = step(&mut m);
    let mut t = [0u8; dalsmc::WM_TABLE_BYTES];
    m.vram_peek(TABLE - MC_BASE, &mut t);
    assert_eq!(t, dalsmc::wm_table());
    let addr: Vec<(u16, u32)> = m.dal.messages.iter().filter(|(n, _, _)| (5..=8).contains(n)).map(|(n, a, _)| (*n, *a)).collect();
    assert_eq!(addr, [(msg::SET_DAL_DRAM_ADDR_HIGH, (TABLE >> 32) as u32), (msg::SET_DAL_DRAM_ADDR_LOW, TABLE as u32), (msg::TRANSFER_TABLE_DRAM2SMU, dalsmc::TABLE_WATERMARKS)]);
    assert!(st.sent.iter().any(|s| *s == Sent { msg: msg::TRANSFER_TABLE_DRAM2SMU, arg: 2, answer: 1, value: None }));
    assert!(m.flushes > 0);
}

/// The idle event says what the display told the PMFW: the p-state switch and the watermarks in force.
#[test]
fn the_idle_event_carries_the_pstate_and_the_watermarks() {
    use crate::rdna4::livepm;
    let mut m = card();
    kwins_mode(&mut m);
    let st = step_quiet(&mut m);
    let metrics = rdna4_core::metrics14::parse_metrics(&[0u8; rdna4_core::metrics14::METRICS_BYTES]).unwrap();
    let g = crate::rdna4::gfxoff::GfxOff::new();
    let t = livepm::idle_text(&metrics, &g.report(), None, [0, 0], &st);
    assert!(t.ends_with("uclk p-state allowed, watermarks the trace's (kwin's final mode)"), "{t}");
    let t = livepm::idle_text(&metrics, &g.report(), None, [0, 0], &State::new());
    assert!(t.ends_with("uclk p-state not told, watermarks the firmware's"), "{t}");
    assert!(st.pstate == Pstate::Allowed && st.wm == WmSet::Trace);
}

/// refuse::DAL_PINNED is the fixture's clock floors, both ways: every SetHardMinByFreq, SetMinDeepSleepDcfclk,
/// ActiveUclkFclk and IdleUclkFclk the trace's commit sends is pinned, and every pinned value is one it sends.
#[test]
fn the_pinned_clock_floors_are_the_traces() {
    let floors = [msg::SET_HARD_MIN_BY_FREQ, msg::SET_MIN_DEEP_SLEEP_DCFCLK, msg::ACTIVE_UCLK_FCLK, msg::IDLE_UCLK_FCLK];
    let mut sent: Vec<(u16, u32)> = dalseq::unit(true).unwrap().iter().filter(|m| floors.contains(&m.msg)).map(|m| (m.msg, m.arg)).collect();
    sent.sort_unstable();
    sent.dedup();
    let mut pinned: Vec<(u16, u32)> = rdna4_core::refuse::DAL_PINNED.iter().map(|p| (p.0, p.1)).collect();
    pinned.sort_unstable();
    assert_eq!(sent, pinned);
}
