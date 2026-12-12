//! Result records: every xtask run that runs tests appends one JSON line per test to
//! `<target>/xtask/results/<run>.jsonl`. The first line names the run (kind, lane, commit); child `xtask` processes a
//! scenario starts join it through `BITSOS_RESULTS` and add their boots' tests and `phase` lines (image and guest
//! seconds) under `BITSOS_RESULTS_SCENARIO`. A record that cannot be written is reported and never turns a test red:
//! the gate's verdicts stay where they are (the steps, the ledger).
use super::id::TestId;
use super::json::Obj;
use crate::abi_diff::{Json, jstr};
use crate::util::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The run file a child joins.
pub const ENV_FILE: &str = "BITSOS_RESULTS";
/// The scenario (`<folder>/<script>`) a child's boots and phases belong to.
pub const ENV_SCENARIO: &str = "BITSOS_RESULTS_SCENARIO";

/// What started the run: the gate (`xtask test`, `--interim`), `fullrun`, one test alone (`xtask ktest`, `xtask
/// scenario`), or the rule C1 reruns of `xtask reds` (each red alone, one after the other).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunKind {
    Gate,
    Interim,
    Fullrun,
    Ktest,
    Scenario,
    Reds,
}

impl RunKind {
    pub const ALL: [RunKind; 6] = [RunKind::Gate, RunKind::Interim, RunKind::Fullrun, RunKind::Ktest, RunKind::Scenario, RunKind::Reds];

    pub fn word(self) -> &'static str {
        match self {
            RunKind::Gate => "gate",
            RunKind::Interim => "interim",
            RunKind::Fullrun => "fullrun",
            RunKind::Ktest => "ktest",
            RunKind::Scenario => "scenario",
            RunKind::Reds => "reds",
        }
    }

    pub fn from_word(w: &str) -> Option<RunKind> {
        RunKind::ALL.into_iter().find(|k| k.word() == w)
    }

    /// A run of many tests at once (where load reds happen), as against one test started alone.
    pub fn is_gate(self) -> bool {
        matches!(self, RunKind::Gate | RunKind::Interim | RunKind::Fullrun)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail,
    /// `#[ignore]`: listed, not run, never counted as passed.
    Ignored,
}

impl Outcome {
    pub fn word(self) -> &'static str {
        match self {
            Outcome::Pass => "pass",
            Outcome::Fail => "fail",
            Outcome::Ignored => "ignored",
        }
    }

    pub fn from_word(w: &str) -> Option<Outcome> {
        [Outcome::Pass, Outcome::Fail, Outcome::Ignored].into_iter().find(|o| o.word() == w)
    }
}

/// Whose seconds a record's `secs` are: the test's own, or (no per-test time on that toolchain) its whole binary's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecsOf {
    Test,
    Binary,
}

/// One test's result as a run records it.
#[derive(Clone, Debug, PartialEq)]
pub struct TestRec {
    pub id: TestId,
    pub outcome: Outcome,
    pub secs: Option<f64>,
    pub secs_of: SecsOf,
    /// The gate step, or the command of an alone run.
    pub step: Option<String>,
    /// The boot (a gate step's own boot, or the scenario whose child boot it was).
    pub boot: Option<String>,
    pub vcpus: Option<u32>,
    pub mem: Option<String>,
    /// Why a red test is red (its failure text; `xtask reds` matches it against plan/KNOWN-REDS.md's patterns).
    /// Written cut to `MESSAGE_MAX` bytes.
    pub message: Option<String>,
}

impl TestRec {
    pub fn new(id: TestId, outcome: Outcome) -> TestRec {
        TestRec { id, outcome, secs: None, secs_of: SecsOf::Test, step: None, boot: None, vcpus: None, mem: None, message: None }
    }
}

/// The longest message a record carries: a failure text is a few lines, and a gate writes about 10 000 records.
pub const MESSAGE_MAX: usize = 2048;

/// The end of a message that was cut.
pub const CUT_MARK: &str = " [cut]";

/// `m` cut to `MESSAGE_MAX` bytes at a character's start, marked when cut.
pub fn cap_message(m: &str) -> String {
    if m.len() <= MESSAGE_MAX {
        return m.to_string();
    }
    let mut end = MESSAGE_MAX - CUT_MARK.len();
    while !m.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{CUT_MARK}", &m[..end])
}

/// An open run: where its lines go and what each line says about the run.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    file: PathBuf,
    pub id: String,
    pub kind: RunKind,
    pub lane: String,
    pub commit: Option<String>,
    /// Set in a child of a scenario, and on the handle a scenario's script gets.
    pub scenario: Option<String>,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("the host's clock is past 1970").as_secs()
}

