//! Wave 58 (DS): the boot's step `dal`, after the flip and before the power management's thread (`cardup`): what
//! Linux's DC tells the PMFW through the display's own mailbox, in Linux's order and with Linux's arguments as the
//! trace shows them (plan/spec/gpu-rdna4.md section 6, "The display's word to the power controller"):
//!
//! 1. DC's `init_clocks` (dcn401_clk_mgr.c:217-313): the versions and every clock table, questions only. Each
//!    answer is held against the trace's; at the first that differs the questions end (Linux's next one would
//!    depend on it) and the tables count as not the trace's;
//! 2. the watermark table (`dcn401_notify_wm_ranges`, :1366-1390): 112 bytes in a VRAM object of the runtime, the HDP
//!    flush, SetDalDramAddrHigh and Low with its MC address, TransferTableDram2Smu 2;
//! 3. with the firmware's mode equal to the trace's, the tables the trace's (`dalmode`) and a commit that told the
//!    DMUB nothing (no FAMS2 config: its bytes are dml2's and in memory, which no trace shows; `dalseq::fams2`): the
//!    plane's commit as Linux made it (dal-mode.txt: `prepare`, the hub's burst, `optimize`), the burst before
//!    SetUclkPstateAllow 1; otherwise only NumOfDisplays (the count of lit timing generators, when it is the trace's
//!    1) and one plain line naming what differs: stop instead of guess (Georg 25.11.).
//!
//! Stricter than Linux, which goes on after a message that failed: no answer, an answer that is not the trace's
//! for a message that changes something, or a refused access ends the step; nothing more is sent, one line says
//! why, and the desktop goes on (the step is never a stop of the boot). Nothing here touches GC, so no GFXOFF hold
//! is needed (and the thread that allows GFXOFF starts after it).

use super::dalmode::{self, Differ, PipeReg};
use super::dalsend::DalHw;
use super::dalseq;
use super::dalstate::{Pstate, Sent, State, WmSet};
use super::dcnfix::{self, Msg};
use super::dcnlit::Lit;
use super::dcnmap::DcnMap;
use super::regs14::Regs14;
use super::smu14::{self, Line, Mailbox, SmuStop};
use crate::gpucore::psp::Hw;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use rdna4_core::dalgate::{Gate, Step, Want};
use rdna4_core::dalsmc::{self, msg};

/// The trace's parts the step stands on (`linuxseq/dcn/dal-init.txt`, `dal-mode.txt`).
pub struct Trace {
    pub clocks: Vec<Msg>,
    pub table: Vec<Msg>,
    /// What follows the table with the trace's mode, and without it.
    pub equal: Vec<Msg>,
    pub unequal: Vec<Msg>,
    pub burst: Vec<dcnfix::Line<'static>>,
    /// The display's state at the allow (BAR5 byte, value) and its registers of each pipe.
    pub state: BTreeMap<u32, u32>,
    pub pipe: Vec<PipeReg>,
    /// The DMUB's commands of the commit, by load line (`dalseq::fams2`).
    pub fams2: Vec<u32>,
}

impl Trace {
    /// Linux's trace of this card, as the fixtures hold it.
    pub fn linux() -> Result<Trace, String> {
        let (clocks, table) = (dalseq::msgs(dalseq::INIT, "init_clocks")?, dalseq::msgs(dalseq::INIT, "wm_table")?);
        let head = clocks.len() + table.len();
        let (equal, unequal) = (dalseq::unit(true)?.split_off(head), dalseq::unit(false)?.split_off(head));
        let (state, pipe, fams2) = (dalmode::trace_state()?, dalmode::pipe_regs()?, dalseq::fams2()?);
        Ok(Trace { clocks, table, equal, unequal, burst: super::dalwm::burst()?, state, pipe, fams2 })
    }
}

/// What the step stands on.
pub struct Plan<'a> {
    /// The display as BitsOS read it now (the take-over's reads).
    pub ours: &'a Lit,
    /// The card's reads of the trace's per-pipe registers, in `Trace::pipe`'s order.
    pub pipe: &'a [Option<u32>],
    pub map: &'a DcnMap,
    pub trace: &'a Trace,
    /// The watermark table's MC address: a VRAM object of the runtime, page aligned.
    pub table_mc: u64,
    /// The HDP flush's register and the memory size behind it.
    pub flush: (u32, u32),
    /// DCHUBBUB_ARB_DRAM_STATE_CNTL as read before the step (row `dal-self-refresh`).
    pub dram_state: Option<u32>,
}

