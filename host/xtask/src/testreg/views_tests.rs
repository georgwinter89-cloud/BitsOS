//! Host tests of the views from records.
use super::*;

fn rec(run: &str, kind: RunKind, id: &str, result: &str, secs: Option<f64>, boot: Option<&str>) -> Rec {
    Rec { run: run.into(), kind, id: id.into(), result: Outcome::from_word(result).unwrap(), secs, boot: boot.map(String::from), step: None, message: None, load1: None }
}

/// Median and p90 per test, the slowest first, at most the asked number.
#[test]
fn median_and_p90_and_the_slowest_first() {
    assert_eq!(quantile(&[1.0], 0.9), 1.0);
    let s: Vec<f64> = (1..=10).map(f64::from).collect();
    assert_eq!((quantile(&s, 0.5), quantile(&s, 0.9)), (5.0, 9.0));
    let mut recs: Vec<Rec> = (1..=10).map(|i| rec("r", RunKind::Gate, "ktest:a.slow", "pass", Some(f64::from(i)), None)).collect();
    recs.push(rec("r", RunKind::Gate, "ktest:b.fast", "pass", Some(0.1), None));
    recs.push(rec("r", RunKind::Gate, "host:c::src/lib.rs::t", "ignored", Some(99.0), None));
    recs.push(rec("r", RunKind::Gate, "ktest:d.none", "fail", None, None));
    let v = slowest(&recs, 20);
    assert_eq!(v.len(), 2);
    assert_eq!(v[0], ("ktest:a.slow".to_string(), 10, 5.0, 9.0, 10.0));
    let many: Vec<Rec> = (0..30).map(|i| rec("r", RunKind::Gate, &format!("ktest:t.n{i}"), "pass", Some(f64::from(i)), None)).collect();
    let top = slowest(&many, 20);
    assert_eq!((top.len(), top[0].0.as_str(), top[19].0.as_str()), (20, "ktest:t.n29", "ktest:t.n10"));
}

/// Tests in several boots of one run, and red in a gate against green alone.
#[test]
fn several_boots_and_red_in_a_gate_against_green_alone() {
    let recs = vec![
        rec("g1", RunKind::Gate, "ktest:a.b", "pass", None, Some("ktest")),
        rec("g1", RunKind::Gate, "ktest:a.b", "pass", None, Some("ktest release")),
        rec("g1", RunKind::Gate, "ktest:c.d", "fail", None, Some("ktest")),
        rec("g2", RunKind::Gate, "ktest:c.d", "fail", None, Some("ktest")),
        rec("a1", RunKind::Ktest, "ktest:c.d", "pass", None, Some("ktest")),
        rec("a2", RunKind::Ktest, "ktest:c.d", "pass", None, Some("ktest")),
        rec("a3", RunKind::Scenario, "ktest:c.d", "fail", None, Some("x/y")),
        rec("g1", RunKind::Gate, "scenario:x/y", "pass", None, Some("x/y")),
    ];
    let b = several_boots(&recs);
    assert_eq!(b.len(), 1);
    assert_eq!(b["ktest:a.b"].iter().map(String::as_str).collect::<Vec<_>>(), ["ktest", "ktest release"]);
    // The boots of the run where the test ran in the most, whichever run comes last.
    let mut wide: Vec<Rec> = ["ktest", "ktest release", "nv/10-nvme"].iter().map(|b| rec("g0", RunKind::Gate, "ktest:e.f", "pass", None, Some(b))).collect();
    wide.extend(["ktest", "ktest release"].iter().map(|b| rec("g9", RunKind::Gate, "ktest:e.f", "pass", None, Some(b))));
    assert_eq!(several_boots(&wide)["ktest:e.f"].len(), 3);
    let g = gate_and_alone(&recs);
    assert_eq!(g.len(), 1);
    assert_eq!(g["ktest:c.d"], [2, 0, 1, 2]);
}

/// Many runs' files from the folders the command line names, the first lines and phases left aside.
#[test]
fn the_records_of_many_runs_are_read_from_folders() {
    let d = std::env::temp_dir().join(format!("xt-views-{}", std::process::id()));
    crate::util::unstick(&d);
    std::fs::create_dir_all(d.join("w58")).unwrap();
    std::fs::create_dir_all(d.join("w59/deeper")).unwrap();
    let line = |run: &str, id: &str| format!("{{\"type\":\"test\",\"run\":\"{run}\",\"kind\":\"gate\",\"id\":\"{id}\",\"result\":\"pass\",\"secs\":1.5}}\n");
    std::fs::write(d.join("w58/a.jsonl"), format!("{{\"type\":\"run\",\"run\":\"a\",\"kind\":\"gate\"}}\n{}{{\"type\":\"phase\",\"secs\":3}}\n", line("a", "ktest:x.y"))).unwrap();
    let misspelt = line("b", "ktest:x.z").replace("\"pass\"", "\"passed\"");
    std::fs::write(d.join("w59/deeper/b.jsonl"), format!("{}{{\"type\":\"test\",\"run\":\"b\"}}\n{misspelt}", line("b", "ktest:x.y"))).unwrap();
    std::fs::write(d.join("w59/notes.txt"), "not a run").unwrap();
    // A link back up is said, not walked into.
    std::os::unix::fs::symlink(&d, d.join("w59/deeper/up")).unwrap();
    crate::util::take_warnings();
    let recs = read(&[d.join("w58"), d.join("w59")]).unwrap();
    assert_eq!(recs.len(), 2);
    assert_eq!(recs[0].secs, Some(1.5));
    let w = crate::util::take_warnings();
    assert!(w.iter().any(|w| w.contains("2 test line(s)")), "the line without its fields and the misspelt result");
    assert!(w.iter().any(|w| w.contains("deeper/up: a symbolic link, not followed")), "{w:?}");
    assert!(read(&[d.join("none")]).is_err());
    assert_eq!(dirs(Path::new("/r"), vec![]), [PathBuf::from("/r/target/xtask/results")]);
    crate::util::unstick(&d);
}
