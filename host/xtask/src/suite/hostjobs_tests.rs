use super::*;
use crate::testreg::record::{RunKind, TestRec, read_file};
use std::ffi::OsString;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;

fn scratch(what: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("xt-hostjobs-{what}-{}", std::process::id()));
    crate::util::unstick(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// A stand-in binary: `sh -c script` with only PATH, under cargo's `Running` line for `tests/<name>.rs`.
fn fake(name: &str, script: &str, listed: usize) -> Ready {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let bin = Bin {
        header: format!("     Running tests/{name}.rs (/t/target/debug/build/fake/1/out/{name}-1)"),
        exe: PathBuf::from("/bin/sh"),
        cwd: std::env::temp_dir(),
        args: vec![OsString::from("-c"), OsString::from(script), OsString::from("sh")],
        env: vec![(OsString::from("PATH"), path)],
        key: format!("fake::tests/{name}.rs"),
    };
    Ready { step: 0, bin, listed, args: Vec::new() }
}

const RESULT_OK: &str = "echo 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s'";

/// Two binaries that end in the other order than they started are written as two whole blocks, each after its own
/// `Running` line, with its counts line; a red binary does not stop the other, and its red names why.
#[test]
fn each_binary_is_one_block_and_a_red_one_stops_no_other() {
    let root = scratch("blocks");
    let run = Run::open(&root, RunKind::Gate).unwrap();
    let slow = fake("slow", &format!("sleep 0.4; echo 'test a ... ok'; echo 'test b ... ok'; {RESULT_OK}"), 2);
    let red = fake(
        "red",
        "echo 'test c ... ok'; echo 'test d ... FAILED'; echo 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'; exit 101",
        2,
    );
    let mut buf: Vec<u8> = Vec::new();
    let done = {
        let echo: Mutex<&mut (dyn Write + Send)> = Mutex::new(&mut buf);
        run_all(vec![slow, red], &BTreeMap::new(), Some(&run), &echo)
    };
    let text = String::from_utf8(buf).unwrap();
    let red_at = text.find("     Running tests/red.rs").unwrap();
    let slow_at = text.find("     Running tests/slow.rs").unwrap();
    assert!(red_at < slow_at, "the red one ended first: {text}");
    let red_block = &text[red_at..slow_at];
    assert!(red_block.contains("test d ... FAILED") && red_block.contains("xtask: counts: host tests: fake::tests/red.rs: listed 2, passed 1, failed 1"));
    assert!(!red_block.contains("test a ... ok"), "the blocks are mixed: {text}");
    assert_eq!(done.len(), 2);
    assert_eq!(done[0].key, "fake::tests/slow.rs");
    assert_eq!(done[0].result, Ok(()));
    assert!(done[1].result.as_ref().unwrap_err().contains("failed"), "{:?}", done[1].result);
    let ids: Vec<(String, String)> = read_file(run.path())
        .unwrap()
        .iter()
        .filter(|j| j.get("type").and_then(crate::abi_diff::Json::as_str) == Some("test"))
        .map(|j| {
            let s = |k: &str| j.get(k).and_then(crate::abi_diff::Json::as_str).unwrap().to_string();
            (s("id"), s("result"))
        })
        .collect();
    let row = |id: &str, r: &str| (format!("host:fake::tests/{id}"), r.to_string());
    assert_eq!(ids, [row("red.rs::c", "pass"), row("red.rs::d", "fail"), row("slow.rs::a", "pass"), row("slow.rs::b", "pass")]);
    crate::util::unstick(&root);
}

/// A binary that ran fewer tests than it listed, one without a `test result` line and one killed by a signal are
/// each red, with the reason.
#[test]
fn a_binary_that_did_not_run_all_it_listed_is_red() {
    let ok = "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
    let st = |raw: i32| ExitStatus::from_raw(raw);
    assert_eq!(judge(st(0), ok, 4), (Some(Counts { passed: 3, failed: 0, ignored: 1, measured: 0 }), Ok(())));
    assert_eq!(judge(st(0), ok, 5).1, Err("listed 5 tests, its result counts 4".into()));
    assert!(judge(st(0), "test a ... ok\n", 1).1.unwrap_err().starts_with("0 `test result` lines"));
    // A child run of the binary (a test that starts it again) comes before the binary's own line, which counts.
    let child = "running 1 test\ntest x ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s\n";
    assert_eq!(judge(st(0), &format!("{child}{ok}"), 4), (Some(Counts { passed: 3, failed: 0, ignored: 1, measured: 0 }), Ok(())));
    assert_eq!(judge(st(0), &format!("{ok}{child}"), 4).1, Err("listed 4 tests, its result counts 1".into()), "the last line is the binary's");
    assert_eq!(judge(st(9), "test a ... ok\n", 1).1, Err("killed by signal 9".into()));
    assert_eq!(judge(st(101 << 8), ok, 4).1, Err("failed (exit status: 101) though its result line counts no failed test".into()));
    let red = "test result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
    assert_eq!(judge(st(101 << 8), red, 4).1, Err(crate::testreg::hostrun::binary_tests_failed()), "only tests failed");
    assert_eq!(judge(st(1 << 8), red, 4).1, Err("failed (exit status: 1)".into()), "another status is more than its tests");
    assert_eq!(judge(st(101 << 8), red, 5).1, Err("listed 5 tests, its result counts 4".into()), "a lost test is more than its tests");
    let r = fake("short", &format!("echo 'test a ... ok'; {RESULT_OK}"), 3);
    let mut buf: Vec<u8> = Vec::new();
    let done = {
        let echo: Mutex<&mut (dyn Write + Send)> = Mutex::new(&mut buf);
        run_all(vec![r, fake("killed", "kill -9 $$", 1)], &BTreeMap::new(), None, &echo)
    };
    assert_eq!(done[0].result, Err("listed 3 tests, its result counts 2".into()));
    assert_eq!(done[1].result, Err("killed by signal 9".into()));
}

/// libtest's `test result` lines, `cargo test --doc`'s one per library included.
#[test]
fn result_lines_are_read() {
    let text = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\
        test result: FAILED. 7 passed; 2 failed; 1 ignored; 0 measured; 3 filtered out; finished in 1.50s\n";
    assert_eq!(result_lines(text), [Counts::default(), Counts { passed: 7, failed: 2, ignored: 1, measured: 0 }]);
    assert_eq!(result_lines("test result: ok. 7 passed\n"), []);
}

/// A binary weighs the tests libtest runs in it at once: its listed tests, at most its threads.
#[test]
fn a_binarys_weight_is_its_tests_at_once() {
    let mut r = fake("w", "", 500);
    assert_eq!(weight(&r), host_threads().min(500));
    r.bin.env.push((OsString::from("RUST_TEST_THREADS"), OsString::from("3")));
    assert_eq!(weight(&r), 3);
    r.listed = 0;
    assert_eq!(weight(&r), 1);
}

/// The order's seconds come from the tree's records: per binary its slowest test, any run.
#[test]
fn the_earlier_seconds_are_the_slowest_test_per_binary() {
    let root = scratch("secs");
    assert!(earlier_secs(&root).is_empty(), "no records: the build's order");
    for (path, s) in [("a", 1.5), ("b", 4.0)] {
        let run = Run::open(&root, RunKind::Gate).unwrap();
        let mut t = TestRec::new(crate::testreg::id::TestId::Host { krate: "fs-ext4".into(), target: "src/lib.rs".into(), path: path.into() }, crate::testreg::record::Outcome::Pass);
        t.secs = Some(s);
        run.test(&t);
    }
    assert_eq!(earlier_secs(&root).into_iter().collect::<Vec<_>>(), [("fs-ext4::src/lib.rs".to_string(), 4.0)]);
    crate::util::unstick(&root);
}

/// The binaries start the longest first by their earlier seconds; one without earlier seconds keeps the build's place
/// after them. Each weighs the whole budget here, so they run one by one and the blocks show the start order.
#[test]
fn the_longest_binary_starts_first() {
    let n = host_threads();
    let ready = ["a", "b", "c", "d"].map(|k| fake(k, "true", n));
    let secs: BTreeMap<String, f64> = [("a", 1.0), ("b", 3.0), ("c", 2.0)].iter().map(|(k, s)| (format!("fake::tests/{k}.rs"), *s)).collect();
    let mut buf: Vec<u8> = Vec::new();
    {
        let echo: Mutex<&mut (dyn Write + Send)> = Mutex::new(&mut buf);
        run_all(ready.into(), &secs, None, &echo);
    }
    let text = String::from_utf8(buf).unwrap();
    let order: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("     Running tests/")).map(|l| &l[..1]).collect();
    assert_eq!(order, ["b", "c", "a", "d"], "{text}");
}
