//! Rule C1's reruns: every red alone, three times, one after the other, the way its own run started it: a ktest in
//! its gate boot's conditions (`suite::boot_opts_for`), a ktest a scenario's boot ran through that scenario, a
//! scenario through `xtask scenario`, a host test through its step's own command with libtest's filter. A rerun's
//! verdict is the test's own record in the alone run, never a child's exit status (a ktest filter is a prefix, and a
//! boot runs more than the one test). Green alone 3 of 3 is a load red. A trial that did not start (its runner
//! failed) proves nothing: a red whose trials were green or did not start is unproven, neither load nor real, and the
//! verdict stays red. Anything else is real, a trial that ran without a result of the test too (a ktest boot that
//! panicked or hung files its red under the boot).
use super::derive::Red;
use crate::suite::host_steps::HOST_STEPS;
use crate::testreg::hostrun::{REPORT_TIME, Recorder, run_piped};
use crate::testreg::id::TestId;
use crate::testreg::record::{Outcome, Run, read_file};
use crate::testreg::views::{Rec, rec_of};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const TRIALS: usize = 3;

/// How a red runs alone.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum How {
    /// `xtask ktest <name>` with the options of the gate boot `step`.
    Ktest { name: String, step: String },
    /// `xtask scenario <folder>/<script>`.
    Scenario(String),
    /// The host step's command with `-- <filter>` (`--exact` for a unit test; a doc test's name ends in its line).
    Host { step: String, filter: String, exact: bool },
}

/// How `red` runs alone, or why it cannot (plain German: the table shows it).
pub fn plan(red: &Red) -> Result<How, String> {
    let step = red.step.clone();
    match &red.id {
        TestId::Step(_) => Err("ein Schritt, kein Einzeltest".into()),
        TestId::Scenario { folder, script } => Ok(How::Scenario(format!("{folder}/{script}"))),
        TestId::Ktest(name) => match step {
            Some(s) if s.contains('/') => Ok(How::Scenario(s)),
            Some(s) if crate::suite::boot_opts_for(&s).is_some() => Ok(How::Ktest { name: name.clone(), step: s }),
            Some(s) => Err(format!("der Boot „{s}“ ist kein Boot des Gates: kein Lauf allein bekannt")),
            None => Err("der Datensatz nennt keinen Boot".into()),
        },
        TestId::Host { target, path, .. } => {
            let s = step.ok_or("der Datensatz nennt keinen Schritt")?;
            if !HOST_STEPS.iter().any(|h| h.name == s) {
                return Err(format!("der Schritt „{s}“ ist kein cargo-test-Schritt des Gates"));
            }
            Ok(match target.strip_prefix("doc:") {
                Some(file) => How::Host { step: s, filter: format!("{file} - {path}"), exact: false },
                None => How::Host { step: s, filter: path.clone(), exact: true },
            })
        }
    }
}

/// One alone run of a red.
#[derive(Clone, Debug, PartialEq)]
pub enum Trial {
    Green,
    Red(Option<String>),
    /// It ran but its records hold no result of the test (plain German why): not green, the red is real.
    NotRun(String),
    /// It did not start (plain German why): no verdict either way.
    NotStarted(String),
}

/// What runs a red alone once: the records its alone run wrote (the real one boots QEMU; the tests' fake scripts them).
pub trait Runner {
    fn run(&mut self, how: &How) -> Result<Vec<Rec>, String>;
    /// Every run the trials wrote into, read again whole once they are done (the counts count them).
    fn written(&self) -> Result<Vec<super::life::RunRecs>, String>;
}

/// The test `id`'s outcome in one alone run's records.
pub fn trial_of(id: &TestId, recs: &[Rec]) -> Trial {
    let key = id.to_string();
    let mine: Vec<&Rec> = recs.iter().filter(|r| r.id == key && r.result != Outcome::Ignored).collect();
    match mine.iter().find(|r| r.result == Outcome::Fail) {
        Some(r) => Trial::Red(r.message.clone()),
        None if !mine.is_empty() => Trial::Green,
        None => Trial::NotRun(format!("kein Ergebnis von {id} im Lauf allein")),
    }
}

