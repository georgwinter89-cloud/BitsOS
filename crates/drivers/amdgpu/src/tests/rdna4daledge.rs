//! Wave 58 (DS): the step `dal` when the PMFW or the card does not answer as Linux's did: it stops, sends nothing
//! more, says why in one line, and leaves the hub as it was; the guard refuses and counts what is not the step's.

use super::rdna4dal::{TABLE, card, kwins_mode, map, step, step_quiet};
use crate::gpucore::psp::Hw;
use crate::rdna4::dalsend::DalHw;
use crate::rdna4::fakemodel::MC_BASE;
use crate::rdna4::guard::Mc;
use crate::rdna4::dalstate::{Pstate, WmSet};
use rdna4_core::dalgate::{Gate, Step, Want};
use rdna4_core::dalsmc::{self, msg};
use std::vec;
use std::vec::Vec;

fn sent(m: &crate::rdna4::fakemodel::Model) -> Vec<u16> {
    m.dal.messages.iter().map(|x| x.0).collect()
}

/// A PMFW that never answers: the first question goes, its answer is waited for Linux's 200001 reads 10 us apart,
/// and nothing more is sent.
#[test]
fn no_answer_ends_the_step_after_linuxs_wait() {
    let mut m = card();
    m.dal.silent = true;
    let before = m.card.now_us;
    let st = step(&mut m);
    assert_eq!(sent(&m), [msg::GET_SMU_VERSION]);
    assert_eq!(st.stop.as_deref(), Some("message 0x2: no answer within Linux's 200001 reads 10 us apart"));
    assert!(m.card.now_us - before >= 2_000_000, "Linux's 2 s");
    assert_eq!((st.pstate, st.wm, st.hub_writes), (Pstate::NotTold, WmSet::Firmware, 0));
}

/// Failed to everything: the questions' first answer is not the trace's (the tables count as not), and the first
/// message that changes something ends the step.
#[test]
fn a_failed_message_ends_the_step() {
    let mut m = card();
    kwins_mode(&mut m);
    m.dal.hostile = Some(0xFF);
    let st = step(&mut m);
    assert_eq!(sent(&m), [msg::GET_SMU_VERSION, msg::SET_DAL_DRAM_ADDR_HIGH]);
    assert_eq!(st.stop.as_deref(), Some("message 0x5 answered 0xff, not the trace's"));
    assert!(st.tables.is_some() && !st.mode_equal());
}

/// All ones in the answer register: a card that does not answer. Nothing is sent after it.
#[test]
fn all_ones_is_a_card_that_does_not_answer() {
    let mut m = card();
    m.dal.hostile = Some(u32::MAX);
    let st = step(&mut m);
    assert_eq!(sent(&m), [msg::GET_SMU_VERSION]);
    let want = std::format!("the register at BAR5 byte {:#x} did not answer (all ones or a failed read): the card does not answer", m.regs.dal_answer);
    assert_eq!(st.stop.as_deref(), Some(want.as_str()));
}

/// An answer code Linux takes for a hung PMFW (0xFB) left in the answer register: the next message is not sent.
#[test]
fn a_hung_code_sends_nothing_more() {
    let mut m = card();
    m.dal.hostile = Some(0xFB);
    let st = step(&mut m);
    assert_eq!(sent(&m), [msg::GET_SMU_VERSION]);
    assert_eq!(st.stop.as_deref(), Some("the display mailbox's answer register holds 0xfb, which Linux takes for a hung PMFW: nothing was sent"));
}

/// UCLK's hard minimum never in force: ReturnHardMinStatus again every 500 us until Linux's 1 s, then the step
/// stops before the p-state switch is touched.
#[test]
fn a_hard_minimum_never_in_force_stops_at_linuxs_second() {
    let mut m = card();
    kwins_mode(&mut m);
    m.dal.pending = u32::MAX;
    let before = m.card.now_us;
    let st = step_quiet(&mut m);
    assert_eq!(st.stop.as_deref(), Some("the hard minimum of clock 2 was not in force after Linux's 1000000 us of ReturnHardMinStatus"));
    let status = m.dal.messages.iter().filter(|x| x.0 == msg::RETURN_HARD_MIN_STATUS).count();
    assert!((1900..2000).contains(&status), "{status} statuses");
    assert!(m.card.now_us - before >= 1_000_000);
    assert!(!sent(&m).contains(&msg::SET_UCLK_PSTATE_ALLOW) && m.dal.hub_writes.is_empty());
    assert_eq!(st.pstate, Pstate::NotTold);
}

