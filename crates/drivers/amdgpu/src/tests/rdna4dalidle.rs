//! Wave 58 (IN): the join of the step `dal` and the idle path. The idle path starts on the step's two mailbox answers
//! once the step replayed Linux's commit (the trace's mode and watermarks, the p-state switching allowed;
//! `idleseam::of`, read from the state the step keeps), on nothing when the step stopped, an answer is missing or
//! the mode is the firmware's;
//! the two parts write no register in common, so leaving idle (at a flip, a hang, a Reload) cannot undo what the
//! step wrote; the idle event carries both parts' fields once.

use super::rdna4dal::{card, kwins_mode, step, step_quiet};
use crate::rdna4::dalmode::Differ;
use crate::rdna4::dalstate::{Pstate, State, WmSet};
use crate::rdna4::dcnidle::{self, Inputs};
use crate::rdna4::fakedmubring::Knobs;
use crate::rdna4::fakeflippair as fp;
use crate::rdna4::fakeidlerig;
use crate::rdna4::idleseam::{self, Told, Unarmed};
use crate::rdna4::smu14::RESP_OK;
use rdna4_core::dalsmc::msg;
use std::collections::BTreeSet;
use std::vec::Vec;

/// The step on kwin's mode with a commit that told the DMUB nothing: the one state in which it replays Linux's
/// commit in full (the trace's watermarks, the p-state switching allowed).
fn replayed() -> State {
    let mut m = card();
    kwins_mode(&mut m);
    let st = step_quiet(&mut m);
    assert!(st.ran && st.stop.is_none() && st.mode_equal(), "{}", st.describe());
    st
}

#[test]
fn the_idle_path_arms_only_where_the_step_replayed_linuxs_commit() {
    let st = replayed();
    assert_eq!((st.wm, st.pstate), (WmSet::Trace, Pstate::Allowed));
    assert_eq!(idleseam::of(&st), Ok(fakeidlerig::TOLD), "the fake PMFW's GetSmuVersion and GetNumUmcChannels, the trace's");
    let p = fp::pair(|_, _| {}).expect("the pair");
    let i = Inputs { told: idleseam::of(&st), ..fakeidlerig::inputs(&p) };
    let r = fakeidlerig::rig_with(&p, &i, Knobs::trace()).expect("armed on the step's commit");
    assert_eq!((r.plan.smu_version, r.plan.ways), (0x0068_5000, 4));

    // The firmware's mode (the real card's every boot so far): DC's answers came, but no CAB on its pipes.
    let mut m = card();
    let fw = step(&mut m);
    assert!(fw.stop.is_none() && !fw.mode_equal(), "{}", fw.describe());
    assert_eq!(idleseam::of(&fw), Err(Unarmed::Mode));
    let i = Inputs { told: idleseam::of(&fw), ..fakeidlerig::inputs(&p) };
    let (ring, _, _) = fakeidlerig::ring(&p, Knobs::trace()).expect("the ring");
    assert!(dcnidle::plan(&i).is_err_and(|e| e.starts_with("the firmware's mode is not one the step dal could replay")));
    assert!(ring.log().is_empty(), "nothing reached the card: {:?}", ring.log());
    // The VBIOS's self-refresh force, as the trace's first read shows it (row `dal-self-refresh`).
    assert_eq!(fw.self_refresh(), "forced off (0x20001002)");

    // kwin's mode with Linux's own commit, which told the DMUB its FAMS2 config: no replay, no CAB. The shipped trace
    // always holds that commit, so this stop holds on every real boot until dalmode compares the DRR range (row dcn-idle).
    let mut m = card();
    kwins_mode(&mut m);
    let fams = step(&mut m);
    assert!(fams.fams2.is_some() && fams.stop.is_none(), "{}", fams.describe());
    assert_eq!(idleseam::of(&fams), Err(Unarmed::Mode));
}

