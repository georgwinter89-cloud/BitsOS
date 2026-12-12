//! `cargo xtask reds`: known reds as records with a life cycle (plan/KNOWN-REDS.md, its table: `table`), and the
//! desk's loop after a gate as one command. It reads the gate run's result records, lists every red with its role
//! (`derive`: a collector, or one that follows from another), runs every own red alone 3 times by rule C1 (`rerun`),
//! labels each with its row (`matching`; a row never turns a red into a pass: the verdict is rule C1's alone), counts
//! the runs into the rows (`life`), gives a new load red a row, searches the lane of a new red that is red 3 of 3
//! alone (`bisect`), and prints Georg's table (`report`). `--overdue --json` gives the rows the next wave owes (`due`).
pub mod bisect;
pub mod derive;
pub mod due;
pub mod judge;
pub mod life;
pub mod matching;
pub mod report;
pub mod rerun;
pub mod table;

use crate::testreg::id::TestId;
use crate::testreg::record::{Run, RunKind, read_file};
use crate::testreg::views::{self, rec_of};
use crate::util::*;
use life::RunRecs;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const USAGE: &str = "cargo xtask reds <gate run> --wave N [--results DIR]... [--base REV] | reds --overdue --json --wave N";

/// The tests of the open or regressed load rows of plan/KNOWN-REDS.md, sorted, each once: the gate's quiet phase
/// runs them alone at its end. The file's parse error is the caller's error (the gate step `test register` checks
/// that each row names a test of the register).
pub fn open_load_tests(root: &Path) -> Result<std::collections::BTreeSet<TestId>, String> {
    Ok(due::open_load(&read_table(root)?.0.rows))
}

fn read_table(root: &Path) -> Result<(table::Table, String), String> {
    let p = root.join(table::FILE);
    let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok((table::parse(&text)?, text))
}

/// The register's lint of the rows: every row names a test the register has.
pub fn lint_rows(root: &Path, known: &std::collections::BTreeSet<String>) -> Vec<String> {
    match read_table(root) {
        Err(e) => vec![e],
        Ok((t, _)) => t
            .rows
            .iter()
            .filter(|r| !known.contains(&r.test.to_string()))
            .map(|r| format!("{}: a row of {} names no test of the register", table::FILE, r.test))
            .collect(),
    }
}

/// The lane that owns a test: its area's owner (`testreg::owner`).
fn owner_of(id: &TestId) -> Result<String, String> {
    use crate::testreg::owner::{ktest_area, owner};
    match id {
        TestId::Host { krate, .. } => owner(krate),
        TestId::Ktest(n) => owner(ktest_area(n)),
        TestId::Scenario { folder, .. } => owner(folder),
        TestId::Step(_) => Ok("desk".into()),
    }
}

/// The run file `arg` names: a path, or a run id in one of `dirs`.
fn find_run(dirs: &[PathBuf], arg: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(arg);
    if p.is_file() {
        return Ok(p);
    }
    let name = format!("{arg}.jsonl");
    let mut found: Vec<PathBuf> = views::run_files(dirs)?.into_iter().filter(|p| p.file_name().is_some_and(|f| f.to_string_lossy() == name)).collect();
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(format!("no run {arg} (no such file, and no {name} in {})", dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", "))),
        _ => Err(format!("run {arg} is in several folders: {}", found.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "))),
    }
}

/// One run file: its records, kind and commit.
fn read_run(file: &Path) -> Result<(RunRecs, Option<String>), String> {
    let lines = read_file(file)?;
    let head = lines.first().filter(|j| j.get("type").and_then(crate::abi_diff::Json::as_str) == Some("run"));
    let head = head.ok_or_else(|| format!("{}: its first line names no run", file.display()))?;
    let get = |k: &str| head.get(k).and_then(crate::abi_diff::Json::as_str).map(String::from);
    let id = get("run").ok_or_else(|| format!("{}: no run id", file.display()))?;
    let kind = get("kind").as_deref().and_then(RunKind::from_word).ok_or_else(|| format!("{}: no known kind", file.display()))?;
    Ok((RunRecs { id, kind, recs: lines.iter().filter_map(rec_of).collect() }, get("commit")))
}

/// Every run's records in `dirs`, one entry per run.
fn read_runs(dirs: &[PathBuf]) -> Result<Vec<RunRecs>, String> {
    let mut by: BTreeMap<String, RunRecs> = BTreeMap::new();
    for r in views::read(dirs)? {
        by.entry(r.run.clone()).or_insert_with(|| RunRecs { id: r.run.clone(), kind: r.kind, recs: vec![] }).recs.push(r);
    }
    Ok(by.into_values().collect())
}

