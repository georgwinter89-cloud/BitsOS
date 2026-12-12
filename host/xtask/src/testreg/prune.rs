//! `target/xtask/results/` keeps the last five gate runs (Georg 27.11.2026: "Letzten 5"). A gate that starts removes
//! the older `-gate-` files before it writes its own; the other kinds (interim, fullrun, ktest, scenario, reds) stay
//! as they always did. Part A and part B each open a gate file, so the count is of files, not of gates: the desk's
//! part B in its checkout and the integrator's part A in its worktree each see their own five.
use super::record::RunKind;
use crate::util::*;
use std::path::Path;

/// The gate files that stay, the new one included.
pub const KEEP: usize = 5;

/// The names of `dir`'s gate files that must go so that `KEEP - 1` stay beside the file about to be made. A name
/// sorts by its start (`record::stamp`), so the oldest come first.
pub fn surplus(names: &[String]) -> Vec<String> {
    let tag = format!("-{}-", RunKind::Gate.word());
    let mut gates: Vec<&String> = names.iter().filter(|n| n.ends_with(".jsonl") && is_run_name(n, &tag)).collect();
    gates.sort();
    let over = gates.len().saturating_sub(KEEP - 1);
    gates.into_iter().take(over).cloned().collect()
}

/// `2026-11-26-183012-gate-4711.jsonl`: the stamp's four parts, the kind, the pid.
fn is_run_name(name: &str, tag: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jsonl") else { return false };
    let Some((stamp, pid)) = stem.split_once(tag) else { return false };
    let parts: Vec<&str> = stamp.split('-').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) && !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())
}

/// Removes the surplus gate files of `dir`. One that cannot be listed or removed is reported, and the run goes on:
/// its records are not at stake.
pub fn prune(dir: &Path) {
    let names: Vec<String> = entries_reported(dir).into_iter().filter_map(|e| e.file_name().into_string().ok()).collect();
    for n in surplus(&names) {
        let p = dir.join(&n);
        report_absent(std::fs::remove_file(&p), || format!("results: cannot remove the old gate run {}", p.display()));
    }
}

#[cfg(test)]
#[path = "prune_tests.rs"]
mod tests;