/// The trace's 72 reads before the table's answer change nothing: the wait is the PMFW's.
#[test]
fn a_slow_answer_is_waited_for() {
    let mut m = card();
    kwins_mode(&mut m);
    m.dal.answer_after = 72;
    let st = step_quiet(&mut m);
    assert!(st.stop.is_none() && st.pstate == Pstate::Allowed && st.seq.starts_with("linuxseq dal: equal"), "{}", st.describe());
}

/// The guard: a message on the never list, a register the step does not reach, memory other than the table, a
/// hub write outside the gate's hub step: each refused and counted, nothing reaches the card.
#[test]
fn the_guard_refuses_and_counts() {
    let mut m = card();
    let regs = m.regs.clone();
    let burst = crate::rdna4::dalwm::burst().unwrap();
    let hub = burst[0];
    let writes = m.writes.len();
    let bytes = m.vram_bytes();
    let mut mc = Mc { hw: &mut m, base: MC_BASE, bytes };
    let mut d = DalHw::new(&mut mc, &regs, burst, Some(TABLE), (rdna4_core::nbreg::REMAPPED_MEM_FLUSH_BYTE, regs.memsize));
    d.open(Gate::new(vec![Step::Send(Want::new(msg::NUM_OF_DISPLAYS, 1, 1))]).unwrap());
    assert!(!d.reg_write(regs.dal_message, 0x0A));
    assert!(!d.reg_write(regs.smu_message, 0x28), "the driver's mailbox is no register of this step");
    assert!(!d.reg_write(hub.byte, hub.value), "a hub write outside the hub's step");
    assert!(!d.mem_write(TABLE, &[1u8; dalsmc::WM_TABLE_BYTES]));
    assert!(!d.mem_write(TABLE + 4096, &dalsmc::wm_table()));
    assert!(!d.reg_write(rdna4_core::nbreg::REMAPPED_MEM_FLUSH_BYTE, 0), "no flush before the table");
    assert!(d.reg_read(regs.dal_argument).is_none(), "the argument only where Linux reads it");
    assert_eq!(d.refusals, 7);
    drop(d);
    drop(mc);
    assert_eq!(m.writes.len(), writes, "nothing reached the card");
}

/// The fake PMFW holds to Linux's order on its own: SetUclkPstateAllow 1 with the hub's firmware watermarks is
/// refused (a prerequisite), whoever sends it.
#[test]
fn the_fake_pmfw_refuses_the_allow_without_the_watermarks() {
    let mut m = card();
    for (b, v) in [(m.regs.dal_answer, 0), (m.regs.dal_argument, 1), (m.regs.dal_message, u32::from(msg::SET_UCLK_PSTATE_ALLOW))] {
        assert!(m.reg_write(b, v));
    }
    let (b, _) = (m.regs.dal_answer, 0);
    let _ = m.reg_read(b);
    assert_eq!(m.reg_read(b), Some(0xFD));
    assert!(m.dal.refused.iter().any(|r| r.contains("watermarks")), "{:?}", m.dal.refused);
}

/// A PMFW that answers every message at once and never sets UCLK's bit: no read waits, so Linux's own sum would stay
/// 0 and its loop would never end. Every status again comes 500 us after the last, so Linux's 1 s ends it.
#[test]
fn an_instant_pmfw_without_the_bit_stops_at_linuxs_second() {
    let mut m = card();
    kwins_mode(&mut m);
    (m.dal.answer_after, m.dal.pending) = (0, u32::MAX);
    let before = m.card.now_us;
    let st = step_quiet(&mut m);
    assert_eq!(st.stop.as_deref(), Some("the hard minimum of clock 2 was not in force after Linux's 1000000 us of ReturnHardMinStatus"));
    let status = m.dal.messages.iter().filter(|x| x.0 == msg::RETURN_HARD_MIN_STATUS).count();
    assert!((1990..=2010).contains(&status), "{status} statuses");
    assert!(m.card.now_us - before >= 1_000_000);
    assert!(!sent(&m).contains(&msg::IDLE_UCLK_FCLK) && m.dal.hub_writes.is_empty());
}

