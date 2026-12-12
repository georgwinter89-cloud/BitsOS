//! Host tests of the derived reds, with records shaped as the W51 and W52 gates wrote them.
use super::*;
use crate::testreg::record::RunKind;

pub fn rec(id: &str, result: &str, step: Option<&str>, message: Option<&str>) -> Rec {
    Rec {
        run: "2026-11-26-200000-gate-1".into(),
        kind: RunKind::Gate,
        id: id.into(),
        result: Outcome::from_word(result).unwrap(),
        secs: None,
        boot: None,
        step: step.map(String::from),
        message: message.map(String::from),
        load1: None,
    }
}

fn roles(recs: &[Rec]) -> Vec<(String, Role)> {
    reds(recs).unwrap().into_iter().map(|r| (r.id.to_string(), r.role)).collect()
}

fn id(s: &str) -> TestId {
    TestId::parse(s).unwrap()
}

/// W52: a ktest red in the release boot and a scenario red; the boot and the scenario step are collectors, and the
/// ledger's red follows from the scenario whose test it missed.
#[test]
fn the_ledger_follows_from_the_boot_it_missed() {
    let recs = [
        rec("ktest:in.tty.raw_input", "fail", Some("ktest release"), Some("raw bytes [] (crates/console/src/ktests_in4.rs:164)")),
        rec("ktest:a.green", "pass", Some("ktest release"), None),
        rec("step:ktest release", "fail", Some("ktest release"), Some("ktest: red")),
        rec("scenario:gx/10-boot", "fail", Some("scenario boots"), Some("exit status: 1 (log x)")),
        rec("step:scenario boots", "fail", Some("scenario boots"), Some("gx/10-boot: exit status: 1 (log x)")),
        rec("step:ledger", "fail", Some("ledger"), Some("1 test(s) ran in no run: gx.hw.boot_thread (run gx/10-boot)")),
        rec("step:measure build", "pass", Some("measure build"), None),
    ];
    assert_eq!(roles(&recs), [
        ("ktest:in.tty.raw_input".to_string(), Role::Own),
        ("step:ktest release".to_string(), Role::Collector(1)),
        ("scenario:gx/10-boot".to_string(), Role::Own),
        ("step:scenario boots".to_string(), Role::Collector(1)),
        ("step:ledger".to_string(), Role::Follows(vec![id("scenario:gx/10-boot")])),
    ]);
}

/// A ledger red with a missed test that no earlier red explains is its own; one without names is too.
#[test]
fn a_ledger_red_no_boot_explains_is_its_own() {
    let recs = [
        rec("scenario:gx/10-boot", "fail", Some("scenario boots"), None),
        rec("step:ledger", "fail", Some("ledger"), Some("2 test(s) ran in no run: gx.hw.boot_thread (run gx/10-boot), mm.new.test")),
    ];
    assert_eq!(roles(&recs)[1].1, Role::Own);
    // A test of no run follows from a red ktest boot step (a boot that hung leaves its tests unrecorded).
    let hung = [
        rec("step:ktest", "fail", Some("ktest"), Some("ktest: red")),
        rec("scenario:gx/10-boot", "fail", Some("scenario boots"), None),
        rec("step:ledger", "fail", Some("ledger"), Some("2 test(s) ran in no run: gx.hw.boot_thread (run gx/10-boot), mm.new.test")),
    ];
    assert_eq!(roles(&hung)[2].1, Role::Follows(vec![id("scenario:gx/10-boot"), id("step:ktest")]));
    assert_eq!(roles(&[rec("step:ledger", "fail", None, Some("3 test(s) ran in no run"))])[0].1, Role::Own);
    assert_eq!(ledger_names("2 test(s) ran in no run: a.b (run x/y), c.d"), Some(vec![("a.b".into(), Some("x/y".into())), ("c.d".into(), None)]));
}

/// W51: the measure build failed on a full disk, then the warnings' builds; the warnings follow from it. A warnings
/// red that counts warnings is its own.
#[test]
fn a_build_red_follows_from_the_first_failed_build() {
    let recs = [
        rec("step:measure build", "fail", Some("measure build"), Some("cargo build (kernel, --cfg bitsos_fd_measure): failed (exit status: 101)")),
        rec("step:warnings", "fail", Some("warnings"), Some("host crates: the build failed (exit status: 101)")),
    ];
    assert_eq!(roles(&recs), [
        ("step:measure build".to_string(), Role::Own),
        ("step:warnings".to_string(), Role::Follows(vec![id("step:measure build")])),
    ]);
    let own = [
        rec("step:measure build", "fail", Some("measure build"), Some("cargo build (kernel): failed (exit status: 101)")),
        rec("step:warnings", "fail", Some("warnings"), Some("compiler warnings (CONTRACTS §4): host crates: 2")),
    ];
    assert_eq!(roles(&own)[1].1, Role::Own);
    // A step whose red tests are listed is no failed build.
    let tests_red = [
        rec("host:a::src/lib.rs::t", "fail", Some("host tests"), Some("x")),
        rec("step:host tests", "fail", Some("host tests"), Some("cargo test (host crates): failed (exit status: 101)")),
        rec("step:warnings", "fail", Some("warnings"), Some("host crates: the build failed (exit status: 101)")),
    ];
    assert_eq!(roles(&tests_red)[2].1, Role::Own);
}