/// Each red's alone trials, in the reds' order; a red that cannot run alone has its reason instead. Reds that run
/// the same way (a scenario and the ktests of its boot) share each trial's run.
pub fn trials(reds: &[&Red], runner: &mut dyn Runner) -> Vec<Result<Vec<Trial>, String>> {
    let mut runs: BTreeMap<(How, usize), Result<Vec<Rec>, String>> = BTreeMap::new();
    let mut out = Vec::new();
    for red in reds {
        let how = match plan(red) {
            Ok(h) => h,
            Err(why) => {
                out.push(Err(why));
                continue;
            }
        };
        let mut v = Vec::new();
        for t in 0..TRIALS {
            let r = runs.entry((how.clone(), t)).or_insert_with(|| {
                eprintln!("reds: {} allein, Lauf {} von {TRIALS}", red.id, t + 1);
                runner.run(&how)
            });
            v.push(match r {
                Ok(recs) => trial_of(&red.id, recs),
                Err(e) => Trial::NotStarted(e.clone()),
            });
        }
        out.push(Ok(v));
    }
    out
}

/// Rule C1's verdict: green alone in every trial is a load red.
pub fn is_load(trials: &[Trial]) -> bool {
    trials.len() == TRIALS && trials.iter().all(|t| *t == Trial::Green)
}

pub fn greens(trials: &[Trial]) -> usize {
    trials.iter().filter(|t| **t == Trial::Green).count()
}

/// How many trials ran without a result of the test, and the first one's reason (none: every trial had one).
pub fn no_result(trials: &[Trial]) -> Option<(usize, &str)> {
    count_why(trials, |t| match t {
        Trial::NotRun(w) => Some(w),
        _ => None,
    })
}

/// How many trials did not start, and the first one's reason (none: every trial started).
pub fn not_started(trials: &[Trial]) -> Option<(usize, &str)> {
    count_why(trials, |t| match t {
        Trial::NotStarted(w) => Some(w),
        _ => None,
    })
}

fn count_why<'a>(trials: &'a [Trial], why: impl Fn(&'a Trial) -> Option<&'a String>) -> Option<(usize, &'a str)> {
    let mut all = trials.iter().filter_map(why);
    let first = all.next()?;
    Some((1 + all.count(), first))
}

/// Every trial was green or did not start, and one did not: rule C1 has no verdict, the red is neither load nor real.
pub fn unproven(trials: &[Trial]) -> bool {
    not_started(trials).is_some() && trials.iter().all(|t| matches!(t, Trial::Green | Trial::NotStarted(_)))
}

/// `xtask` arguments for a ktest alone in the conditions of the gate boot `step`.
pub fn ktest_args(name: &str, step: &str) -> Option<Vec<String>> {
    let o = crate::suite::boot_opts_for(step)?;
    let mut a = vec!["ktest".to_string(), name.to_string(), "--net".into(), o.net.clone()];
    if !o.config.is_empty() {
        a.extend(["--config-extra".to_string(), o.config.join(";")]);
    }
    if o.build.release {
        a.push("--release".into());
    }
    if !o.extra.is_empty() {
        a.push("--".into());
        a.extend(o.extra.iter().cloned());
    }
    Some(a)
}

fn append_to(log: &Path) -> Result<std::fs::File, String> {
    let dir = log.parent().expect("a log in a folder");
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::OpenOptions::new().create(true).append(true).open(log).map_err(|e| format!("{}: {e}", log.display()))
}