/// `2026-11-26-183012`: a run's name sorts by its start.
pub fn stamp(unix: u64) -> String {
    let s = unix % 86400;
    format!("{}-{:02}{:02}{:02}", crate::history::date((unix / 86400) as i64), s / 3600, s / 60 % 60, s % 60)
}

/// The commit the run tests; a failure is reported and the field stays empty (never a made-up one).
fn commit(root: &Path) -> Option<String> {
    let out = report(Command::new("git").arg("-C").arg(root).args(["rev-parse", "--short", "HEAD"]).output(), || "results: git rev-parse".into())?;
    if !out.status.success() {
        warn("results: git rev-parse --short HEAD", &out.status);
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `/proc/loadavg`'s three averages.
pub fn parse_loadavg(text: &str) -> Option<[f64; 3]> {
    let mut w = text.split_whitespace().map(|v| v.parse::<f64>().ok());
    Some([w.next()??, w.next()??, w.next()??])
}

/// The host's load now; not readable is reported (a missing file quietly) and `None`.
pub fn loadavg() -> Option<[f64; 3]> {
    let text = report_absent(std::fs::read_to_string("/proc/loadavg"), || "host load: /proc/loadavg".into())?;
    let l = parse_loadavg(&text);
    if l.is_none() {
        warn("host load", &format!("/proc/loadavg reads {:?}", text.trim()));
    }
    l
}

pub fn load_text(l: Option<[f64; 3]>) -> String {
    l.map_or("unknown".into(), |[a, b, c]| format!("{a:.2} {b:.2} {c:.2}"))
}

impl Run {
    pub fn path(&self) -> &Path {
        &self.file
    }

    /// A new run file for `kind`, its first line written. A run whose file cannot be made is reported and records
    /// nothing; its tests run as always. A gate's run first removes the gate files past the last five (`prune`).
    pub fn open(root: &Path, kind: RunKind) -> Option<Run> {
        let at = now_secs();
        let id = format!("{}-{}-{}", stamp(at), kind.word(), std::process::id());
        let dir = xdir(root).join("results");
        let run = Run { file: dir.join(format!("{id}.jsonl")), id, kind, lane: lane(root), commit: commit(root), scenario: None };
        let head = Obj::default()
            .s("type", Some("run"))
            .s("run", Some(&run.id))
            .s("kind", Some(kind.word()))
            .s("lane", Some(&run.lane))
            .s("commit", run.commit.as_deref())
            .n("started", Some(at as f64))
            .line();
        report(std::fs::create_dir_all(&dir), || format!("results: cannot make {}", dir.display()))?;
        if kind == RunKind::Gate {
            super::prune::prune(&dir);
        }
        report(std::fs::write(&run.file, head), || format!("results: cannot start {}", run.file.display()))?;
        println!("xtask: results of this run: {}", run.file.display());
        Some(run)
    }

    /// The run of the `xtask` that started this process, if it named one (`BITSOS_RESULTS`).
    pub fn joined() -> Option<Run> {
        let file = PathBuf::from(env_var(ENV_FILE).filter(|v| !v.is_empty())?);
        Run::join(file, env_var(ENV_SCENARIO).filter(|s| !s.is_empty()))
    }

    /// The run whose file is `file` (its first line names it), for `scenario`'s children.
    fn join(file: PathBuf, scenario: Option<String>) -> Option<Run> {
        // Only the first line: the file of a long run is large.
        let mut first = String::new();
        let read = std::fs::File::open(&file).and_then(|f| std::io::BufRead::read_line(&mut std::io::BufReader::new(f), &mut first));
        report(read, || format!("results: cannot join {}", file.display()))?;
        let h = match Json::parse(first.trim_end()) {
            Ok(h) => h,
            Err(e) => {
                warn("results", &format!("{}: its first line names no run: {e}", file.display()));
                return None;
            }
        };
        let get = |k: &str| h.get(k).and_then(Json::as_str).map(String::from);
        let Some(kind) = get("kind").as_deref().and_then(RunKind::from_word) else {
            warn("results", &format!("{}: its first line has no known kind", file.display()));
            return None;
        };
        let (Some(id), Some(lane)) = (get("run"), get("lane")) else {
            warn("results", &format!("{}: its first line has no run name or lane", file.display()));
            return None;
        };
        Some(Run { id, kind, lane, commit: get("commit"), scenario, file })
    }

    /// The run this process belongs to: its parent's, else a new one of `kind`.
    pub fn join_or_open(root: &Path, kind: RunKind) -> Option<Run> {
        if env_var(ENV_FILE).is_some_and(|v| !v.is_empty()) { Run::joined() } else { Run::open(root, kind) }
    }

    /// The handle a scenario's script and its children write under.
    pub fn for_scenario(&self, scenario: &str) -> Run {
        Run { scenario: Some(scenario.to_string()), ..self.clone() }
    }

    /// The environment that lets a child join: the file and the scenario.
    pub fn pass_to(&self, c: &mut Command) {
        c.env(ENV_FILE, &self.file);
        match &self.scenario {
            Some(s) => c.env(ENV_SCENARIO, s),
            None => c.env_remove(ENV_SCENARIO),
        };
    }

    fn append(&self, line: &str) {
        // One write in append mode per line (lines stay far below the pipe size): the chains' children write at once.
        let w = std::fs::OpenOptions::new().append(true).open(&self.file).and_then(|mut f| f.write_all(line.as_bytes()));
        report(w, || format!("results: cannot append to {}", self.file.display()));
    }

    fn base(&self, ty: &str) -> Obj {
        Obj::default()
            .s("type", Some(ty))
            .s("run", Some(&self.id))
            .s("kind", Some(self.kind.word()))
            .s("lane", Some(&self.lane))
            .s("commit", self.commit.as_deref())
            .s("scenario", self.scenario.as_deref())
    }

    /// One test's line, with the host's load at its end.
    pub fn test(&self, r: &TestRec) {
        let load = loadavg().map(|[a, b, c]| format!("[{a},{b},{c}]"));
        let line = self
            .base("test")
            .s("id", Some(&r.id.to_string()))
            .s("result", Some(r.outcome.word()))
            .n("secs", r.secs)
            .s("secs_of", r.secs.map(|_| if r.secs_of == SecsOf::Test { "test" } else { "binary" }))
            .s("step", r.step.as_deref())
            .s("boot", r.boot.as_deref())
            .n("vcpus", r.vcpus.map(f64::from))
            .s("mem", r.mem.as_deref())
            .s("message", r.message.as_deref().map(cap_message).as_deref())
            .raw("load", load)
            .n("at", Some(now_secs() as f64))
            .line();
        self.append(&line);
    }

    /// Seconds a scenario's child spent on an image or in a guest (`what` names the image or QEMU boot).
    pub fn phase(&self, phase: Phase, what: &str, secs: f64) {
        let line = self.base("phase").s("phase", Some(phase.word())).s("name", Some(what)).n("secs", Some(secs)).line();
        self.append(&line);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Image,
    Guest,
}

impl Phase {
    pub fn word(self) -> &'static str {
        match self {
            Phase::Image => "image",
            Phase::Guest => "guest",
        }
    }

    pub fn from_word(w: &str) -> Option<Phase> {
        [Phase::Image, Phase::Guest].into_iter().find(|p| p.word() == w)
    }
}

/// `f`'s seconds as a phase of the run this process joined (none joined: `f` alone).
pub fn timed<T>(phase: Phase, what: &str, f: impl FnOnce() -> T) -> T {
    let run = Run::joined();
    let t = std::time::Instant::now();
    let r = f();
    if let Some(run) = run {
        run.phase(phase, what, t.elapsed().as_secs_f64());
    }
    r
}

/// The lines of one run file. A line that is not JSON is reported and left out; a last line without its newline is
/// one a writer is still writing and is not read yet.
pub fn read_file(file: &Path) -> Result<Vec<Json>, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("results: cannot read {}: {e}", file.display()))?;
    let complete = text.rfind('\n').map_or("", |i| &text[..i]);
    let mut out = Vec::new();
    for (n, l) in complete.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        match Json::parse(l) {
            Ok(j) => out.push(j),
            Err(e) => warn(&format!("results: {}:{}", file.display(), n + 1), &e),
        }
    }
    Ok(out)
}

/// The image and guest seconds the children of `scenario` recorded in the run file (each `None` when none). Only
/// the phase lines are parsed: every script of a gate reads the run's whole file once. The quoted `"scenario":"<name>"`
/// is the whole match: a quote inside a JSON string is escaped, so no other field and no longer name holds it.
pub fn phase_sums(file: &Path, scenario: &str) -> (Option<f64>, Option<f64>) {
    let Some(text) = report(std::fs::read_to_string(file), || format!("results: cannot read {}", file.display())) else { return (None, None) };
    let (mut img, mut guest) = (None, None);
    let mark = format!("\"scenario\":{}", jstr(scenario));
    for l in text.lines().filter(|l| l.contains("\"type\":\"phase\"") && l.contains(&mark)) {
        let Some(j) = report(Json::parse(l), || format!("results: a phase line of {}", file.display())) else { continue };
        let Some(Json::Num(s)) = j.get("secs") else { continue };
        match j.get("phase").and_then(Json::as_str) {
            Some("image") => *img.get_or_insert(0.0) += s,
            Some("guest") => *guest.get_or_insert(0.0) += s,
            _ => {}
        }
    }
    (img, guest)
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