/// The trace's script of `msgs`: each message with the trace's answer, a run of ReturnHardMinStatus as one
/// step waiting for the clock the message before it named, the hub's burst right before SetUclkPstateAllow 1.
fn script(msgs: &[Msg], table_mc: u64) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    let mut before: Option<&Msg> = None;
    for m in msgs {
        if dalseq::in_run(before.map(|b| b.msg), m.msg) {
            continue;
        }
        if m.msg == msg::SET_UCLK_PSTATE_ALLOW && m.arg == 1 {
            out.push(Step::Hub);
        }
        let until = dalseq::until(before.map(|b| (b.msg, b.arg)), m.msg);
        // The status's answer code is OK; its value is the PMFW's to give until the bit is set.
        out.push(Step::Send(Want { msg: m.msg, arg: dalseq::arg_here(m.msg, m.arg, table_mc), answer: m.answer, until }));
        before = Some(m);
    }
    out
}

fn stopped(st: &mut State, why: String) {
    klog::event!(Warn, "gx", "rdna4.dal.stopped", why = why.as_str(); "the display's word to the power controller stopped: nothing more is sent, the desktop goes on");
    st.stop = Some(why);
}

fn plain(e: SmuStop, g: Option<&Gate>, d: &DalHw) -> String {
    match e {
        SmuStop::Busy { .. } => String::from("the display mailbox's answer register never read as answered before a message: nothing was sent"),
        SmuStop::Hung { value } => format!("the display mailbox's answer register holds {value:#x}, which Linux takes for a hung PMFW: nothing was sent"),
        SmuStop::Timeout { msg } => format!("message {msg:#x}: no answer within Linux's {} reads 10 us apart", dalsmc::WAIT_READS),
        SmuStop::Answer { msg, code } if g.and_then(|g| g.ended).is_some() => format!("message {msg:#x} answered {code:#x}, not the trace's"),
        SmuStop::Answer { msg, code } => format!("message {msg:#x} answered {code:#x}"),
        SmuStop::Refused { .. } => format!("refused by the step's guard ({})", d.refused.unwrap_or("?")),
        SmuStop::Gone { byte } => format!("the register at BAR5 byte {byte:#x} did not answer (all ones or a failed read): the card does not answer"),
        SmuStop::NotRunning { flags } => format!("the PMFW does not run (flags {flags:#x})"),
    }
}

