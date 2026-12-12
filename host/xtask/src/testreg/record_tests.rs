//! Host tests of the result records.
use super::*;

fn scratch(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xt-rec-{what}-{}", std::process::id()));
    crate::util::unstick(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn tests_of(run: &Run) -> Vec<Json> {
    read_file(run.path()).unwrap().into_iter().filter(|j| j.get("type").and_then(Json::as_str) == Some("test")).collect()
}

/// A record reads back as it was written, a name with quotes and backslashes included, and a child joins the run
/// its first line names.
#[test]
fn a_record_reads_back_and_a_child_joins_its_run() {
    let root = scratch("round");
    let run = Run::open(&root, RunKind::Gate).unwrap();
    assert!(run.path().starts_with(root.join("target/xtask/results")) && run.id.contains("-gate-"));
    let mut r = TestRec::new(TestId::Host { krate: "a".into(), target: "doc:src/lib.rs".into(), path: "X::f \"q\" \\ (line 3)".into() }, Outcome::Fail);
    (r.secs, r.step, r.vcpus, r.mem) = (Some(1.23456), Some("host tests".into()), Some(2), Some("2G".into()));
    run.test(&r);
    let t = tests_of(&run);
    assert_eq!(t.len(), 1);
    let get = |k: &str| t[0].get(k).and_then(Json::as_str).map(String::from);
    assert_eq!(get("id").as_deref(), Some(r.id.to_string().as_str()));
    assert_eq!((get("result").as_deref(), get("kind").as_deref(), get("step").as_deref()), (Some("fail"), Some("gate"), Some("host tests")));
    assert_eq!(t[0].get("secs"), Some(&Json::Num(1.235)));
    assert_eq!(TestId::parse(&get("id").unwrap()).unwrap(), r.id);
    let child = Run::join(run.path().to_path_buf(), Some("nv/10-nvme".into())).unwrap();
    assert_eq!((child.id.as_str(), child.kind, child.scenario.as_deref()), (run.id.as_str(), RunKind::Gate, Some("nv/10-nvme")));
    child.phase(Phase::Guest, "nv10", 4.5);
    assert_eq!(phase_sums(run.path(), "nv/10-nvme"), (None, Some(4.5)));
    // A name that starts another one counts only its own lines.
    let longer = Run::join(run.path().to_path_buf(), Some("nv/10-nvme-x".into())).unwrap();
    longer.phase(Phase::Guest, "nv10x", 2.0);
    longer.phase(Phase::Image, "nv10x", 7.0);
    assert_eq!(phase_sums(run.path(), "nv/10-nvme"), (None, Some(4.5)));
    assert_eq!(phase_sums(run.path(), "nv/10-nvme-x"), (Some(7.0), Some(2.0)));
    assert_eq!(phase_sums(run.path(), "nv/10"), (None, None));
    crate::util::unstick(&root);
}

/// The chains' children write at once: no line is lost or torn.
#[test]
fn appends_from_many_threads_stay_whole_lines() {
    let root = scratch("threads");
    let run = Run::open(&root, RunKind::Fullrun).unwrap();
    std::thread::scope(|t| {
        for b in 0..8 {
            let run = &run;
            t.spawn(move || {
                for i in 0..100 {
                    run.test(&TestRec::new(TestId::Ktest(format!("t{b}.n{i}")), Outcome::Pass));
                }
            });
        }
    });
    assert_eq!(tests_of(&run).len(), 800);
    crate::util::unstick(&root);
}

/// A record that cannot be written is a warning, never the end of the run; a file that names no run cannot be joined;
/// a torn last line is not read yet, a bad one is reported.
#[test]
fn a_lost_record_is_reported_and_nothing_else() {
    use std::os::unix::fs::PermissionsExt;
    let root = scratch("lost");
    let run = Run::open(&root, RunKind::Ktest).unwrap();
    std::fs::set_permissions(run.path(), std::fs::Permissions::from_mode(0o444)).unwrap();
    crate::util::take_warnings();
    run.test(&TestRec::new(TestId::Ktest("a.b".into()), Outcome::Pass));
    assert!(crate::util::take_warnings().iter().any(|w| w.contains("cannot append")));
    std::fs::set_permissions(run.path(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let other = root.join("other.jsonl");
    std::fs::write(&other, "not json\n{\"type\":\"test\",\"id\":\"ktest:a.b\"}\n{\"type\":\"te").unwrap();
    assert!(Run::join(other.clone(), None).is_none());
    assert!(crate::util::take_warnings().iter().any(|w| w.contains("names no run: ")));
    assert_eq!(read_file(&other).unwrap().len(), 1, "the torn last line waits");
    assert!(crate::util::take_warnings().iter().any(|w| w.contains("other.jsonl:1")));
    assert!(read_file(&root.join("none.jsonl")).is_err());
    crate::util::unstick(&root);
}

/// The host load, the run names, the run kinds and the outcomes read back.
#[test]
fn the_host_load_and_the_run_names_read() {
    assert_eq!(parse_loadavg("1.25 0.50 3.00 2/1234 5678\n"), Some([1.25, 0.5, 3.0]));
    assert_eq!(parse_loadavg("1.25 x"), None);
    assert_eq!(load_text(Some([1.0, 2.5, 3.0])), "1.00 2.50 3.00");
    assert_eq!(load_text(None), "unknown");
    assert_eq!(stamp(0), "1970-01-01-000000");
    assert_eq!(stamp(86400 + 3600 + 61), "1970-01-02-010101");
    for k in RunKind::ALL {
        assert_eq!(RunKind::from_word(k.word()), Some(k));
    }
    for o in [Outcome::Pass, Outcome::Fail, Outcome::Ignored] {
        assert_eq!(Outcome::from_word(o.word()), Some(o));
    }
    assert_eq!(Outcome::from_word("passed"), None);
    assert!(RunKind::Interim.is_gate() && !RunKind::Scenario.is_gate());
}

/// A red test's message reads back with its quotes and lines; a long one is cut at a character's start and marked.
#[test]
fn a_message_reads_back_and_a_long_one_is_cut() {
    let root = scratch("message");
    let run = Run::open(&root, RunKind::Reds).unwrap();
    assert!(run.id.contains("-reds-") && !RunKind::Reds.is_gate());
    let mut r = TestRec::new(TestId::Ktest("a.b".into()), Outcome::Fail);
    r.message = Some("RED: \"13\" frames\nline two \\ ü".into());
    run.test(&r);
    r.message = Some("ü".repeat(MESSAGE_MAX));
    run.test(&r);
    let t = tests_of(&run);
    assert_eq!(t[0].get("message").and_then(Json::as_str), Some("RED: \"13\" frames\nline two \\ ü"));
    let long = t[1].get("message").and_then(Json::as_str).unwrap();
    assert!(long.len() <= MESSAGE_MAX && long.ends_with(" [cut]") && long.starts_with("üü"), "{}", long.len());
    assert_eq!(cap_message("short"), "short");
    crate::util::unstick(&root);
}