pub fn cmd_reds(root: &Path, mut a: Args) -> Result<(), String> {
    let results = a.values("--results")?;
    let wave = a.num::<u32>("--wave")?.ok_or_else(|| format!("--wave N (the wave whose gate ran) is needed: {USAGE}"))?;
    let (overdue, json) = (a.flag("--overdue"), a.flag("--json"));
    let base = a.value("--base")?.unwrap_or_else(|| "main".into());
    let pos = a.positionals()?;
    let (mut t, text) = read_table(root)?;
    if overdue || json {
        if !(overdue && json) || !pos.is_empty() || !results.is_empty() {
            return Err(format!("the overdue rows are JSON lines: {USAGE}"));
        }
        for r in due::overdue(&t.rows, wave) {
            print!("{}", due::json_line(r));
        }
        return Ok(());
    }
    let [gate_arg] = pos.as_slice() else { return Err(USAGE.into()) };
    let dirs = views::dirs(root, results);
    let (gate, commit) = read_run(&find_run(&dirs, gate_arg)?)?;
    if !gate.kind.is_gate() {
        return Err(format!("run {} is a {} run, no gate", gate.id, gate.kind.word()));
    }
    let history = read_runs(&dirs)?;
    let exe = std::env::current_exe().map_err(|e| format!("dieses xtask: {e}"))?;
    let mut judged = judge::judge(&mut t, &gate, &history, &mut rerun::Alone::new(root, exe), wave, &owner_of)?;
    let new = table::render(&t, &text)?;
    if new != text {
        let p = root.join(table::FILE);
        std::fs::write(&p, new).map_err(|e| format!("{}: {e}", p.display()))?;
        println!("reds: {} geändert (Zähler, Daten, neue Zeilen)", table::FILE);
    }
    search_lanes(root, &mut judged, commit.as_deref(), &base);
    report::print(&judged, &gate.id);
    let quiet: Vec<String> = open_load_tests(root)?.iter().map(TestId::to_string).collect();
    println!("reds: die ruhige Phase am Ende des Gates läuft allein: {}", if quiet.is_empty() { "nichts".into() } else { quiet.join(", ") });
    judged.verdict()
}

/// The lane search for every new red that is red alone 3 of 3.
fn search_lanes(root: &Path, j: &mut judge::Judged, tip: Option<&str>, base: &str) {
    let todo: Vec<usize> = (0..j.lines.len()).filter(|&i| j.lines[i].is_new_and_always_red()).collect();
    if todo.is_empty() {
        return;
    }
    let Some(tip) = tip else {
        for &i in &todo {
            j.lines[i].next = "neu und echt: nicht gesucht, der Lauf nennt keinen Stand".into();
        }
        return;
    };
    let dir = xdir(root).join("reds/bisect");
    let merges = bisect::merges(root, base, tip);
    let n = merges.as_ref().map_or(0, Vec::len);
    eprintln!("reds: suche die Lane für {} neue echte Rote: {n} Lanes, je Versuch ein Bau in {} (kalt 10 bis 30 Minuten, warm wenige) und ein Lauf", todo.len(), dir.display());
    for i in todo {
        let how = match rerun::plan(&j.lines[i].red) {
            Ok(h) => h,
            Err(e) => {
                j.lines[i].next = format!("neu und echt: nicht gesucht ({e})");
                continue;
            }
        };
        let id = j.lines[i].red.id.clone();
        let found = merges.clone().and_then(|m| {
            bisect::room(&root.join("target"), &dir)?;
            let wt = bisect::worktree(root, &dir, tip, root)?;
            bisect::search(&wt, base, tip, &m, &mut |tree| try_in(tree, &how, &id))
        });
        j.lines[i].next = report::search_text(&found);
    }
    if dir.exists() {
        println!("reds: {}", bisect::footprint(root, &dir));
    }
}

/// The test once in the search's tree, by that tree's own xtask.
fn try_in(tree: &Path, how: &rerun::How, id: &TestId) -> bisect::Try {
    let Some(run) = Run::open(tree, RunKind::Reds) else { return bisect::Try::NotRun("kein Ergebnis-Lauf im Suchbaum".into()) };
    let log = xdir(tree).join("runs/reds-bisect.log");
    let mut xtask = cargo(tree);
    xtask.arg("xtask");
    let ok = match rerun::run_once(tree, how, &run, &log, xtask) {
        Ok(ok) => ok,
        Err(e) => return bisect::Try::NotRun(e),
    };
    match rerun::records(&run).map(|r| rerun::trial_of(id, &r)) {
        Ok(rerun::Trial::Green) => bisect::Try::Green,
        Ok(rerun::Trial::Red(_)) => bisect::Try::Red,
        Ok(rerun::Trial::NotRun(_) | rerun::Trial::NotStarted(_)) if !ok => bisect::Try::BuildFailed(format!("Ausgabe in {}", log.display())),
        Ok(rerun::Trial::NotRun(w) | rerun::Trial::NotStarted(w)) => bisect::Try::NotRun(w),
        Err(e) => bisect::Try::NotRun(e),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
pub(crate) mod tests;