/// Runs `how` once in the tree `root`, its records into `run` and its output to `log`. `xtask` is the command that
/// starts that tree's xtask (this binary for the tree `reds` runs in, `cargo xtask` in the lane search's tree). The
/// verdict is in the records; the returned flag says whether the command itself was green.
pub fn run_once(root: &Path, how: &How, run: &Run, log: &Path, mut xtask: Command) -> Result<bool, String> {
    let mut out = append_to(log)?;
    let args = match how {
        How::Host { step, filter, exact } => {
            let hs = HOST_STEPS.iter().find(|h| h.name == step).ok_or_else(|| format!("kein Schritt {step}"))?;
            let mut args = vec![filter.clone()];
            if *exact {
                args.push("--exact".into());
            }
            if hs.nightly(root) {
                args.extend(REPORT_TIME.map(String::from));
            }
            let mut c = (hs.mk)(root);
            c.arg("--").args(&args);
            let mut buf = Vec::new();
            let st = run_piped(&mut c, hs.what, &mut Recorder::new(hs, Some(run)), &mut buf);
            out.write_all(&buf).map_err(|e| format!("{}: {e}", log.display()))?;
            return Ok(st?.success());
        }
        How::Ktest { name, step } => ktest_args(name, step).ok_or_else(|| format!("kein Boot {step}"))?,
        How::Scenario(s) => vec!["scenario".into(), s.clone()],
    };
    let err = out.try_clone().map_err(|e| format!("{}: {e}", log.display()))?;
    xtask.args(&args).current_dir(root).stdin(Stdio::null()).stdout(out).stderr(err);
    run.pass_to(&mut xtask);
    let st = xtask.status().map_err(|e| format!("xtask {} startet nicht: {e}", args.join(" ")))?;
    Ok(st.success())
}

/// The test records of a run file.
pub fn records(run: &Run) -> Result<Vec<Rec>, String> {
    Ok(read_file(run.path())?.iter().filter_map(rec_of).collect())
}

/// The real runner: each trial a child of this tree's xtask binary (not `cargo xtask`, so no rebuild waits for a
/// lock) or, for a host test, its step's command, all into one run of kind `reds` (opened at the first trial; a gate
/// with nothing to run alone opens none); their output goes to one log beside it.
pub struct Alone {
    root: PathBuf,
    /// The binary's path as `reds` started (`std::env::current_exe()` then). A trial's script may run `cargo xtask`,
    /// and cargo replaces the file when that rebuilds xtask; the path then holds the new build of the same tree,
    /// while `current_exe()` asked later names the deleted file and every later trial would not start.
    exe: PathBuf,
    run: Option<(Run, PathBuf)>,
}

impl Alone {
    pub fn new(root: &Path, exe: PathBuf) -> Alone {
        Alone { root: root.to_path_buf(), exe, run: None }
    }

    fn open(&mut self) -> Result<(Run, PathBuf), String> {
        if let Some(r) = &self.run {
            return Ok(r.clone());
        }
        let run = Run::open(&self.root, crate::testreg::record::RunKind::Reds).ok_or("keine Ergebnis-Datei für die Läufe allein (oben gesagt)")?;
        let log = crate::util::xdir(&self.root).join("runs").join(format!("reds-{}.log", run.id));
        eprintln!("reds: die Läufe allein schreiben nach {}, ihre Ausgabe nach {}", run.path().display(), log.display());
        self.run = Some((run, log));
        Ok(self.run.clone().expect("just set"))
    }
}

impl Runner for Alone {
    fn run(&mut self, how: &How) -> Result<Vec<Rec>, String> {
        let (run, log) = self.open()?;
        let before = records(&run)?.len();
        if !run_once(&self.root, how, &run, &log, Command::new(&self.exe))? {
            eprintln!("reds: der Lauf allein war rot (Ausgabe in {})", log.display());
        }
        Ok(records(&run)?.into_iter().skip(before).collect())
    }

    fn written(&self) -> Result<Vec<super::life::RunRecs>, String> {
        let Some((run, _)) = &self.run else { return Ok(vec![]) };
        Ok(vec![super::life::RunRecs { id: run.id.clone(), kind: run.kind, recs: records(run)? }])
    }
}

#[cfg(test)]
#[path = "rerun_tests.rs"]
mod tests;