/// Runs one gate's script on `d`; Err with the plain reason when it stopped. `trace`: DC's questions, held answer
/// for answer against the trace's lines; the script ends at the first that differs (Linux's next one would depend
/// on it), the tables then count as not the trace's.
fn run_script(d: &mut DalHw, regs: &Regs14, st: &mut State, steps: Vec<Step>, trace: Option<&[Msg]>) -> Result<(), String> {
    let gate = Gate::new(steps).map_err(|e| format!("the script itself was refused: {e}"))?;
    d.open(gate);
    let mb = Mailbox::dal(regs);
    let mut line = Line::default();
    // DC's hard-minimum wait (dcn401_smu_wait_hard_min_status): the waits of the status messages summed, and whether
    // the last status came without the clock's bit.
    let (mut waited, mut again) = (0u64, false);
    let mut questions = trace.map(|t| t.iter());
    loop {
        let Some(step) = d.gate().map(Gate::next) else { return Err(String::from("no gate")) };
        match step {
            Step::End => break,
            Step::Hub => {
                let total = d.burst_writes();
                while let Some(l) = d.hub_next() {
                    let ok = if l.write {
                        match d.hub_value(&l) {
                            Ok(v) => d.reg_write(l.byte, v),
                            Err(why) => d.refuse(why, l.byte, l.value),
                        }
                    } else {
                        d.reg_read(l.byte).is_some()
                    };
                    if !ok {
                        st.wm = if st.hub_writes == 0 { WmSet::Firmware } else { WmSet::Partial };
                        let why = d.refused.unwrap_or("the card did not take it");
                        return Err(format!(
                            "the hub's {} was not {} ({why}) after {} of the burst's {total} writes: the hub runs on {} watermarks, the memory's p-state switching stays {}",
                            l.name,
                            if l.write { "written" } else { "read" },
                            st.hub_writes,
                            if st.hub_writes == 0 { "the firmware's" } else { "partly the trace's" },
                            st.pstate.name()
                        ));
                    }
                    st.hub_writes += u32::from(l.write);
                }
                if !(d.burst_done() && d.gate_mut().is_some_and(Gate::hub_in_place)) {
                    return Err(String::from("the hub's burst did not end at its step"));
                }
                st.wm = WmSet::Trace;
            }
            Step::Send(w) => {
                // Linux waits 500 us before a status again only once some wait was summed (`total_delay_us > 0`):
                // a PMFW that answers at once and never sets the bit would hold it there for good. Here every status
                // again comes after Linux's 500 us, so its 1 s ends the wait whatever the PMFW's timing.
                if w.until.is_some() && again {
                    d.delay_us(dalsmc::HARD_MIN_RETRY_US);
                    waited += dalsmc::HARD_MIN_RETRY_US;
                }
                line.waited_us = 0;
                let out = smu14::send_on(d, &mb, &mut line, w.msg, w.arg, dalsmc::wants_value(w.msg));
                let (code, value) = match out {
                    Ok(v) => (smu14::RESP_OK, v),
                    Err(SmuStop::Answer { code, .. }) => (code, None),
                    Err(e) => return Err(plain(e, d.gate(), d)),
                };
                st.sent.push(Sent { msg: w.msg, arg: w.arg, answer: code, value });
                if w.msg == msg::SET_UCLK_PSTATE_ALLOW && code == smu14::RESP_OK {
                    st.pstate = if w.arg == 1 { Pstate::Allowed } else { Pstate::Disallowed };
                }
                if let Some(a) = d.gate().and_then(|g| g.ended) {
                    if trace.is_some() {
                        st.tables = Some(Differ { field: "pmfw", plane: None, ours: format!("{:#x}({:#x}) answered {:#x}", a.msg, w.arg, a.code), linux: format!("{:#x}", w.answer) });
                        return Ok(());
                    }
                    return Err(plain(SmuStop::Answer { msg: a.msg, code: a.code }, d.gate(), d));
                }
                match (w.until, questions.as_mut()) {
                    (Some(clk), _) => {
                        waited += line.waited_us;
                        again = !value.is_some_and(|v| dalsmc::hard_min_done(v, clk));
                        if !again {
                            waited = 0;
                        } else if waited >= dalsmc::HARD_MIN_WAIT_US {
                            return Err(format!("the hard minimum of clock {clk} was not in force after Linux's {} us of ReturnHardMinStatus", dalsmc::HARD_MIN_WAIT_US));
                        }
                    }
                    (None, Some(lines)) => {
                        let trace = lines.next().filter(|m| (m.msg, m.arg) == (w.msg, w.arg)).ok_or("DC's questions out of step with the trace's lines")?.value;
                        if value != trace {
                            st.tables = Some(Differ { field: "pmfw", plane: None, ours: format!("{:#x}({:#x})={}", w.msg, w.arg, show(value)), linux: show(trace) });
                            return Ok(());
                        }
                    }
                    (None, None) => {}
                }
            }
        }
    }
    Ok(())
}

fn show(v: Option<u32>) -> String {
    v.map_or(String::from("-"), |v| format!("{v:#x}"))
}

/// The number of timing generators the firmware lit.
pub fn displays(lit: &Lit) -> u32 {
    (0..4).filter(|k| lit.otg[*k].enabled() == Ok(true)).count() as u32
}

