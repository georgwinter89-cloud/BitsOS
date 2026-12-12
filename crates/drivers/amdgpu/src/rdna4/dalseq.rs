//! Wave 58 (DS): the step `dal` held against Linux's trace, message for message (`linuxseq/dcn/dal-init.txt` and
//! `dal-mode.txt`). The unit is what the step replays: DC's `init_clocks` and `wm_table` of its init, then either
//! the plane's commit in kwin's final mode (`prepare`, the hub's burst, `optimize`) when the mode is the trace's,
//! or the commit's first message alone (NumOfDisplays), the one without a mode in it.
//!
//! Compared at the message, not the register: how often the answer register is read before it answers is the
//! PMFW's timing (the table transfer took 72 reads in the trace), and so is how often ReturnHardMinStatus is sent
//! until the clock's bit is set (once, twice, five times in the trace). Two declared rules: a run of
//! ReturnHardMinStatus is one item, equal when both runs end with the bit set; SetDalDramAddrHigh and Low name the
//! table BitsOS made (Linux's is a GART address, 0x2d2000; row `dal-wm-addr`). An answer code that is not the
//! trace's is a difference; a value that is not (a clock in kHz, a table entry) is counted as the card's answer.
//! Left out and named: the "no display" minimums of DC's init (dcn10_init_pipes blanked every pipe before them;
//! BitsOS's pipe is lit), the commits before the plane's and after its optimize.

use super::chainseq::{Said, Verdict};
use super::dalstate::Sent;
use super::dcnfix::{self, Msg};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use rdna4_core::dalsmc::{self, msg};

/// DC's init on the trace (in the kernel too: the fake card's ktests read it).
pub const INIT: &str = include_str!("linuxseq/dcn/dal-init.txt");

/// The messages of one part of a fixture.
pub fn msgs(text: &str, part: &str) -> Result<Vec<Msg>, String> {
    let m: Vec<Msg> = dcnfix::part(text, part)?.filter_map(dcnfix::msg).collect();
    if m.is_empty() {
        return Err(format!("the part {part} holds no message"));
    }
    Ok(m)
}

/// What the step replays, in Linux's order: with the trace's mode or without it.
pub fn unit(equal: bool) -> Result<Vec<Msg>, String> {
    let mut u = msgs(INIT, "init_clocks")?;
    u.extend(msgs(INIT, "wm_table")?);
    let prepare = msgs(super::dalmode::MODE, "prepare")?;
    if prepare[0].msg != msg::NUM_OF_DISPLAYS {
        return Err(String::from("the plane's commit does not begin with NumOfDisplays"));
    }
    if equal {
        u.extend(prepare);
        u.extend(msgs(super::dalmode::MODE, "optimize")?);
    } else {
        u.push(prepare[0]);
    }
    Ok(u)
}

/// One item of a sequence: a message, or a run of ReturnHardMinStatus by its last answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Item {
    msg: u16,
    arg: u32,
    answer: u32,
    value: Option<u32>,
    /// The clock a run of ReturnHardMinStatus waited for.
    until: Option<u8>,
    /// The trace's line (0 for BitsOS's own).
    load: u32,
}

/// The argument of a message as the step sends it: the trace's, the table's address BitsOS's own (row `dal-wm-addr`).
pub fn arg_here(m: u16, trace_arg: u32, table_mc: u64) -> u32 {
    match m {
        msg::SET_DAL_DRAM_ADDR_HIGH => (table_mc >> 32) as u32,
        msg::SET_DAL_DRAM_ADDR_LOW => table_mc as u32,
        _ => trace_arg,
    }
}

/// A ReturnHardMinStatus right after another is the same item of its run (how often is the PMFW's timing).
pub fn in_run(before: Option<u16>, m: u16) -> bool {
    m == msg::RETURN_HARD_MIN_STATUS && before == Some(msg::RETURN_HARD_MIN_STATUS)
}

/// The clock a ReturnHardMinStatus waits for: the one the message before its run named.
pub fn until(before: Option<(u16, u32)>, m: u16) -> Option<u8> {
    if m != msg::RETURN_HARD_MIN_STATUS {
        return None;
    }
    before.and_then(|(b, a)| dalsmc::waits_for(b, a))
}

