//! Views from the result records of many runs (the run files of one or more folders: `--results DIR`, repeatable;
//! the desk keeps the history, `<target>/xtask/results` is this tree's): the slowest tests (median and p90), the
//! tests that ran in several boots of one run, and per test how often it was red in a gate and green alone.
use super::record::{Outcome, Phase, RunKind, read_file};
use crate::abi_diff::Json;
use crate::util::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One test line of a run file.
#[derive(Clone, Debug, PartialEq)]
pub struct Rec {
    pub run: String,
    pub kind: RunKind,
    pub id: String,
    pub result: Outcome,
    pub secs: Option<f64>,
    pub boot: Option<String>,
    /// The gate step, or the alone command, or the scenario whose child boot ran it.
    pub step: Option<String>,
    pub message: Option<String>,
    /// The host's 1-minute load at the test's end.
    pub load1: Option<f64>,
}

pub fn rec_of(j: &Json) -> Option<Rec> {
    if j.get("type").and_then(Json::as_str) != Some("test") {
        return None;
    }
    let s = |k: &str| j.get(k).and_then(Json::as_str).map(String::from);
    Some(Rec {
        run: s("run")?,
        kind: RunKind::from_word(&s("kind")?)?,
        id: s("id")?,
        result: Outcome::from_word(&s("result")?)?,
        secs: match j.get("secs") {
            Some(Json::Num(n)) => Some(*n),
            _ => None,
        },
        boot: s("boot"),
        step: s("step"),
        message: s("message"),
        load1: match j.get("load") {
            Some(Json::Arr(v)) => match v.first() {
                Some(Json::Num(n)) => Some(*n),
                _ => None,
            },
            _ => None,
        },
    })
}

/// One phase line of a run file: the seconds of a boot's image or guest (`name`: the boot's QEMU name), a scenario
/// child's when `scenario` is set.
#[derive(Clone, Debug, PartialEq)]
pub struct PhaseRec {
    pub run: String,
    pub kind: RunKind,
    pub scenario: Option<String>,
    pub phase: Phase,
    pub name: String,
    pub secs: f64,
}

pub fn phase_of(j: &Json) -> Option<PhaseRec> {
    if j.get("type").and_then(Json::as_str) != Some("phase") {
        return None;
    }
    let s = |k: &str| j.get(k).and_then(Json::as_str).map(String::from);
    let Some(Json::Num(secs)) = j.get("secs") else { return None };
    Some(PhaseRec { run: s("run")?, kind: RunKind::from_word(&s("kind")?)?, scenario: s("scenario"), phase: Phase::from_word(&s("phase")?)?, name: s("name")?, secs: *secs })
}

/// The test and phase records of the gate runs (`RunKind::is_gate`) among `lines`: what the orders that start the
/// longest jobs first read (a test's seconds alone were measured on a quiet host).
pub fn gate_recs(lines: &[Json]) -> (Vec<Rec>, Vec<PhaseRec>) {
    let tests = lines.iter().filter_map(rec_of).filter(|r| r.kind.is_gate()).collect();
    let phases = lines.iter().filter_map(phase_of).filter(|p| p.kind.is_gate()).collect();
    (tests, phases)
}

/// `gate_recs` of every run file below `dirs`. A run file that cannot be read is said with its name and left out:
/// the orders judge nothing, and one broken run should not cost them every other run.
pub fn read_gate(dirs: &[PathBuf]) -> Result<(Vec<Rec>, Vec<PhaseRec>), String> {
    let (mut tests, mut phases) = (Vec::new(), Vec::new());
    for p in run_files(dirs)? {
        if let Some(lines) = report(read_file(&p), || format!("the run file {} is left out of the earlier seconds", p.display())) {
            let (t, ph) = gate_recs(&lines);
            tests.extend(t);
            phases.extend(ph);
        }
    }
    Ok((tests, phases))
}

/// The run files (`*.jsonl`) below `dirs`, their folders' folders included. A symbolic link below them is said and
/// not followed: a link back up would make the walk endless.
pub fn run_files(dirs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    let mut todo = dirs.to_vec();
    while let Some(d) = todo.pop() {
        for e in list_dir(&d)? {
            let p = e.path();
            let ft = e.file_type().map_err(|err| format!("cannot read the type of {}: {err}", p.display()))?;
            if ft.is_symlink() {
                warn("tests views", &format!("{}: a symbolic link, not followed", p.display()));
            } else if ft.is_dir() {
                todo.push(p);
            } else if p.extension().is_some_and(|x| x == "jsonl") {
                out.push(p);
            }
        }
    }
    Ok(out)
}