#[test]
fn a_step_that_stopped_lacks_an_answer_or_did_not_replay_gives_the_idle_path_nothing() {
    let mut m = card();
    m.dal.silent = true;
    let st = step(&mut m);
    assert!(st.stop.is_some());
    assert_eq!(idleseam::of(&st), Err(Unarmed::Stopped), "no answer to GetSmuVersion");
    let p = fp::pair(|_, _| {}).expect("the pair");
    let i = Inputs { told: idleseam::of(&st), ..fakeidlerig::inputs(&p) };
    assert!(dcnidle::plan(&i).is_err_and(|e| e.contains("the display's power messages were not sent")));

    let good = replayed();
    let at = |m: u16| good.sent.iter().position(|s| s.msg == m).expect("sent");
    let mut cases: Vec<(&str, State, Unarmed)> = Vec::new();
    for m in [msg::GET_SMU_VERSION, msg::GET_NUM_UMC_CHANNELS] {
        let mut failed = good.clone();
        failed.sent[at(m)].answer = 0xFF;
        cases.push(("a Failed answer", failed, Unarmed::NoAnswer(m)));
        let mut none = good.clone();
        none.sent[at(m)].value = None;
        cases.push(("an OK without a value", none, Unarmed::NoAnswer(m)));
        let mut gone = good.clone();
        gone.sent.remove(at(m));
        cases.push(("the message not sent", gone, Unarmed::NoAnswer(m)));
    }
    cases.push(("a stop after the answers", State { stop: Some("message 0x8 answered 0xff".into()), ..good.clone() }, Unarmed::Stopped));
    cases.push(("a step that did not run", State::new(), Unarmed::NotRun));
    let differ = |field: &'static str| Differ { field, plane: None, ours: "1481".into(), linux: "1653".into() };
    cases.push(("a mode not the trace's", State { mode: Some(Vec::from([differ("v_total")])), ..good.clone() }, Unarmed::Mode));
    cases.push(("the PMFW's tables not the trace's", State { tables: Some(differ("pmfw")), ..good.clone() }, Unarmed::Mode));
    cases.push(("Linux's commit told the DMUB its FAMS2 config", State { fams2: Some(differ("fams2")), ..good.clone() }, Unarmed::Mode));
    cases.push(("the burst cut short", State { wm: WmSet::Partial, ..good.clone() }, Unarmed::Watermarks(WmSet::Partial)));
    cases.push(("the firmware's watermarks", State { wm: WmSet::Firmware, ..good.clone() }, Unarmed::Watermarks(WmSet::Firmware)));
    cases.push(("the p-state not told", State { pstate: Pstate::NotTold, ..good.clone() }, Unarmed::Pstate(Pstate::NotTold)));
    cases.push(("the p-state disallowed", State { pstate: Pstate::Disallowed, ..good.clone() }, Unarmed::Pstate(Pstate::Disallowed)));
    for (why, st, want) in &cases {
        assert_eq!(idleseam::of(st), Err(*want), "{why}");
        let i = Inputs { told: idleseam::of(st), ..fakeidlerig::inputs(&p) };
        assert!(dcnidle::plan(&i).is_err_and(|e| e == want.words()), "{why}");
    }
    // The answers themselves pass as the PMFW gave them; a channel count of 0 is the plan's to refuse.
    let mut zero = good.clone();
    zero.sent[at(msg::GET_NUM_UMC_CHANNELS)].value = Some(0);
    assert_eq!(idleseam::of(&zero), Ok(Told { umc_channels: 0, ..fakeidlerig::TOLD }));
    assert!(good.sent.iter().filter(|s| s.msg == msg::GET_SMU_VERSION).all(|s| s.answer == RESP_OK));
}

#[test]
fn the_two_parts_write_no_register_in_common() {
    let m = card();
    let burst: BTreeSet<u32> = crate::rdna4::dalwm::burst().expect("the burst").iter().map(|l| l.byte).collect();
    let mailbox = [m.regs.dal_message, m.regs.dal_argument, m.regs.dal_answer];
    let dal: BTreeSet<u32> = burst.iter().copied().chain(mailbox).collect();
    let pl = fakeidlerig::places(0b1111).expect("the places");
    let idle: BTreeSet<u32> = [pl.rptr, pl.wptr, pl.gpint].into_iter().chain(pl.mall).collect();
    assert_eq!(idle.len(), 7);
    assert!(dal.is_disjoint(&idle), "shared: {:x?}", dal.intersection(&idle).collect::<Vec<_>>());
}

#[test]
fn the_idle_event_names_each_field_once() {
    let src = include_str!("../rdna4/livepm.rs");
    let start = src.find("Info, \"gx\", \"rdna4.pm.idle\",").expect("the event");
    let body = &src[start..start + src[start..].find("\"the RX 9070 XT 30 s after").expect("its text")];
    for field in ["dal_pstate", "dal_wm", "dal_mode_equal", "fclk", "dcfclk", "dcn_idle_allowed", "dcn_cab", "dcn_cab_ways", "dcn_allows", "dcn_disallows", "dcn_unguarded", "dcn_state", "dcn", "memclk", "power_w"] {
        let n = body.matches(&std::format!(" {field} = ")).count();
        assert_eq!(n, 1, "{field} {n} times");
    }
    // The idle path is asked after the session's lock went back: the two are never held at once.
    let read = src.find("s.dal.clone()").expect("the session's read");
    let asked = src.find("cardidle::report()").expect("the idle path's");
    assert!(read < asked && asked < start);
    let idle = include_str!("../rdna4/cardidle.rs");
    assert!(idle.contains("told: super::idleseam::of(&s.dal),"), "the real step reads the step dal's answers from the session");
}
