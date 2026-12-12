//! Wave 47 (RD): the views of the first hardware round of the RX 9070 XT's desktop (MCP `gpu_round`, safety Read):
//! what the card's start at boot left (its report and its protocol, the display before, between and after the
//! stages, the DMUB, the thermal taker, the job half, the node, the flip). Each answer begins with the view's name
//! and a `rows:` line naming the rows of plan/spec/gpu-rdna4.md section 7 it is evidence for; the lines after it
//! are the evidence, each under a short tag. The verdict is the round's evaluator's
//! (`host/gaming-pc/gx-runde-eval.py`), never the view's.
//!
//! Pure text over `RoundFacts`: the kernel's gatherer (`roundlive`) reads the card's statics, the tests give the
//! fake card's.

use super::bootrec;
use super::cardboot::{Outcome, Report};
use super::stage::Stage;
use crate::hw::boot::BOUND_NS;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The view, the rows it is evidence for, what it shows.
pub struct View {
    pub name: &'static str,
    pub rows: &'static [&'static str],
    pub what: &'static str,
}

pub const VIEWS: [View; 9] = [
    View { name: "start", rows: &["accesses", "answers", "wait-time", "boot-time", "boot-stop", "boot-hang", "boot-sdmatest", "boot-warm"], what: "the start's report: outcome, time against the bound, deepest stack, each stage's line, the thermal lines, the IH hooks, the hang line" },
    View { name: "protocol", rows: &["accesses", "answers", "wait-time", "cmd-time"], what: "the start in the measurement protocol's form (argument stage= for one stage); the measurement's evaluator judges every chain row from it" },
    View { name: "display", rows: &["display-evidence", "display-surface", "display-rate", "display-path", "display-dmub", "display-survives", "display-reads", "picture", "dmub-picture", "round-between-looks"], what: "the display's look before the first stage, after pmfw and dmub, after the last stage, and now" },
    View { name: "dmub", rows: &["dmub-ready", "dmub-memory", "dmub-vbios", "dmub-layout", "dmub-power", "dmub-stop", "dmub-fused", "dmub-bounds"], what: "the stage dmub's answer and every look's dmub line" },
    View { name: "thermal", rows: &["fans", "metrics-read", "thm-sensors", "thm-events"], what: "the thermal taker's lines of the start and one read now" },
    View { name: "jobs", rows: &["job-ring-pick", "job-timeout-rule", "job-client-ib", "job-sdma-one"], what: "the job half: each ring, what went wrong, its counts" },
    View { name: "node", rows: &["info-pinned", "info-clocks", "bar0-full", "fragmentation", "scanout-b"], what: "the render node, the backend's facts, its memory numbers" },
    View { name: "flip", rows: &["flip-lock", "flip-surface", "flip-trigger", "vblank-polled", "scanout-b"], what: "the flip pair's state, gopfb's flip slot, the vblank" },
    View { name: "rows", rows: &[], what: "the views and the rows each is evidence for" },
];

/// The node as the round sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeLines {
    pub minor: u32,
    pub lines: Vec<String>,
}

/// The flip as the round sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlipLines {
    pub holder: &'static str,
    /// The pair's state lines, or why the card does not flip.
    pub state: Result<Vec<String>, String>,
}

/// Everything the views say, read once per call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundFacts {
    pub card: String,
    /// The start's report once it ended.
    pub boot: Option<Report>,
    /// `cardboot::answer`: the report, the IH hooks, the hang line.
    pub answer: String,
    pub hung: bool,
    /// One read of the thermal taker now (`liveih::thermal_look`); why not once the card hung (a hung card is not
    /// read, `roundlive::unless_hung`).
    pub thermal: Result<Vec<String>, String>,
    pub jobs: Result<Vec<String>, String>,
    pub node: Result<NodeLines, String>,
    pub flip: FlipLines,
    /// The display's look now (`livedcn::look`); why not once the card hung.
    pub display_now: Result<Vec<String>, String>,
}

/// The view `name` (`stage` for `protocol`).
pub fn answer(f: &RoundFacts, name: &str, stage: Option<&str>) -> Result<String, String> {
    let v = VIEWS.iter().find(|v| v.name == name).ok_or_else(|| format!("view {name:?}: one of {}", names()))?;
    let rows = if v.rows.is_empty() { String::from("-") } else { v.rows.join(" ") };
    let mut out = format!("round {} on {}: {}\nrows: {rows}\n", v.name, f.card, v.what);
    let body = match name {
        "start" => start(f),
        "protocol" => return protocol(f, stage).map(|p| out + &p),
        "display" => display(f),
        "dmub" => dmub(f),
        "thermal" => thermal(f),
        "jobs" => tagged("jobs", f.jobs.as_ref()),
        "node" => node(f),
        "flip" => flip(f),
        _ => VIEWS.iter().map(|v| format!("view {}: {}", v.name, v.rows.join(" "))).collect(),
    };
    for l in body {
        out.push_str(&l);
        out.push('\n');
    }
    Ok(out)
}

