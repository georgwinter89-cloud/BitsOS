//! Wave 50 (PM): how the stage `late` is held against Linux's trace (`linuxseq`). Its unit is the trace's section
//! late (init.txt 9801-9973) without what is no part of it, each named here:
//!
//! - 9801-9805, three HDP flushes: the end of Linux's VCN start before it (VCN is not started by BitsOS);
//! - 9811-9822, KFD's CPC_INT_CNTL under two pipe selections (amdkfd, not built) and the end-of-pipe enables
//!   (`ringtest`'s rung `eop-on`, held against these very lines by `ringseq`);
//! - 9894-9907, `smu_late_init`'s two table transfers (rows `late-od-table`, `late-smu`, `latestage`'s head);
//! - 9951-9973, a metrics transfer and two feature questions 118 ms later, after Linux's AllowGfxOff, by a caller
//!   that is no step of the late init (the pm sysfs' registration; row `late-smu`).
//!
//! What remains, 9823-9893 and 9908-9950, is compared line for line, the RLC's safe-mode handshake as Linux's wait
//! (`gx-trace-seq.py`'s rule for RLC_SAFE_MODE). The one declared difference: the self-ring aperture's base is the
//! card's own doorbell BAR (`Rule::Address`, which must name exactly that BAR; Linux's is the same function's BAR2
//! at the place the firmware gave it, 0xa4_0000_0000 on the Gaming-PC). Every conditional write of Linux's is held
//! by the reads before it: a card that answers otherwise is counted as an answer of its own, and the writes after
//! it then differ.

use super::chainseq::{Chosen, Said, Verdict};
use super::linuxseq::compare::Compare;
use super::linuxseq::fold::Bus;
use super::linuxseq::rules::{Address, Rule};
use super::linuxseq::{Line, Section, section};
use super::regs14::Regs14;
use crate::gpucore::trail::Access;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The init.txt lines of the section late that the stage makes.
pub const PARTS: [(u32, u32); 2] = [(9823, 9893), (9908, 9950)];

/// The unit: the section's lines inside `PARTS`.
pub fn unit() -> Result<Vec<Line<'static>>, String> {
    let s = section("late")?;
    let lines: Vec<Line> = s.lines.iter().filter(|l| PARTS.iter().any(|(a, b)| (*a..=*b).contains(&l.init))).copied().collect();
    // The cut must begin with the first copy engine's trap and end with LSDMA's gating, or the trace moved.
    let ends = (lines.first().map(|l| l.init), lines.last().map(|l| l.init));
    if ends != (Some(PARTS[0].0), Some(PARTS[1].1)) {
        return Err(format!("late.txt does not hold Linux's late init at init.txt {:?} (its cut runs {ends:?})", PARTS));
    }
    Ok(lines)
}

/// The self-ring aperture's base: the doorbell BAR `bar` (address, bytes) and nothing else.
pub fn rules(bar: Option<(u64, u64)>) -> Result<Vec<Rule>, &'static str> {
    let (at, bytes) = bar.ok_or("the card's doorbell BAR is not known, so the self-ring aperture's base has no rule")?;
    Ok(alloc::vec![Rule::Address(Address {
        lo: "BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_BASE_LOW",
        hi: Some("BIF_BX_PF0_DOORBELL_SELFRING_GPA_APER_BASE_HIGH"),
        shift: 0,
        keep: 0,
        align: bytes.max(1),
        within: at..at.saturating_add(bytes),
        bytes,
        why: "the card's own doorbell BAR (`adev->doorbell.base`, nbif_v6_3_1.c:332-335)",
    })])
}

/// One call of `late` held against its unit, as the last technical line of its answer. `None` for a call refused
/// before any access.
pub fn judge(pass: bool, trail: &[Access], lost: u64, regs: &Regs14, chosen: Chosen) -> Option<Verdict> {
    if !pass && trail.is_empty() && lost == 0 {
        return None;
    }
    let found = (|| -> Result<usize, String> {
        if lost != 0 {
            return Err(format!("the stage's trail lost {lost} accesses: it proves no sequence"));
        }
        let rules = super::chainseq::rules("late", 0, chosen).map_err(String::from)?;
        let sec = Section { name: "late", head: "", lines: unit()? };
        let mut c = Compare::new(&sec, &rules).map_err(|e| format!("{e}"))?.answers_kept();
        c.feed_trail(trail, lost, &Bus::of(regs)).map_err(|e| format!("{e}"))?;
        let answers = c.answers().len();
        if pass {
            c.finish().map_err(|e| format!("{e}"))?;
        }
        Ok(answers)
    })();
    const LEFT: &str = "Linux's lines 9801-9822, 9894-9907 and 9951-9973 are declared no part of it (lateseq)";
    Some(match found {
        Ok(answers) => {
            let (scope, said) = if pass { ("equal", Said::Equal) } else { ("the same as Linux's as far as the stage came", Said::AsFar) };
            let card = if answers == 0 { String::new() } else { format!("; {answers} answers of the card are not the trace's") };
            Verdict { section: "late", said, answers, line: format!("linuxseq late: {scope}: init.txt 9823-9893 and 9908-9950, line for line{card}; {LEFT}") }
        }
        Err(e) => {
            klog::event!(Warn, "gx", "rdna4.linuxseq.differs", stage = "late", section = "late", what = e.as_str(); "a stage's accesses are not Linux's");
            Verdict { section: "late", said: Said::Differs, answers: 0, line: format!("linuxseq late: differs: {e}; {LEFT}") }
        }
    })
}
