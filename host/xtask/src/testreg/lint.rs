//! The register's two lints, red in the gate: a test with no fixed run, and a test with no proves line. The tests that
//! had none when the register came (wave 59) are rows of `host/tests/register-baseline.txt`, which only shrinks: a
//! row that is no longer needed (the test has its line now, or is gone) is red until it is taken out (`cargo xtask
//! tests baseline`), and a row the file did not have at its merge base with main is red.
use super::id::TestId;
use super::register::{Entry, Register};
use crate::util::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

pub const BASELINE: &str = "host/tests/register-baseline.txt";

/// The row a test needs: `noproves <id>`, `norun <id>`, `norun package:<name>`.
pub fn needs(reg: &Register) -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    for e in &reg.entries {
        if e.runs.is_empty() {
            v.insert(format!("norun {}", e.id));
        }
        if e.proves.is_none() {
            v.insert(format!("noproves {}", e.id));
        }
    }
    for (n, _, _) in &reg.uncovered {
        v.insert(format!("norun package:{n}"));
    }
    v
}

/// The rows of a baseline text; a line of no known form is an error with its number.
pub fn parse(text: &str) -> Result<BTreeSet<String>, String> {
    let mut v = BTreeSet::new();
    for (i, l) in text.lines().enumerate().map(|(i, l)| (i, l.trim())).filter(|(_, l)| !l.is_empty() && !l.starts_with('#')) {
        let bad = |why: &str| format!("{BASELINE}:{}: {why}: {l}", i + 1);
        let (what, id) = l.split_once(' ').ok_or_else(|| bad("want `noproves <id>` or `norun <id>`"))?;
        match (what, id.strip_prefix("package:")) {
            ("norun", Some(p)) if !p.is_empty() && !p.contains(' ') => {}
            ("norun" | "noproves", None) => {
                TestId::parse(id).map_err(|e| bad(&e))?;
            }
            _ => return Err(bad("want `noproves <id>`, `norun <id>` or `norun package:<name>`")),
        }
        if !v.insert(l.to_string()) {
            return Err(bad("this row twice"));
        }
    }
    Ok(v)
}

/// What the lint finds: each a plain line, nothing found is green. `base`: the baseline at the merge base with main
/// (`None`: the file is new there, so nothing can have grown).
pub fn lint(reg: &Register, baseline: &BTreeSet<String>, base: Option<&BTreeSet<String>>) -> Vec<String> {
    let mut red = Vec::new();
    let by_id: BTreeMap<String, &Entry> = reg.entries.iter().map(|e| (e.id.to_string(), e)).collect();
    let need = needs(reg);
    for e in &reg.entries {
        for p in &e.problems {
            red.push(format!("{}: {p}", e.id));
        }
        if e.runs.is_empty() && !baseline.contains(&format!("norun {}", e.id)) {
            red.push(format!("{}: in no fixed run: {}", e.id, e.no_run.as_deref().unwrap_or("no run names it")));
        }
        if e.proves.is_none() && !baseline.contains(&format!("noproves {}", e.id)) {
            let at = e.source.as_deref().map_or(String::new(), |s| format!(" ({s})"));
            red.push(format!("{}: no proves line{at}: {}", e.id, how(e)));
        }
    }
    for l in &reg.lost {
        red.push(format!("a listed host test is missing from the register: {l}"));
    }
    for (n, dir, c) in &reg.uncovered {
        if !baseline.contains(&format!("norun package:{n}")) {
            red.push(format!("package {n} ({}, {c} #[test] lines): no gate step runs its tests (suite/host_steps.rs)", dir.display()));
        }
    }
    for row in baseline.difference(&need) {
        let id = row.split_once(' ').map_or("", |(_, id)| id);
        let why = if id.starts_with("package:") || by_id.contains_key(id) { "is not needed any more" } else { "names no test of the tree" };
        red.push(format!("{BASELINE}: `{row}` {why}: take the row out (cargo xtask tests baseline)"));
    }
    if let Some(base) = base {
        for row in baseline.difference(base) {
            red.push(format!("{BASELINE}: `{row}` is new: the file only shrinks; give the test its line or its run instead"));
        }
    }
    red
}

/// Where a test's proves line goes.
fn how(e: &Entry) -> &'static str {
    match e.id {
        TestId::Scenario { .. } => "a `# proves: <line>` in the script's leading comment block",
        TestId::Step(_) => "its row in suite/host_steps.rs",
        _ => "a `///` doc comment on the test function, its first line says what it proves",
    }
}

/// The baseline at the merge base of HEAD and main; `Ok(None)` when the file is not there at that commit.
pub fn base_rows(root: &Path) -> Result<Option<BTreeSet<String>>, String> {
    let git = |args: &[&str]| Command::new("git").arg("-C").arg(root).args(args).output().map_err(|e| format!("test register: git {}: {e}", args.join(" ")));
    let base = merge_base_main(root).map_err(|e| format!("test register: {e}: it checks that {BASELINE} only shrinks"))?;
    let there = git(&["cat-file", "-e", &format!("{base}:{BASELINE}")])?;
    if !there.status.success() {
        return Ok(None);
    }
    let show = git(&["show", &format!("{base}:{BASELINE}")])?;
    if !show.status.success() {
        return Err(format!("test register: git show {base}:{BASELINE}: {}", String::from_utf8_lossy(&show.stderr).trim()));
    }
    parse(&String::from_utf8_lossy(&show.stdout)).map(Some)
}

/// The text of a baseline with these rows.
pub fn render(rows: &BTreeSet<String>) -> String {
    let mut s = String::from(
        "# The tests the register's lints let pass: they had no proves line (`noproves`) or no fixed run (`norun`) when the\n\
         # register came (wave 59). Made by `cargo xtask tests baseline`; never edit by hand. The file only shrinks: a\n\
         # row the merge base with main does not have is red in the gate, and so is a row no test needs any more.\n",
    );
    for r in rows {
        s.push_str(r);
        s.push('\n');
    }
    s
}

/// `cargo xtask tests baseline`: takes out the rows no test needs any more; a file that is not there is made with
/// every row the tree needs now (only where the merge base with main has none, so it never grows).
pub fn write_baseline(root: &Path, reg: &Register) -> Result<(), String> {
    let p = root.join(BASELINE);
    let need = needs(reg);
    let rows = match read_or_absent(&p)? {
        Some(text) => parse(&text)?.intersection(&need).cloned().collect(),
        None if base_rows(root)?.is_some() => return Err(format!("{BASELINE} is gone, but main has it: restore it (git checkout main -- {BASELINE}) and run this again")),
        None => need,
    };
    std::fs::write(&p, render(&rows)).map_err(|e| format!("{}: {e}", p.display()))?;
    let (np, nr) = (rows.iter().filter(|r| r.starts_with("noproves")).count(), rows.iter().filter(|r| r.starts_with("norun")).count());
    println!("tests baseline: {} rows ({np} without a proves line, {nr} without a fixed run) in {BASELINE}", rows.len());
    Ok(())
}

#[cfg(test)]
#[path = "lint_tests.rs"]
mod tests;