/// Every test record of the `*.jsonl` files below `dirs`. A folder or file that cannot be read is an error; a line
/// that is no test record of this form is counted and said once.
pub fn read(dirs: &[PathBuf]) -> Result<Vec<Rec>, String> {
    let mut out = Vec::new();
    let mut odd = 0;
    for p in run_files(dirs)? {
        for j in read_file(&p)? {
            match rec_of(&j) {
                Some(r) => out.push(r),
                None if j.get("type").and_then(Json::as_str) == Some("test") => odd += 1,
                None => {}
            }
        }
    }
    if odd > 0 {
        warn("tests views", &format!("{odd} test line(s) without a run, kind, id or known result left out"));
    }
    Ok(out)
}

/// The value at fraction `q` of sorted values (nearest rank).
pub fn quantile(sorted: &[f64], q: f64) -> f64 {
    let i = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len()) - 1;
    sorted[i]
}

/// (id, runs measured, median, p90, max) of the `n` slowest tests by median.
pub fn slowest(recs: &[Rec], n: usize) -> Vec<(String, usize, f64, f64, f64)> {
    let mut by: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for r in recs.iter().filter(|r| r.result != Outcome::Ignored) {
        if let Some(s) = r.secs {
            by.entry(&r.id).or_default().push(s);
        }
    }
    let mut v: Vec<_> = by
        .into_iter()
        .map(|(id, mut s)| {
            s.sort_by(f64::total_cmp);
            (id.to_string(), s.len(), quantile(&s, 0.5), quantile(&s, 0.9), *s.last().expect("one value at least"))
        })
        .collect();
    v.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
    v.truncate(n);
    v
}

/// Tests that ran in more than one boot of one run: id -> the boots of the run where they ran in the most.
pub fn several_boots(recs: &[Rec]) -> BTreeMap<String, BTreeSet<String>> {
    let mut by: BTreeMap<(&str, &str), BTreeSet<String>> = BTreeMap::new();
    for r in recs.iter().filter(|r| r.id.starts_with("ktest:")) {
        if let Some(b) = &r.boot {
            by.entry((&r.run, &r.id)).or_default().insert(b.clone());
        }
    }
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for ((_, id), boots) in by.into_iter().filter(|(_, b)| b.len() > 1) {
        let e = out.entry(id.to_string()).or_default();
        if boots.len() > e.len() {
            *e = boots;
        }
    }
    out
}

/// Per test with a red in a gate: (red in a gate, green in a gate, red alone, green alone).
pub fn gate_and_alone(recs: &[Rec]) -> BTreeMap<String, [usize; 4]> {
    let mut m: BTreeMap<String, [usize; 4]> = BTreeMap::new();
    for r in recs.iter().filter(|r| r.result != Outcome::Ignored) {
        let i = match (r.kind.is_gate(), r.result == Outcome::Pass) {
            (true, false) => 0,
            (true, true) => 1,
            (false, false) => 2,
            (false, true) => 3,
        };
        m.entry(r.id.clone()).or_default()[i] += 1;
    }
    m.retain(|_, c| c[0] > 0);
    m
}

/// The folders `--results` names, else this tree's.
pub fn dirs(root: &Path, named: Vec<String>) -> Vec<PathBuf> {
    if named.is_empty() { vec![xdir(root).join("results")] } else { named.into_iter().map(PathBuf::from).collect() }
}

pub fn print_slow(recs: &[Rec]) {
    println!("tests slow: the 20 slowest of {} record(s), by median", recs.len());
    println!("{:>9} {:>9} {:>9} {:>5}  test", "median s", "p90 s", "max s", "runs");
    for (id, n, med, p90, max) in slowest(recs, 20) {
        println!("{med:>9.2} {p90:>9.2} {max:>9.2} {n:>5}  {id}");
    }
}

pub fn print_boots(recs: &[Rec]) {
    let v = several_boots(recs);
    println!("tests boots: {} test(s) ran in several boots of one run", v.len());
    for (id, boots) in v {
        println!("  {id}: {}", boots.into_iter().collect::<Vec<_>>().join(", "));
    }
}

pub fn print_alone(recs: &[Rec]) {
    let v = gate_and_alone(recs);
    println!("tests alone: {} test(s) red in a gate; red/green in gates, red/green alone", v.len());
    for (id, [rg, gg, ra, ga]) in v {
        println!("  {id}: gate {rg} red {gg} green, alone {ra} red {ga} green");
    }
}

#[cfg(test)]
#[path = "views_tests.rs"]
mod tests;