/// The step on `hw` (the card behind `DalHw`): what it told, for the session.
pub fn run(hw: &mut dyn Hw, regs: &Regs14, p: Plan) -> State {
    let mut st = State { ran: true, dram_state: p.dram_state, ..State::new() };
    let t = p.trace;
    let linux = Box::new(dalmode::lit_of(&t.state, p.map));
    st.mode = Some(dalmode::compare(p.ours, p.pipe, &linux, &t.pipe));
    if !t.fams2.is_empty() {
        let at: Vec<String> = t.fams2.iter().map(|l| format!("{l}")).collect();
        st.fams2 = Some(Differ { field: "fams2", plane: None, ours: String::from("none"), linux: format!("{} DMUB commands (load {})", at.len(), at.join(",")) });
    }
    let mut d = DalHw::new(hw, regs, t.burst.clone(), Some(p.table_mc), p.flush);
    let mut done = false;
    let res = (|| -> Result<(), String> {
        run_script(&mut d, regs, &mut st, script(&t.clocks, p.table_mc), Some(&t.clocks))?;
        // The table, then its flush (Linux's is GART memory, which needs none: BitsOS's lies in VRAM, behind HDP).
        if !d.mem_write(p.table_mc, &dalsmc::wm_table()) {
            return Err(format!("the watermark table was not written ({})", d.refused.unwrap_or("the card's memory did not take it")));
        }
        d.store_barrier();
        if !(d.reg_write(p.flush.0, 0) && d.reg_read(p.flush.1).is_some()) {
            return Err(String::from("the HDP flush after the watermark table did not go"));
        }
        run_script(&mut d, regs, &mut st, script(&t.table, p.table_mc), None)?;
        let rest = if st.mode_equal() { &t.equal } else { &t.unequal };
        let n = displays(p.ours);
        if !st.mode_equal() && rest.first().is_some_and(|m| m.arg != n) {
            return Err(format!("{n} timing generators lit, the trace's commit names {}: NumOfDisplays is not sent", rest[0].arg));
        }
        run_script(&mut d, regs, &mut st, script(rest, p.table_mc), None)?;
        done = true;
        Ok(())
    })();
    if let Err(e) = res {
        stopped(&mut st, e);
    }
    // The tables that are not the trace's cut DC's questions short: held as far as they came.
    let (unit, full) = match st.tables {
        Some(_) => (t.clocks.clone(), false),
        None => ([t.clocks.as_slice(), &t.table, if st.mode_equal() { &t.equal } else { &t.unequal }].concat(), done),
    };
    let asked = if st.tables.is_some() { st.sent.iter().take_while(|s| s.msg != msg::SET_DAL_DRAM_ADDR_HIGH).count() } else { st.sent.len() };
    st.seq = dalseq::judge(&st.sent[..asked], &unit, p.table_mc, full).line;
    if !st.mode_equal() {
        let w = dalmode::words(&st.differs());
        klog::event!(Info, "gx", "rdna4.dal.mode_unknown", fields = w.as_str(); "the firmware's mode or Linux's commit is not one the step can replay: the PMFW gets none of the mode's messages");
    }
    klog::event!(Info, "gx", "rdna4.dal.told", sent = st.sent.len(), hub = st.hub_writes, pstate = st.pstate.name(), wm = st.wm.name(), mode_equal = st.mode_equal(), self_refresh = st.self_refresh().as_str(), seq = st.seq.as_str(); "the display's word to the power controller");
    st
}

/// The watermark table's object: one page of the runtime's heap, a kernel object kept for the boot (the PMFW holds
/// its address). Its VRAM range.
pub fn table_object(heap: &super::cardcarve::SharedHeap) -> Result<core::ops::Range<u64>, String> {
    let page = crate::bo::PAGE;
    heap.lock().create(TABLE, page, page, super::vramheap::Use::Kernel).map(|(_, r)| r).map_err(|e| format!("no VRAM for the watermark table: {e:?}"))
}

/// The table's object in the runtime's heap.
pub const TABLE: &str = "dal watermark table";

/// The step on a card: the take-over's reads of the display now, of the trace's per-pipe registers and of the hub's
/// DCHUBBUB_ARB_DRAM_STATE_CNTL (reads only), then `run` over the same card.
pub fn on_card(hw: &mut dyn Hw, regs: &Regs14, map: &DcnMap, ctx: super::dcnlit::Ctx, trace: &Trace, table_mc: u64, flush: (u32, u32)) -> State {
    let lit = Box::new(super::dcntake::take(&mut super::dcnbus::HwBus(&mut *hw), map, ctx));
    let pipe: Vec<Option<u32>> = trace.pipe.iter().map(|r| hw.reg_read(r.byte)).collect();
    let dram_state = map.byte(dcn401_regs::dcn_4_1_0::DCHUBBUB_ARB_DRAM_STATE_CNTL).and_then(|b| hw.reg_read(b));
    run(hw, regs, Plan { ours: &lit, pipe: &pipe, map, trace, table_mc, flush, dram_state })
}
