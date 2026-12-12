//! Host tests of the results folder's pruning.
use super::*;
use crate::testreg::record::Run;
use std::path::PathBuf;

fn scratch(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xt-prune-{what}-{}", std::process::id()));
    crate::util::unstick(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn gate(i: u32) -> String {
    format!("2026-11-2{}-1830{:02}-gate-{}.jsonl", i / 10, i % 10, 100 + i)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

/// Eight gate files and one of every other kind: a gate's start leaves its own and the newest four, the others and a
/// name that is no run's stay.
#[test]
fn a_gate_keeps_the_last_five_gate_runs_and_nothing_else_goes() {
    let root = scratch("eight");
    let dir = root.join("target/xtask/results");
    std::fs::create_dir_all(&dir).unwrap();
    let others = ["2026-11-20-100000-ktest-1.jsonl", "2026-11-20-100000-scenario-2.jsonl", "2026-11-20-100000-interim-3.jsonl", "2026-11-20-100000-fullrun-4.jsonl", "2026-11-20-100000-reds-5.jsonl", "foo.jsonl", "x-gate-y.jsonl", "2026-11-20-100000-gate-6.txt"];
    for n in (0..8).map(gate).chain(others.iter().map(|s| s.to_string())) {
        std::fs::write(dir.join(n), "{}\n").unwrap();
    }
    let run = Run::open(&root, RunKind::Gate).unwrap();
    let left = names(&dir);
    let mine = run.path().file_name().unwrap().to_string_lossy().to_string();
    for i in 0..4 {
        assert!(!left.contains(&gate(i)), "{} should have gone: {left:?}", gate(i));
    }
    for i in 4..8 {
        assert!(left.contains(&gate(i)), "{} should stay: {left:?}", gate(i));
    }
    assert!(left.contains(&mine));
    for o in others {
        assert!(left.contains(&o.to_string()), "{o} is no gate run and stays: {left:?}");
    }
    assert_eq!(left.len(), 5 + others.len());
    crate::util::unstick(&root);
}

/// Below five nothing goes, and a run of another kind removes no gate file.
#[test]
fn fewer_than_five_and_other_kinds_prune_nothing() {
    let root = scratch("few");
    let dir = root.join("target/xtask/results");
    std::fs::create_dir_all(&dir).unwrap();
    for n in (0..3).map(gate) {
        std::fs::write(dir.join(n), "{}\n").unwrap();
    }
    Run::open(&root, RunKind::Gate).unwrap();
    assert_eq!(names(&dir).len(), 4);
    for k in [RunKind::Interim, RunKind::Fullrun, RunKind::Reds] {
        Run::open(&root, k).unwrap();
    }
    for n in (3..9).map(gate) {
        std::fs::write(dir.join(n), "{}\n").unwrap();
    }
    let before = names(&dir);
    assert_eq!(before.len(), 4 + 3 + 6);
    // What a scenario or ktest alone opens when it joins no gate (`Run::join_or_open`); a child of a gate opens nothing.
    for k in [RunKind::Scenario, RunKind::Ktest] {
        Run::open(&root, k).unwrap();
    }
    let after = names(&dir);
    assert_eq!(after.len(), before.len() + 2, "only the two new files: {after:?}");
    assert!(before.iter().all(|n| after.contains(n)));
    crate::util::unstick(&root);
}

/// A gate file that cannot be removed is reported, never hidden, and goes on the next start that can remove it.
#[test]
fn an_unremovable_old_gate_file_is_reported() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("locked");
    for n in (0..6).map(gate) {
        std::fs::write(dir.join(n), "{}\n").unwrap();
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let before = crate::util::warnings_printed();
    prune(&dir);
    assert_eq!(crate::util::warnings_printed(), before + 2);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(names(&dir), (0..6).map(gate).collect::<Vec<_>>());
    let before = crate::util::warnings_printed();
    prune(&dir);
    assert_eq!(crate::util::warnings_printed(), before);
    assert_eq!(names(&dir), (2..6).map(gate).collect::<Vec<_>>());
    crate::util::unstick(&dir);
}

/// Only names of gate runs count for the pruning, and of five the oldest goes.
#[test]
fn surplus_reads_only_run_names() {
    let v: Vec<String> = ["2026-11-20-100000-gate-1.jsonl", "2026-11-20-100001-gate-2.jsonl", "a-gate-1.jsonl", "2026-11-20-10000x-gate-3.jsonl", "2026-11-20-100002-gate-.jsonl"].iter().map(|s| s.to_string()).collect();
    assert!(surplus(&v).is_empty());
    let five: Vec<String> = (0..5).map(gate).collect();
    assert_eq!(surplus(&five), vec![gate(0)]);
}
