use super::*;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;

/// A binary only the build pass or only the record pass names makes the step red; the same set in another order
/// does not.
#[test]
fn the_two_passes_must_name_the_same_binaries() {
    let p = |s: &[&str]| s.iter().map(PathBuf::from).collect::<Vec<_>>();
    assert_eq!(same_binaries("host tests", &p(&["/t/b", "/t/a"]), &p(&["/t/a", "/t/b"])), Ok(()));
    let e = same_binaries("host tests", &p(&["/t/a", "/t/b"]), &p(&["/t/a"])).unwrap_err();
    assert!(e.starts_with("host tests: the build made 2 test binaries, cargo test starts 1"), "{e}");
    assert!(same_binaries("host tests", &p(&["/t/a"]), &p(&["/t/c"])).is_err());
}

const LIB_OK: &str = "   Doc-tests a\n\nrunning 1 test\ntest src/lib.rs - f (line 3) ... ok\n\n\
    test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s\n";

/// The doc run is green only with cargo's success and one block and result line per library: a lost block, a missing
/// result line and a failing exit behind an ok-looking line are each red.
#[test]
fn the_doc_run_is_red_without_every_block_or_on_a_failing_exit() {
    let ok = ExitStatus::from_raw(0);
    let two = format!("{LIB_OK}{}", LIB_OK.replace("Doc-tests a", "Doc-tests b"));
    assert_eq!(doc_verdict("d", ok, &two, 2), Ok(Counts { passed: 2, failed: 0, ignored: 0, measured: 0 }));
    let e = doc_verdict("d", ok, LIB_OK, 2).unwrap_err();
    assert_eq!(e, "d: 1 Doc-tests blocks and 1 result lines, the build has 2 libraries with doc tests");
    let no_result = format!("{LIB_OK}   Doc-tests b\n\nrunning 1 test\n");
    assert!(doc_verdict("d", ok, &no_result, 2).unwrap_err().contains("2 Doc-tests blocks and 1 result lines"));
    assert_eq!(doc_verdict("d", ExitStatus::from_raw(101 << 8), &two, 2), Err("d: failed (exit status: 101)".into()));
}

/// One red binary makes its step red, named with its reason; the green binaries' counts still add up.
#[test]
fn a_step_with_one_red_binary_is_red() {
    let p = Prepared { step: 0, secs: 1.0, reds: Vec::new(), doc: Counts { passed: 1, ..Counts::default() }, doc_libs: 1 };
    let c = |passed, failed| Some(Counts { passed, failed, ignored: 0, measured: 0 });
    let green = Done { step: 0, key: "a::src/lib.rs".into(), counts: c(3, 0), result: Ok(()), at: Duration::ZERO };
    let red = Done { step: 0, key: "b::tests/x.rs".into(), counts: c(1, 1), result: Err("failed (exit status: 101)".into()), at: Duration::ZERO };
    let mut total = (0, 0, Counts::default());
    let (line, r) = step_result(&p, &[&green], &mut total);
    assert_eq!(r, Ok(()));
    assert_eq!(line, "1 binaries, passed 3, failed 0, ignored 0, measured 0; doc: 1 libraries, passed 1, failed 0, ignored 0, measured 0");
    let (_, r) = step_result(&p, &[&green, &red], &mut total);
    assert_eq!(r, Err(tests_failed(HOST_STEPS[0].what)), "only tests failed: the plain form `xtask reds` reads as a collector");
    assert_eq!((total.0, total.1, total.2.passed, total.2.failed), (3, 2, 9, 1));
}

/// A binary that died (a signal) or ended with another status is named in its step's red beside the binaries whose
/// tests failed, so the step is never the plain form of `hostrun::tests_failed`: its red is more than its tests.
#[test]
fn a_binary_that_died_is_named_in_the_steps_red() {
    let p = Prepared { step: 0, secs: 1.0, reds: Vec::new(), doc: Counts::default(), doc_libs: 0 };
    let c = Some(Counts { passed: 1, failed: 1, ignored: 0, measured: 0 });
    let d = |key: &str, e: String| Done { step: 0, key: key.into(), counts: c, result: Err(e), at: Duration::ZERO };
    let what = HOST_STEPS[0].what;
    let failed = d("a::tests/a.rs", binary_tests_failed());
    for (other, named) in [(d("b::tests/b.rs", "killed by signal 11".into()), "b::tests/b.rs: killed by signal 11"), (d("b::tests/b.rs", "failed (exit status: 1)".into()), "b::tests/b.rs: failed (exit status: 1)")] {
        let (_, r) = step_result(&p, &[&failed, &other], &mut (0, 0, Counts::default()));
        assert_eq!(r, Err(format!("{what}: a::tests/a.rs: failed (exit status: 101); {named}")));
        assert_ne!(r, Err(tests_failed(what)));
    }
    let listing = Prepared { reds: vec!["a listing failed".into()], ..p };
    let (_, r) = step_result(&listing, &[&failed], &mut (0, 0, Counts::default()));
    assert_ne!(r, Err(tests_failed(what)), "a red before any binary ran is the step's own");
}
