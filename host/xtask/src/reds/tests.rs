//! Host tests of `cargo xtask reds` over the repo's own plan/KNOWN-REDS.md and over scratch run folders.
use super::*;
use crate::testreg::record::{Outcome, TestRec};

fn scratch(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xt-reds-{what}-{}", std::process::id()));
    unstick(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Writes `root`'s plan/KNOWN-REDS.md with the quiet phase's cases: two open or regressed load rows (one of them
/// twice), a race, a proven load row and a watch row. Their open load tests are `QUIET`.
pub(crate) fn write_quiet_table(root: &Path) {
    std::fs::create_dir_all(root.join("plan")).unwrap();
    let row = |t: &str, class: &str, state: &str| format!("| `{t}` | x | {class} | MM | 2026-11-01 | 2026-11-01 | 1 | 0 | 0 | 0 | W60 | {state} |\n");
    let text = format!(
        "{}\n|---|---|---|---|---|---|---|---|---|---|---|---|\n{}{}{}{}{}{}\nCounted through: none\n",
        table::HEADER,
        row("scenario:rb/60-reboot-park", "load", "open"),
        row("ktest:mm.migrate.waiter_first", "load", "regressed"),
        row("scenario:rb/60-reboot-park", "load", "open").replace("| x |", "| y |"),
        row("scenario:nv/43-boot-nvme", "race", "open"),
        row("ktest:dp.fbdev.shot", "load", "proven"),
        "| `ktest:sched.preempt.hook` | * | load | SC | - | - | 0 | 0 | 0 | 0 | - | watch |\n",
    );
    std::fs::write(root.join(table::FILE), text).unwrap();
}

/// The open load tests of `write_quiet_table`'s file, sorted.
pub(crate) const QUIET: [&str; 2] = ["ktest:mm.migrate.waiter_first", "scenario:rb/60-reboot-park"];

/// The quiet phase gets the open and regressed load rows of a tree's file: each once, sorted, of the register's form;
/// a race, a watch row and a proven one do not go; a tree without the file is an error.
#[test]
fn a_trees_open_load_rows_go_to_the_quiet_phase() {
    let root = scratch("quiet");
    write_quiet_table(&root);
    let v: Vec<String> = open_load_tests(&root).unwrap().iter().map(|t| t.to_string()).collect();
    assert_eq!(v, QUIET);
    std::fs::remove_file(root.join(table::FILE)).unwrap();
    assert!(open_load_tests(&root).is_err());
    unstick(&root);
}

/// Every row of the repo's file names a test that is there: a scenario's script, a ktest of the sources, a host
/// test's function in its target's source folder (the register's own check is the gate step `test register`, which builds every
/// listing; this one reads only the sources).
#[test]
fn every_row_of_the_repos_file_names_a_test_that_is_there() {
    let root = root();
    let (t, _) = read_table(&root).unwrap();
    let ktests: std::collections::BTreeSet<String> = crate::testreg::scan_ktest::scan(&root).unwrap().into_iter().map(|f| f.name).collect();
    for r in &t.rows {
        match &r.test {
            TestId::Scenario { folder, script } => assert!(root.join(format!("host/tests/{folder}/{script}.sh")).is_file(), "{}", r.test),
            TestId::Ktest(n) => assert!(ktests.contains(n), "{}", r.test),
            TestId::Host { krate, target, path } => {
                // A test in a module file (`#[path]`, `mod x;`) has its module path before the name: the function
                // is the last segment, in some file of the target's source folder.
                let leaf = path.rsplit("::").next().unwrap_or(path);
                let src = root.join("user/services").join(krate).join(target);
                let dir = src.parent().unwrap();
                assert!(rs_files(dir).iter().any(|f| std::fs::read_to_string(f).unwrap().contains(&format!("fn {leaf}()"))), "{}", r.test);
            }
            TestId::Step(_) => panic!("no step row"),
        }
    }
}

/// Every `.rs` file under `dir`.
fn rs_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(rs_files(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    out
}

/// A gate run is found by its path or its id; its records, kind and commit read; a run of another kind is no gate.
#[test]
fn a_gate_run_is_found_by_path_or_id() {
    let root = scratch("find");
    let run = Run::open(&root, RunKind::Gate).unwrap();
    let mut r = TestRec::new(TestId::Ktest("a.b".into()), Outcome::Fail);
    r.message = Some("x".into());
    run.test(&r);
    let dirs = vec![xdir(&root).join("results")];
    assert_eq!(find_run(&dirs, &run.id).unwrap(), run.path());
    assert_eq!(find_run(&dirs, &run.path().to_string_lossy()).unwrap(), run.path());
    assert!(find_run(&dirs, "2026-01-01-000000-gate-1").unwrap_err().contains("no run"));
    let (g, _commit) = read_run(run.path()).unwrap();
    assert_eq!((g.id.as_str(), g.kind, g.recs.len()), (run.id.as_str(), RunKind::Gate, 1));
    assert_eq!(g.recs[0].message.as_deref(), Some("x"));
    let all = read_runs(&dirs).unwrap();
    assert_eq!((all.len(), all[0].recs.len()), (1, 1));
    unstick(&root);
}

/// The command's arguments: `--wave` always, `--overdue` only with `--json`, one gate run otherwise.
#[test]
fn the_commands_arguments() {
    let root = scratch("args");
    std::fs::create_dir_all(root.join("plan")).unwrap();
    std::fs::copy(crate::util::root().join(table::FILE), root.join(table::FILE)).unwrap();
    let run = |a: &[&str]| cmd_reds(&root, Args::new(a.iter().map(|s| s.to_string()).collect()));
    assert!(run(&["--overdue", "--json"]).unwrap_err().contains("--wave"));
    assert!(run(&["--overdue", "--wave", "60"]).unwrap_err().contains("JSON"));
    assert!(run(&["--json", "--wave", "60"]).unwrap_err().contains("JSON"));
    assert_eq!(run(&["--overdue", "--json", "--wave", "60"]), Ok(()));
    assert!(run(&["--wave", "60"]).unwrap_err().contains("reds <gate run>"));
    let g = Run::open(&root, RunKind::Ktest).unwrap();
    assert!(run(&[&g.id, "--wave", "60"]).unwrap_err().contains("no gate"));
    unstick(&root);
}