/// Two lit timing generators where the trace's commit names one display: NumOfDisplays is not sent (its count would
/// be a guess), the step stops after the table with that reason.
#[test]
fn two_lit_timing_generators_get_no_display_count() {
    let mut m = card();
    let map = map(&m);
    let b = map.byte(crate::rdna4::dcnmap::inst::OTG_CONTROL[0]).unwrap();
    let on = m.dcn.regs[&b];
    m.dcn.set(&map, crate::rdna4::dcnmap::inst::OTG_CONTROL[1], on);
    let st = step(&mut m);
    assert_eq!(st.stop.as_deref(), Some("2 timing generators lit, the trace's commit names 1: NumOfDisplays is not sent"));
    assert!(!sent(&m).contains(&msg::NUM_OF_DISPLAYS));
    assert_eq!(sent(&m).last(), Some(&msg::TRANSFER_TABLE_DRAM2SMU), "nothing after the table");
}

/// A hub write the card does not take, part way into the burst: the watermarks are partly the trace's, the step
/// says how far it came and what stays, and SetUclkPstateAllow 1 never goes. A loss at the first write leaves the
/// firmware's.
#[test]
fn a_hub_write_lost_in_the_burst_leaves_partial_watermarks_and_no_allow() {
    for (at, wm, left) in [(10usize, WmSet::Partial, "partly the trace's"), (0, WmSet::Firmware, "the firmware's")] {
        let mut m = card();
        kwins_mode(&mut m);
        m.dal.hub_refuse_at = Some(at);
        let st = step_quiet(&mut m);
        assert_eq!((st.wm, st.hub_writes as usize, st.pstate), (wm, at, Pstate::Disallowed), "{}", st.describe());
        let why = st.stop.clone().unwrap();
        let want = std::format!("after {at} of the burst's 43 writes: the hub runs on {left} watermarks, the memory's p-state switching stays disallowed");
        assert!(why.ends_with(&want), "{why}");
        assert_eq!(m.dal.messages.iter().filter(|x| x.0 == msg::SET_UCLK_PSTATE_ALLOW).map(|x| x.1).collect::<Vec<_>>(), [0], "only the prepare's disallow");
        assert!(st.describe().contains(st.wm.name()));
    }
}

/// The guard, rule by rule: each access below is refused by exactly one rule and reaches nothing.
#[test]
fn the_guard_refuses_each_rule_on_its_own() {
    let mut m = card();
    let regs = m.regs.clone();
    let burst = crate::rdna4::dalwm::burst().unwrap();
    let first = burst[0];
    assert!(first.write, "the burst begins with a watermark's write");
    let flush = (rdna4_core::nbreg::REMAPPED_MEM_FLUSH_BYTE, regs.memsize);
    let writes = m.writes.len();
    let bytes = m.vram_bytes();
    let mut mc = Mc { hw: &mut m, base: MC_BASE, bytes };
    let mut d = DalHw::new(&mut mc, &regs, burst, Some(TABLE), flush);
    d.open(Gate::new(vec![Step::Hub, Step::Send(Want::new(msg::SET_UCLK_PSTATE_ALLOW, 1, 1))]).unwrap());
    assert!(!d.reg_write(first.byte, first.value + 1));
    assert_eq!((d.refusals, d.refused), (1, Some("not the burst's value for the hub's register (the trace's)")));
    assert!(d.reg_read(first.byte).is_none(), "a read where the burst's next line is a write");
    assert_eq!(d.refusals, 2);
    assert!(d.mem_write(TABLE, &dalsmc::wm_table()), "the one table write");
    assert!(!d.mem_write(TABLE, &dalsmc::wm_table()), "a second table write");
    assert_eq!(d.refusals, 3);
    assert!(!d.reg_write(flush.0, 1), "the flush register takes 0 only");
    assert_eq!(d.refusals, 4);
    let at = d.refusals;
    assert!(d.reg_write(flush.0, 0) && d.reg_read(flush.1).is_some(), "the flush after the table");
    assert!(d.reg_write(first.byte, first.value), "the burst's own value");
    assert_eq!(d.refusals, at);
    drop(d);
    drop(mc);
    assert_eq!(m.writes.len(), writes + 2, "only the flush and the burst's first write reached the card");
}

