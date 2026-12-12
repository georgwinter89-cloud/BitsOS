//! Wave 47 (RD): the start at boot's record in the measurement protocol's form (`messproto`), so the round after
//! wave 47 judges the chain at boot with the measurement's evaluator (`host/gaming-pc/gx-messung-eval.py`, read by
//! the round's `host/gaming-pc/gx-runde-eval.py`) instead of a second form. Each stage call is recorded as the
//! measurement records it (`messrun::Recorder`: its answer, time, stack, Linux comparison, rules, register
//! accesses, IH counts), followed by the thermal taker's line and the stop rule's decision. The record lives in the
//! start's `Report` for the boot (a few hundred KiB, written once) and is handed out by the MCP view
//! `gpu_round view=protocol` (`roundview`).
//!
//! Besides the looks before the first and after the last stage (`Report::display_before`, `display_after`), the
//! start reads the display once more after each stage of `BETWEEN` (reads only, the take-over's look under the
//! start's own hold of the stage calls): the rows `display-survives`, `display-dmub` and `dmub-picture` ask what
//! the firmware's picture looks like after them, which no call can look at once the start holds the stage calls for
//! the whole run. Only after `pmfw` and `dmub`: Linux's trace reads the display in exactly those states (its first
//! read after the SMU's start, init.txt line 1884, and all of its display start after the DMUB's), but never
//! between its secure processor's loads and the SMU's start (lines 314-1883 hold no DCN access), the state BitsOS's
//! `fw` and `fwrest` leave. A read has no timeout and this one runs at every boot, so a look in a state no trace
//! shows read is not taken (row `round-between-looks`; the screen during `fw` and `fwrest` is Georg's eyes, row
//! `picture`).

use super::cardboot::{Outcome, Report};
use super::messcheck::Facts;
use super::messproto as proto;
use super::messrun::Recorder;
use super::messung::{Card, RUN, Took};
use super::stage::Stage;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The stages after which the start looks at the display.
pub const BETWEEN: [Stage; 2] = [Stage::Pmfw, Stage::Dmub];

/// What the protocol's head names as the kernel: the start at boot has no build string of the kernel in reach.
pub const BUILD: &str = "start at boot (cardboot)";

/// The start's protocol, filled as it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Protocol {
    /// The head's facts (`KOPF`), once the preflight read them.
    pub head: String,
    /// One part per stage asked, in order: its START, its record, the thermal line and the decision.
    pub stages: Vec<(Stage, String)>,
    /// The display after each stage of `BETWEEN` that passed.
    pub between: Vec<(Stage, Vec<String>)>,
}

impl Protocol {
    /// Appends to the part of the stage asked last.
    pub fn add(&mut self, text: &str) {
        if let Some((_, t)) = self.stages.last_mut() {
            t.push_str(text);
        }
    }
}

/// The head of the start's protocol: the preflight's facts and the read-only `gpu` snapshot before any stage (its
/// power controller and link lines are what the rows `scpm` and `link-limits` read).
pub fn head(c: &mut dyn Card, f: &Facts) -> String {
    let levels = format!("{} (gx stored from {})", klog::levels(), klog::level_for("gx").name());
    let mut h = proto::kopf(f, BUILD, &levels);
    h.push_str(&proto::lines("GPU", "vorher", &c.snapshot()));
    h
}

/// The recorder of one start (boxed: the names and the register table stay off the boot thread's stack).
pub struct BootRec {
    rec: Box<Recorder>,
}

impl BootRec {
    pub fn new(c: &mut dyn Card, top: usize) -> BootRec {
        BootRec { rec: Box::new(Recorder::new(top, c.regs())) }
    }

    /// A stage call's part: its START (the start keeps no time per stage beyond the record's own), its record.
    pub fn record(&mut self, c: &mut dyn Card, st: Stage, took: &Result<Took, String>, p: &mut Protocol) {
        let nr = p.stages.len() + 1;
        let mut text = format!("## Stufe {nr} von {}: {} ({})\nSTART {} nr={nr} t_ms=-\n", RUN.len(), st.name(), st.german(), st.name());
        text.push_str(&self.rec.record(c, st, took));
        p.stages.push((st, text));
    }
}

/// The whole protocol (`stage` None) or the head with one stage's part, as the view hands it out.
pub fn text(r: &Report, stage: Option<Stage>) -> Result<String, String> {
    let p = &r.protocol;
    if p.head.is_empty() {
        return Err(String::from("the start's preflight did not read the card's facts: no protocol"));
    }
    let mut out = String::from("## BitsOS: der Start der Grafikkarte RX 9070 XT beim Hochfahren (Welle 47), in der Form des Messprotokolls\n");
    out.push_str(&p.head);
    let look = |out: &mut String, after: &str, lines: &[String]| {
        for l in lines {
            out.push_str(&format!("BLICK display nach={after} {l}\n"));
        }
        out.push_str(&format!("BLICK display nach={after} writes=0 us=0\n"));
    };
    if stage.is_none() {
        look(&mut out, "vorher", &r.display_before);
    }
    let mut found = false;
    for (st, part) in &p.stages {
        if stage.is_some_and(|s| s != *st) {
            continue;
        }
        found = true;
        out.push_str(part);
        if let Some((_, lines)) = p.between.iter().find(|(s, _)| s == st) {
            look(&mut out, st.name(), lines);
        }
    }
    if let Some(s) = stage {
        return if found { Ok(out) } else { Err(format!("the start did not ask the stage {}", s.name())) };
    }
    let last = r.ran.last().map_or("vorpruefung", |s| s.name());
    if !r.ran.is_empty() {
        look(&mut out, "ende", &r.display_after);
    }
    // The last step's lines (runtime, job rungs, proof, node, flip; `cardup::run`): no stage, so no section of
    // their own; rows boot-node-time, node-flip-order and boot-live-steps read them in this order.
    if !r.ups.is_empty() {
        out.push_str("## Nach der Kette: Laufzeit, Knoten, Umschalten\n");
        for l in &r.ups {
            out.push_str(&format!("OBEN {l}\n"));
        }
    }
    let how = match &r.outcome {
        Outcome::Up(_) => format!("alle {} Stufen bestanden", RUN.len()),
        Outcome::Failed { fail, why } => format!("angehalten bei {}: {why}", fail.word()),
    };
    out.push_str(&format!("ENDE nach={last} t_ms={} {how}; der Start schaltet nichts aus\n", r.took_ns / 1_000_000));
    Ok(out)
}