/// A scenario whose boot's ktest is red is its own red all the same: its script's RED line need not be that test's
/// (nv/43's fsck line is the script's own check); a red record of no identity's form is an error.
#[test]
fn a_scenario_is_its_own_red_beside_its_boots_tests() {
    let recs = [
        rec("ktest:nv.boot.esp", "fail", Some("nv/43-boot-nvme"), Some("no ESP")),
        rec("scenario:nv/43-boot-nvme", "fail", Some("scenario boots"), Some("RED: B: fsck.fat -n is not clean")),
    ];
    assert_eq!(roles(&recs)[1].1, Role::Own);
    assert!(reds(&[rec("mm.alloc", "fail", None, None)]).is_err());
}

/// A step with red tests under it collects them only when its message says nothing else: a boot that hung or
/// panicked, a host binary that died, a scenario step's script that is not red itself are the step's own reds.
#[test]
fn a_step_collects_its_tests_only_when_its_message_says_nothing_else() {
    let t = rec("ktest:mm.alloc.x", "fail", Some("ktest"), Some("3 != 4"));
    let boot = |m: &str| roles(&[t.clone(), rec("step:ktest", "fail", Some("ktest"), Some(m))])[1].1.clone();
    assert_eq!(boot(crate::ktest::RED), Role::Collector(1));
    assert_eq!(boot("ktest: red; ktest: stopped: no new serial line for 180 s (a hang) or the ceiling of 3600 s; last result before it: none"), Role::Own);
    assert_eq!(boot("ktest: red; ktest: PANIC page fault at 0x10"), Role::Own);
    let h = rec("host:a::src/lib.rs::t", "fail", Some("host tests"), Some("x"));
    let host = |m: &str| roles(&[h.clone(), rec("step:host tests", "fail", Some("host tests"), Some(m))])[1].1.clone();
    assert_eq!(host(&crate::testreg::hostrun::tests_failed("cargo test (host crates)")), Role::Collector(1));
    assert_eq!(host("cargo test (host crates): failed (exit status: 101); process didn't exit successfully: `/t/b-2` (signal: 11, SIGSEGV)"), Role::Own);
    let sc = rec("scenario:gx/10-boot", "fail", Some("scenario boots"), None);
    let step = |m: &str| roles(&[sc.clone(), rec("step:scenario boots", "fail", Some("scenario boots"), Some(m))])[1].1.clone();
    assert_eq!(step("gx/10-boot: exit status: 1 (log x)"), Role::Collector(1));
    assert_eq!(step("gx/10-boot: exit status: 1 (log x); gx/99-gone: no such script host/tests/gx/99-gone.sh"), Role::Own);
    assert_eq!(step(&format!("gx/10-boot: exit status: 1 (log x); gx/1{}", crate::testreg::record::CUT_MARK)), Role::Own, "a cut list may have lost a script's own red");
    // A step of another kind (a host script) is its own red whatever runs under its name.
    let s = rec("ktest:a.b", "fail", Some("gm drmtrace tools"), None);
    assert_eq!(roles(&[s, rec("step:gm drmtrace tools", "fail", Some("gm drmtrace tools"), Some("exit status: 1"))])[1].1, Role::Own);
}

/// A ledger red follows from a ktest boot only when the boot itself was red (a hang leaves tests unrun); a boot red only
/// by its tests ran them all. A ledger message cut to its record's size is its own red: the names it lost may have no
/// cause.
#[test]
fn a_ledger_red_follows_only_from_a_boot_red_itself_and_never_when_cut() {
    let ledger = rec("step:ledger", "fail", Some("ledger"), Some("1 test(s) ran in no run: mm.new.test"));
    let only_tests = [rec("ktest:a.b", "fail", Some("ktest"), Some("x")), rec("step:ktest", "fail", Some("ktest"), Some(crate::ktest::RED)), ledger.clone()];
    assert_eq!(roles(&only_tests)[2].1, Role::Own);
    let hung = [rec("ktest:a.b", "fail", Some("ktest"), Some("x")), rec("step:ktest", "fail", Some("ktest"), Some("ktest: red; ktest: no `KTEST done` line")), ledger];
    assert_eq!(roles(&hung)[2].1, Role::Follows(vec![id("step:ktest")]));
    let cut = format!("1 test(s) ran in no run: gx.hw.boot_thread (run gx/10-boot), mm.ne{}", crate::testreg::record::CUT_MARK);
    let recs = [rec("scenario:gx/10-boot", "fail", Some("scenario boots"), None), rec("step:ledger", "fail", Some("ledger"), Some(&cut))];
    assert_eq!(ledger_names(&cut), None);
    assert_eq!(roles(&recs)[1].1, Role::Own);
}

/// Only the build steps follow from an earlier failed build: another step whose message says a build failed is its
/// own red.
#[test]
fn only_a_build_step_follows_from_a_failed_build() {
    let recs = [
        rec("step:measure build", "fail", Some("measure build"), Some("cargo build (kernel): failed (exit status: 101)")),
        rec("step:host tests", "fail", Some("host tests"), Some("cargo test (host crates): failed (exit status: 101)")),
    ];
    assert_eq!(roles(&recs)[1].1, Role::Own);
}