fn fold(s: impl Iterator<Item = (Sent, u32)>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for (Sent { msg: m, arg, answer, value }, load) in s {
        if in_run(out.last().map(|l| l.msg), m)
            && let Some(last) = out.last_mut()
        {
            (last.answer, last.value) = (answer, value);
            continue;
        }
        let until = until(out.last().map(|p| (p.msg, p.arg)), m);
        out.push(Item { msg: m, arg, answer, value, until, load });
    }
    out
}

/// The DMUB's commands in the trace's commit, by load line: the writes of its inbox ring between the hardware lock
/// and its release, which on DCN 4.01 is FAMS2's config (`dcn401_fams2_update_config` in `dcn401_prepare_bandwidth`
/// and `dcn401_optimize_bandwidth`, hwss/dcn401/dcn401_hwseq.c:1408-1412, :1476-1480). What it said is in memory
/// (dml2's choice), which the trace does not hold.
pub fn fams2() -> Result<Vec<u32>, String> {
    dcnfix::part(super::dalmode::MODE, "dmub")?
        .map(|l| match (dcnfix::load_of(l), dcnfix::rw(l)) {
            (Some(at), Some(w)) if w.write && w.name == "DMCUB_INBOX1_WPTR" => Ok(at),
            _ => Err(format!("dal-mode.txt's part dmub holds a line that is no DMUB inbox write: {l}")),
        })
        .collect()
}

/// `sent` held against `unit`; `table_mc`: the watermark table's address the step named; `done`: the step ran to
/// its end (else as far as it came).
pub fn judge(sent: &[Sent], unit: &[Msg], table_mc: u64, done: bool) -> Verdict {
    let ours = fold(sent.iter().map(|s| (*s, 0)));
    let linux = fold(unit.iter().map(|m| (Sent { msg: m.msg, arg: m.arg, answer: m.answer, value: m.value }, m.load)));
    let mut answers = 0;
    let found = (|| -> Result<(), String> {
        for (i, a) in ours.iter().enumerate() {
            let Some(l) = linux.get(i) else { return Err(format!("message {} ({:#x}) is past Linux's {}", i + 1, a.msg, linux.len())) };
            let arg = arg_here(a.msg, l.arg, table_mc);
            if (a.msg, a.arg) != (l.msg, arg) {
                return Err(format!("message {} is {:#x} {:#x}, Linux's {:#x} {:#x} (load {})", i + 1, a.msg, a.arg, l.msg, arg, l.load));
            }
            if a.answer != l.answer {
                return Err(format!("message {} ({:#x}) answered {:#x}, Linux's {:#x}", i + 1, a.msg, a.answer, l.answer));
            }
            if let Some(clk) = a.until
                && !a.value.is_some_and(|v| dalsmc::hard_min_done(v, clk))
            {
                return Err(format!("message {}: ReturnHardMinStatus ended without clock {clk}'s bit", i + 1));
            }
            if a.value != l.value && a.until.is_none() {
                answers += 1;
            }
        }
        if done && ours.len() != linux.len() {
            return Err(format!("the step ended after {} of Linux's {} messages", ours.len(), linux.len()));
        }
        Ok(())
    })();
    const LEFT: &str = "the \"no display\" minimums of DC's init and the commits around the plane's are declared no part of it (dalseq)";
    match found {
        Ok(()) => {
            let (scope, said) = if done { ("equal", Said::Equal) } else { ("the same as Linux's as far as the step came", Said::AsFar) };
            let card = if answers == 0 { String::new() } else { format!("; {answers} values of the card are not the trace's") };
            Verdict { section: "dal", said, answers, line: format!("linuxseq dal: {scope}: {} messages of dal-init.txt and dal-mode.txt, message for message{card}; {LEFT}", ours.len()) }
        }
        Err(e) => {
            klog::event!(Warn, "gx", "rdna4.linuxseq.differs", stage = "dal", section = "dal", what = e.as_str(); "the display's messages are not Linux's");
            Verdict { section: "dal", said: Said::Differs, answers, line: format!("linuxseq dal: differs: {e}; {LEFT}") }
        }
    }
}
