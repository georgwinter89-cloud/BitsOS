//! Host tests of the register's lints: each red case and its green one.
use super::*;
use crate::testreg::runs::FixedRun;

fn e(id: &str, runs: &[FixedRun], proves: Option<&str>) -> Entry {
    Entry {
        id: TestId::parse(id).unwrap(),
        area: "mm".into(),
        owner: Ok("mm".into()),
        runs: runs.to_vec(),
        no_run: runs.is_empty().then(|| "nothing names it".into()),
        vcpus: None,
        mem: None,
        judges_time: false,
        proves: proves.map(String::from),
        detail: String::new(),
        source: Some("crates/mm/src/x.rs:3".into()),
        problems: vec![],
    }
}

fn reg() -> Register {
    Register {
        entries: vec![e("ktest:mm.a", &[FixedRun::Gate], Some("maps a page")), e("ktest:mm.b", &[FixedRun::Gate], None), e("scenario:mm/10-x", &[], Some("boots"))],
        helpers: vec![],
        uncovered: vec![("lonely".into(), "crates/lonely".into(), 3)],
        listed: vec![],
        lost: vec![],
    }
}

fn rows(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// No fixed run and no proves line are red unless the baseline has the row.
#[test]
fn no_run_and_no_proves_are_red_unless_the_baseline_has_them() {
    let r = reg();
    let red = lint(&r, &BTreeSet::new(), None);
    assert_eq!(red.len(), 3, "{red:?}");
    assert!(red.iter().any(|l| l.starts_with("ktest:mm.b: no proves line (crates/mm/src/x.rs:3)")));
    assert!(red.iter().any(|l| l.starts_with("scenario:mm/10-x: in no fixed run: nothing names it")));
    assert!(red.iter().any(|l| l.starts_with("package lonely (crates/lonely, 3 #[test] lines)")));
    let base = needs(&r);
    assert_eq!(base, rows(&["noproves ktest:mm.b", "norun package:lonely", "norun scenario:mm/10-x"]));
    assert!(lint(&r, &base, Some(&base)).is_empty());
}

/// A baseline row no test needs, or one the merge base lacks, is red.
#[test]
fn a_row_no_test_needs_or_a_new_row_is_red() {
    let r = reg();
    let mut base = needs(&r);
    base.insert("noproves ktest:mm.a".into());
    base.insert("noproves ktest:mm.gone".into());
    let red = lint(&r, &base, Some(&base));
    assert_eq!(red.len(), 2, "{red:?}");
    assert!(red.iter().any(|l| l.contains("`noproves ktest:mm.a` is not needed any more")));
    assert!(red.iter().any(|l| l.contains("`noproves ktest:mm.gone` names no test of the tree")));
    // Growth against the merge base: a row main's file does not have.
    let now = needs(&r);
    let mut main = now.clone();
    main.remove("noproves ktest:mm.b");
    let red = lint(&r, &now, Some(&main));
    assert_eq!(red.len(), 1, "{red:?}");
    assert!(red[0].contains("`noproves ktest:mm.b` is new: the file only shrinks"));
    assert!(lint(&r, &now, None).is_empty(), "a file new at the merge base cannot have grown");
}

/// A test's own problem (a mark against its run) is red, and so is a listed test the register could not name.
#[test]
fn a_test_with_a_problem_is_red() {
    let mut r = reg();
    r.entries[0].problems.push("its mark says `# run: fullrun`".into());
    let red = lint(&r, &needs(&r), None);
    assert_eq!(red, ["ktest:mm.a: its mark says `# run: fullrun`"]);
    r.entries[0].problems.clear();
    r.lost.push("host tests: test t of src/lib.rs has no crate".into());
    let red = lint(&r, &needs(&r), None);
    assert_eq!(red, ["a listed host test is missing from the register: host tests: test t of src/lib.rs has no crate"]);
}

/// The baseline reads back as written and refuses lines of no known form.
#[test]
fn the_baseline_reads_back_and_refuses_wrong_lines() {
    let r = rows(&["noproves host:a::src/lib.rs::t", "norun package:x", "norun scenario:a/b"]);
    assert_eq!(parse(&render(&r)).unwrap(), r);
    for bad in ["noproves", "maybe ktest:a.b", "noproves ktest:A", "norun package:", "noproves package:x", "norun ktest:a.b\nnorun ktest:a.b"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

/// The merge base's file, through git: there, not there yet, and no main to compare with.
#[test]
fn the_base_rows_come_from_the_merge_base_with_main() {
    crate::util::need_tools("the_base_rows_come_from_the_merge_base_with_main", &[("git", "git")]);
    let root = std::env::temp_dir().join(format!("xt-lint-git-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(root.join("host/tests")).unwrap();
    let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&root).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(a).status().unwrap().success(), "{a:?}");
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(root.join("x"), "x").unwrap();
    git(&["add", "x"]);
    git(&["commit", "-qm", "one"]);
    assert_eq!(base_rows(&root), Ok(None));
    std::fs::write(root.join(BASELINE), "norun package:x\n").unwrap();
    git(&["add", BASELINE]);
    git(&["commit", "-qm", "two"]);
    git(&["checkout", "-qb", "lane"]);
    assert_eq!(base_rows(&root), Ok(Some(rows(&["norun package:x"]))));
    git(&["branch", "-qm", "main", "old"]);
    assert!(base_rows(&root).unwrap_err().contains("no merge base"));
    crate::util::unstick(&root);
}