fn names() -> String {
    VIEWS.iter().map(|v| v.name).collect::<Vec<_>>().join(", ")
}

fn no_start(f: &RoundFacts) -> Vec<String> {
    alloc::vec![format!("start: {}", f.answer.lines().next().unwrap_or("boot: no answer"))]
}

fn start(f: &RoundFacts) -> Vec<String> {
    let mut v: Vec<String> = f.answer.lines().map(|l| format!("answer: {l}")).collect();
    let Some(r) = &f.boot else { return v };
    let outcome = match &r.outcome {
        Outcome::Up(m) => format!("up on renderD{m}"),
        Outcome::Failed { fail, .. } => format!("stopped at {}", fail.word()),
    };
    v.push(format!("start: {outcome}, {} stages asked, {} ms of the {} ms bound, deepest stage {} bytes of the stage budget {}", r.ran.len(), r.took_ns / 1_000_000, BOUND_NS / 1_000_000, r.deepest, super::fakemodel::STAGE_STACK));
    v.push(format!("start: the card hung since: {}", if f.hung { "yes" } else { "no" }));
    v
}

fn protocol(f: &RoundFacts, stage: Option<&str>) -> Result<String, String> {
    let r = f.boot.as_ref().ok_or_else(|| no_start(f).join(""))?;
    let st = match stage {
        None => None,
        Some(s) => Some(Stage::parse(s).ok_or_else(|| format!("stage {s:?} is no stage of the start"))?),
    };
    bootrec::text(r, st)
}

fn look(out: &mut Vec<String>, tag: &str, lines: &[String], only: Option<&str>) {
    for l in lines.iter().filter(|l| only.is_none_or(|p| l.starts_with(p))) {
        out.push(format!("{tag}: {l}"));
    }
}

/// Every look of the start in order, and the one now.
fn looks(f: &RoundFacts, only: Option<&str>) -> Vec<String> {
    let mut v = Vec::new();
    let Some(r) = &f.boot else { return no_start(f) };
    look(&mut v, "look before", &r.display_before, only);
    for (st, lines) in &r.protocol.between {
        look(&mut v, &format!("look after {}", st.name()), lines, only);
    }
    look(&mut v, "look after", &r.display_after, only);
    match &f.display_now {
        Ok(lines) => look(&mut v, "look now", lines, only),
        Err(why) => v.push(format!("look now: not read: {why}")),
    }
    v
}

fn display(f: &RoundFacts) -> Vec<String> {
    looks(f, None)
}

fn dmub(f: &RoundFacts) -> Vec<String> {
    let mut v = Vec::new();
    if let Some((_, part)) = f.boot.as_ref().and_then(|r| r.protocol.stages.iter().find(|(s, _)| *s == Stage::Dmub)) {
        v.extend(part.lines().filter_map(|l| l.strip_prefix("ANTWORT dmub ")).map(|l| format!("dmub stage: {l}")));
    } else {
        v.push(String::from("dmub stage: the start did not ask the stage dmub"));
    }
    v.extend(looks(f, Some("dmub:")));
    v
}

fn thermal(f: &RoundFacts) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(r) = &f.boot {
        look(&mut v, "start", &r.lines, Some("THERMO "));
    }
    match &f.thermal {
        Ok(lines) => look(&mut v, "thermal now", lines, None),
        Err(why) => v.push(format!("thermal now: not read: {why}")),
    }
    v
}

fn tagged(tag: &str, r: Result<&Vec<String>, &String>) -> Vec<String> {
    match r {
        Ok(lines) => lines.iter().map(|l| format!("{tag}: {l}")).collect(),
        Err(why) => alloc::vec![format!("{tag}: none: {why}")],
    }
}

fn node(f: &RoundFacts) -> Vec<String> {
    match &f.node {
        Ok(n) => {
            let mut v = alloc::vec![format!("node: renderD{}", n.minor)];
            v.extend(n.lines.iter().map(|l| format!("node: {l}")));
            v
        }
        Err(why) => alloc::vec![format!("node: none: {why}")],
    }
}

fn flip(f: &RoundFacts) -> Vec<String> {
    let mut v = alloc::vec![format!("slot: {}", f.flip.holder)];
    v.extend(tagged("flip", f.flip.state.as_ref()));
    v
}