/// At the burst's next line the guard holds the register too, not only the value: the next line's value written to
/// another hub register, or a read of another hub register where the next line is a read, is refused and counted,
/// and nothing reaches the card.
#[test]
fn the_guard_refuses_another_hub_register_at_the_bursts_next_line() {
    let mut m = card();
    let regs = m.regs.clone();
    let burst = crate::rdna4::dalwm::burst().unwrap();
    let w = *burst.iter().find(|l| l.write).expect("a write in the burst");
    let r = *burst.iter().find(|l| !l.write && l.byte != w.byte).expect("a read of another register in the burst");
    let other = *burst.iter().find(|l| l.byte != w.byte && l.byte != r.byte).expect("a third hub register");
    let flush = (rdna4_core::nbreg::REMAPPED_MEM_FLUSH_BYTE, regs.memsize);
    let writes = m.writes.len();
    let bytes = m.vram_bytes();
    let mut mc = Mc { hw: &mut m, base: MC_BASE, bytes };
    // A burst of the read, then the write, with the third register in it (so all three are the hub's).
    let mut d = DalHw::new(&mut mc, &regs, vec![r, w, other], Some(TABLE), flush);
    d.open(Gate::new(vec![Step::Hub, Step::Send(Want::new(msg::SET_UCLK_PSTATE_ALLOW, 1, 1))]).unwrap());
    assert!(d.reg_read(w.byte).is_none() && d.reg_read(other.byte).is_none(), "a read of another hub register at the next read");
    assert_eq!((d.refusals, d.refused), (2, Some("a read of the hub out of the burst's order")));
    assert!(d.reg_read(r.byte).is_some(), "the burst's own read");
    let v = d.hub_value(&w).unwrap();
    assert!(!d.reg_write(other.byte, v) && !d.reg_write(r.byte, v), "the next write's value to another hub register");
    assert_eq!(d.refusals, 4);
    assert!(d.reg_write(w.byte, v), "the burst's own write");
    assert_eq!(d.refusals, 4);
    drop(d);
    drop(mc);
    assert_eq!(m.writes.len(), writes + 1, "only the burst's own write reached the card");
}

/// The PMFW answers OK, with a value, where the trace shows Failed (a PMFW with DC-mode limits): DC's questions end
/// there with its value read as Linux reads it, the tables count as not the trace's, and the table and
/// NumOfDisplays still go.
#[test]
fn an_ok_where_the_trace_failed_ends_the_questions_and_the_step_goes_on() {
    let mut m = card();
    *m.dal.answers.get_mut(&(msg::GET_DC_MODE_MAX_DPM_FREQ, 0x0009_0000)).unwrap() = (1, Some(1200));
    let st = step(&mut m);
    assert!(st.stop.is_none() && m.dal.refused.is_empty(), "{} {:?}", st.describe(), m.dal.refused);
    let t = st.tables.clone().unwrap();
    assert_eq!((t.field, t.ours.as_str(), t.linux.as_str()), ("pmfw", "0xc(0x90000) answered 0x1", "0xff"));
    let asked = sent(&m);
    let at = m.dal.messages.iter().position(|x| (x.0, x.1) == (msg::GET_DC_MODE_MAX_DPM_FREQ, 0x0009_0000)).unwrap();
    assert_eq!(asked[at + 1..], [msg::SET_DAL_DRAM_ADDR_HIGH, msg::SET_DAL_DRAM_ADDR_LOW, msg::TRANSFER_TABLE_DRAM2SMU, msg::NUM_OF_DISPLAYS]);
    assert_eq!(st.sent[at], crate::rdna4::dalstate::Sent { msg: msg::GET_DC_MODE_MAX_DPM_FREQ, arg: 0x0009_0000, answer: 1, value: Some(1200) });
}

