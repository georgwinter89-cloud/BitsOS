//! The ledger of `cargo xtask test` (TS-1; Georg 30.10., CONTRACTS section 4): from each run's result, which tests ran.
//! A test that ran in no run is RED; a test that belongs to a Mini-PC run counts through `host/tests/minipc/ran.txt`,
//! which the desk fills after the round (`host/tests/minipc/ktests.py --record`): its count is shown, a test without a
//! fresh record is a "stale" line, not red.
//!
//! The list of all tests is what the plain boot says about them, and it also names the runs: a test of another run
//! prints `KTEST skip <name>: class <class> belongs to another run`.
use crate::ktest::{self, Summary};
use crate::util::*;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The file the desk fills: `<test> <run> <yyyy-mm-dd> <generation>` per line, `#` comments.
pub const MINIPC_FILE: &str = "host/tests/minipc/ran.txt";
/// GP-ROUND: the same for the Gaming-PC's own tests (class `GamingPc`), filled by the desk after a remote round.
pub const GAMINGPC_FILE: &str = "host/tests/gamingpc/ran.txt";
/// A record older than this is stale: the test may have changed since the machine last ran it.
const STALE_DAYS: i64 = 30;
/// Boots of the gate's own table (`Run("gate/...")`), not scripts.
pub(crate) const GATE_PREFIX: &str = "gate/";

/// Where a test belongs, as far as the ledger cares.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Home {
    /// Any class whose run is the plain or the release boot; it shows as `ok` or `FAIL` there, or a QEMU-only class.
    Gate,
    /// `Run`/`RunHw`: that boot.
    Named(String),
    /// Only the real machine runs it.
    MiniPc,
    /// GP-ROUND: only the Gaming-PC runs it (class `GamingPc`), counted through [`GAMINGPC_FILE`] as the Mini-PC's
    /// through [`MINIPC_FILE`]: stale is a line, never red.
    GamingPc,
}

/// `class Run("nv/10-nvme") belongs to another run` -> where the test belongs. `None`: not such a line.
fn home_of(why: &str) -> Option<Home> {
    let class = why.strip_prefix("class ")?.strip_suffix(" belongs to another run")?;
    if let Some(r) = class.strip_prefix("Run(\"").or_else(|| class.strip_prefix("RunHw(\"")) {
        return Some(Home::Named(r.trim_end_matches("\")").to_string()));
    }
    Some(match class {
        "Program" | "Hardware" | "Picture" | "WithGeorg" => Home::MiniPc,
        "GamingPc" => Home::GamingPc,
        _ => Home::Gate,
    })
}

/// True if `why` is the kernel's line for a test of another run; anything else is a test that skipped itself.
pub fn is_other_run(why: &str) -> bool {
    home_of(why).is_some()
}

/// The first line of a scenario's output that says it skipped (`SKIP: gcc missing`, `SKIPPED, NOTHING CHECKED`,
/// `GREEN (SKIPPED: ...)`), whatever its exit code: Georg 30.10., a skip never passes for green.
pub fn skip_line(output: &str) -> Option<&str> {
    output.lines().map(str::trim).find(|t| {
        *t == "SKIP" || ["SKIP:", "SKIP ", "SKIPPED"].iter().any(|p| t.starts_with(p)) || t.contains("(SKIPPED")
    })
}

fn dir(root: &Path) -> PathBuf {
    xdir(root).join("ledger")
}

/// A fresh ledger for this gate.
pub fn start(root: &Path) -> Result<(), String> {
    let d = dir(root);
    // An earlier gate's names would count as run by this one.
    clear_dir(&d)?;
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))
}

/// Remembers the tests that passed in boot `name`, whoever started it (the gate, a scenario, a person by hand).
/// Nothing depends on this working: a boot whose names did not arrive shows in the ledger as a test that did not run
/// (red); a failed write is reported.
pub fn record_boot(root: &Path, name: &str, log: &str) {
    let s = ktest::parse(log);
    if s.ok.is_empty() {
        return;
    }
    let d = dir(root);
    let mut text = s.ok.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join("\n");
    text.push('\n');
    let file = d.join(format!("{name}.ok"));
    // One write in append mode: two boots of one name in parallel (a script's two QEMUs) must not lose each other's.
    let written = std::fs::create_dir_all(&d)
        .and_then(|()| std::fs::OpenOptions::new().append(true).create(true).open(&file))
        .and_then(|mut f| f.write_all(text.as_bytes()));
    report(written, || format!("ledger: cannot record boot {name} in {}", file.display()));
}

/// The serial logs a scenario keeps in its own folder: a script that kills `xtask qemu` itself leaves no other trace.
/// As with `record_boot`, a log that cannot be read leaves its tests in no run (red); the error is reported.
pub fn scan_run_dir(root: &Path, script: &str, run_dir: &Path) {
    let mut names = String::new();
    let mut todo = vec![run_dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        // A script may take its run dir away (pk/20, ul/31).
        for e in entries_reported(&d) {
            let p = e.path();
            // The entry itself, never a link's target: a Wine prefix in a run dir links z: to / (wn/50-window), and
            // following it walked the whole host.
            let Some(t) = report(e.file_type(), || format!("ledger: cannot tell the type of {}", p.display())) else { continue };
            if t.is_dir() {
                todo.push(p);
            } else if t.is_file() && p.extension().is_some_and(|x| x == "log" || x == "txt") && p.metadata().is_ok_and(|m| m.len() < 64 << 20) {
                let bytes = report(std::fs::read(&p), || format!("ledger: cannot read {}", p.display())).unwrap_or_default();
                let log = String::from_utf8_lossy(&bytes).into_owned();
                for (n, _) in ktest::parse(&log).ok {
                    names.push_str(&n);
                    names.push('\n');
                }
            }
        }
    }
    if !names.is_empty() {
        let d = dir(root);
        let file = d.join(format!("scenario-{}.ok", script.replace('/', "-")));
        report(std::fs::create_dir_all(&d).and_then(|()| std::fs::write(&file, names)), || format!("ledger: cannot record {}", file.display()));
    }
}

/// The scripts the plain boot's classes name: `host/tests/<name>.sh`.
pub fn scripts_named(plain: &Summary) -> BTreeSet<String> {
    plain
        .skips
        .iter()
        .filter_map(|(_, why)| match home_of(why) {
            Some(Home::Named(r)) if !r.starts_with(GATE_PREFIX) => Some(r),
            _ => None,
        })
        .collect()
}

/// One line of `ran.txt` as the ledger reads it: (test, date).
fn parse_ran(text: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let mut w = l.split_whitespace();
        if let (Some(t), Some(_run), Some(date)) = (w.next(), w.next(), w.next()) {
            let e = m.entry(t.to_string()).or_insert_with(String::new);
            if date > e.as_str() {
                *e = date.to_string();
            }
        }
    }
    m
}

/// Days since 1970 of a `yyyy-mm-dd` date (Howard Hinnant's days_from_civil).
pub fn days(date: &str) -> Option<i64> {
    let mut p = date.split('-');
    let (y, m, d): (i64, i64, i64) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?, p.next()?.parse().ok()?);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    Some(era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468)
}

fn today() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| (d.as_secs() / 86400) as i64)
}

/// What the ledger found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub total: usize,
    pub ran: usize,
    /// Tests in no run: the gate is red.
    pub nowhere: Vec<String>,
    /// Tests of the Mini-PC runs (no gate boot can run them).
    pub minipc: usize,
    pub minipc_fresh: usize,
    /// Mini-PC tests no round has ever recorded: they have a run by their class only, not yet in fact.
    pub minipc_never: usize,
    /// Mini-PC tests with no record or an old one, and records of tests that no longer exist.
    pub stale: Vec<String>,
    /// GP-ROUND: the Gaming-PC's tests, recorded fresh, never recorded, and stale (as the Mini-PC's).
    pub gamingpc: usize,
    pub gamingpc_fresh: usize,
    pub gamingpc_never: usize,
    pub gamingpc_stale: Vec<String>,
}

#[cfg(test)]
fn compute(universe: &[Summary], ran: &BTreeSet<String>, recorded: &BTreeMap<String, String>, now: i64) -> Report {
    compute_both(universe, ran, recorded, &BTreeMap::new(), now)
}

fn compute_both(universe: &[Summary], ran: &BTreeSet<String>, recorded: &BTreeMap<String, String>, gp_recorded: &BTreeMap<String, String>, now: i64) -> Report {
    let mut r = Report::default();
    let mut all: BTreeMap<&str, Option<Home>> = BTreeMap::new();
    for s in universe {
        for n in s.ok.iter().map(|(n, _)| n).chain(s.fails.iter().map(|(n, _)| n)) {
            all.entry(n).or_insert(None);
        }
        for (n, why) in &s.skips {
            let e = all.entry(n).or_insert(None);
            if e.is_none() {
                *e = home_of(why);
            }
        }
    }
    r.total = all.len();
    for (n, home) in &all {
        if ran.contains(*n) {
            r.ran += 1;
        } else if *home == Some(Home::GamingPc) {
            r.gamingpc += 1;
            match gp_recorded.get(*n) {
                Some(d) if days(d).is_some_and(|d| now - d <= STALE_DAYS) => r.gamingpc_fresh += 1,
                Some(d) => r.gamingpc_stale.push(format!("{n} (recorded {d})")),
                None => {
                    r.gamingpc_never += 1;
                    r.gamingpc_stale.push(n.to_string());
                }
            }
        } else if *home == Some(Home::MiniPc) {
            r.minipc += 1;
            match recorded.get(*n) {
                Some(d) if days(d).is_some_and(|d| now - d <= STALE_DAYS) => r.minipc_fresh += 1,
                Some(d) => r.stale.push(format!("{n} (recorded {d})")),
                None => {
                    r.minipc_never += 1;
                    r.stale.push(n.to_string());
                }
            }
        } else {
            let run = match home {
                Some(Home::Named(run)) => format!(" (run {run})"),
                _ => String::new(),
            };
            r.nowhere.push(format!("{n}{run}"));
        }
    }
    for n in recorded.keys() {
        if !all.contains_key(n.as_str()) {
            r.stale.push(format!("{n} (no such test any more)"));
        }
    }
    for n in gp_recorded.keys() {
        if !all.contains_key(n.as_str()) {
            r.gamingpc_stale.push(format!("{n} (no such test any more)"));
        }
    }
    r
}

/// Everything recorded by the boots since `start` (no folder: nothing recorded). What cannot be read is reported and
/// counts as not run, which is red.
fn ran_names(root: &Path) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    let d = dir(root);
    for e in entries_reported(&d) {
        if e.path().extension().is_some_and(|x| x == "ok") {
            let text = report(std::fs::read_to_string(e.path()), || format!("ledger: cannot read {}", e.path().display()));
            set.extend(text.unwrap_or_default().lines().map(String::from));
        }
    }
    set
}

/// A record file of the desk's rounds; none yet is no record. An unreadable one is reported and counts as none: its
/// tests show as stale, never as run.
fn read_ran(root: &Path, file: &str) -> BTreeMap<String, String> {
    let p = root.join(file);
    parse_ran(&report_absent(std::fs::read_to_string(&p), || format!("ledger: {}", p.display())).unwrap_or_default())
}

/// The gate's step: prints the report, `Err` when a test ran in no run.
pub fn check(root: &Path, universe: &[Summary]) -> Result<(), String> {
    check_with(root, universe, None)
}

/// An interim run's ledger: a test of `stable` that ran nowhere was left to the integrator's full run (not red);
/// `left` says how many tests the run left out in all. Every other test is counted as strictly as in `check`.
pub fn check_interim(root: &Path, universe: &[Summary], stable: &BTreeSet<String>, left: &str) -> Result<(), String> {
    check_with(root, universe, Some((stable, left)))
}

/// Moves the stable ones of `nowhere` (`name` or `name (run x)`) to the returned list.
fn split_left(r: &mut Report, stable: &BTreeSet<String>) -> Vec<String> {
    let (left, red) = std::mem::take(&mut r.nowhere).into_iter().partition(|n| stable.contains(before(n, " ")));
    r.nowhere = red;
    left
}

fn check_with(root: &Path, universe: &[Summary], interim: Option<(&BTreeSet<String>, &str)>) -> Result<(), String> {
    if universe.is_empty() {
        return Err("ledger: the plain boot left no result to count".into());
    }
    let recorded = read_ran(root, MINIPC_FILE);
    let gp_recorded = read_ran(root, GAMINGPC_FILE);
    let mut r = compute_both(universe, &ran_names(root), &recorded, &gp_recorded, today());
    let left = interim.map(|(st, _)| split_left(&mut r, st)).unwrap_or_default();
    println!(
        "ledger: {} tests: {} ran in a gate boot, {} belong to the Mini-PC runs ({} recorded within {STALE_DAYS} days, {} declared but never run there), {} in no run",
        r.total,
        r.ran,
        r.minipc,
        r.minipc_fresh,
        r.minipc_never,
        r.nowhere.len()
    );
    if let Some((_, line)) = interim {
        println!("ledger: {line}");
        if !left.is_empty() {
            println!("ledger: of them in no run of this boot ({}): {}", left.len(), left.join(", "));
        }
    }
    if !r.stale.is_empty() {
        println!("ledger: Mini-PC stale ({}, {MINIPC_FILE}, not red): {}", r.stale.len(), r.stale.join(", "));
    }
    if r.gamingpc > 0 || !r.gamingpc_stale.is_empty() {
        println!(
            "ledger: {} tests belong to the Gaming-PC runs ({} recorded within {STALE_DAYS} days, {} declared but never run there)",
            r.gamingpc, r.gamingpc_fresh, r.gamingpc_never
        );
    }
    if !r.gamingpc_stale.is_empty() {
        println!("ledger: Gaming-PC stale ({}, {GAMINGPC_FILE}, not red): {}", r.gamingpc_stale.len(), r.gamingpc_stale.join(", "));
    }
    if r.nowhere.is_empty() {
        Ok(())
    } else {
        for n in &r.nowhere {
            println!("ledger: IN NO RUN: {n}");
        }
        // The names in the message let `xtask reds` tell a ledger red that follows from a red boot from one of its own.
        Err(format!("{} test(s) ran in no run: {}", r.nowhere.len(), r.nowhere.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &str = "KTEST start count=6 filter=\nKTEST ok a.plain (1 ms)\n\
        KTEST skip b.nv: class Run(\"nv/10-nvme\") belongs to another run\n\
        KTEST skip c.nv: class RunHw(\"nv/10-nvme\") belongs to another run\n\
        KTEST skip d.prog: class Program belongs to another run\n\
        KTEST skip e.hw: class Hardware belongs to another run\n\
        KTEST skip f.gate: class Run(\"gate/nmi-nested\") belongs to another run\n\
        KTEST done passed=1 failed=0 skipped=5\n";

    /// A run dir's links are not followed: wn/50-window's Wine prefix links z: to /, and a log beyond a link is not
    /// the run's.
    #[test]
    fn a_run_dirs_links_are_not_followed() {
        let root = std::env::temp_dir().join(format!("xt-ledger-links-{}", std::process::id()));
        let (run, outside) = (root.join("run"), root.join("outside"));
        std::fs::create_dir_all(run.join("prefix/dosdevices")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(run.join("serial.log"), "KTEST ok a.inside (1 ms)\n").unwrap();
        std::fs::write(outside.join("other.log"), "KTEST ok b.outside (1 ms)\n").unwrap();
        std::os::unix::fs::symlink(&outside, run.join("prefix/dosdevices/z:")).unwrap();
        std::os::unix::fs::symlink(outside.join("other.log"), run.join("linked.log")).unwrap();
        scan_run_dir(&root, "wn/50-window", &run);
        let names = std::fs::read_to_string(dir(&root).join("scenario-wn-50-window.ok")).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(names, "a.inside\n");
    }

    #[test]
    fn classes_are_read_from_the_skip_lines() {
        assert_eq!(home_of("class Run(\"nv/10-nvme\") belongs to another run"), Some(Home::Named("nv/10-nvme".into())));
        assert_eq!(home_of("class RunHw(\"a/b\") belongs to another run"), Some(Home::Named("a/b".into())));
        assert_eq!(home_of("class Program belongs to another run"), Some(Home::MiniPc));
        assert_eq!(home_of("class QemuOnly belongs to another run"), Some(Home::Gate));
        assert_eq!(home_of("no NVMe controller"), None);
        assert!(!is_other_run("no NVMe controller"));
    }

    #[test]
    fn a_scenario_that_says_it_skipped_is_found() {
        for (out, want) in [
            ("== 1\nSKIP: gcc missing\n", Some("SKIP: gcc missing")),
            ("SKIPPED, NOTHING CHECKED: no tree\n", Some("SKIPPED, NOTHING CHECKED: no tree")),
            ("GREEN (SKIPPED: no glue)\n", Some("GREEN (SKIPPED: no glue)")),
            ("ok   a\nSKIP MCP reboot listener: node missing\n", Some("SKIP MCP reboot listener: node missing")),
            ("  SKIP (errlvl): no watch\n", Some("SKIP (errlvl): no watch")),
            ("SKIP\n", Some("SKIP")),
            // Not a skip of the scenario: a ktest of another run, a TAP line of a suite's known lines, a variable.
            ("KTEST skip a.b: class Program belongs to another run\n", None),
            ("known test-run: ok 2 x # SKIP no FUSE support  (desk)\n", None),
            ("export MTOOLS_SKIP_CHECK=1\nSKIPPY\n", None),
            ("green\n", None),
        ] {
            assert_eq!(skip_line(out), want, "{out:?}");
        }
    }

    #[test]
    fn the_plain_boot_names_the_scripts() {
        let s = ktest::parse(PLAIN);
        assert_eq!(scripts_named(&s).into_iter().collect::<Vec<_>>(), ["nv/10-nvme"]);
    }

    #[test]
    fn a_test_in_no_run_is_named_with_its_run() {
        let s = ktest::parse(PLAIN);
        let ran: BTreeSet<String> = ["a.plain", "c.nv"].map(String::from).into();
        let r = compute(std::slice::from_ref(&s), &ran, &BTreeMap::new(), 0);
        assert_eq!(r.total, 6);
        assert_eq!(r.ran, 2);
        assert_eq!(r.minipc, 2);
        assert_eq!(r.nowhere, ["b.nv (run nv/10-nvme)", "f.gate (run gate/nmi-nested)"]);
        assert_eq!(r.stale, ["d.prog", "e.hw"]);
    }

    #[test]
    fn a_fresh_record_counts_and_an_old_one_is_stale() {
        let s = ktest::parse(PLAIN);
        let ran: BTreeSet<String> = ["a.plain", "b.nv", "c.nv", "f.gate"].map(String::from).into();
        let rec = parse_ran("# round\nd.prog desktop 2026-11-03 85\ne.hw desktop 2026-01-01 70\ngone.test bare 2026-11-03 85\n");
        let r = compute(std::slice::from_ref(&s), &ran, &rec, days("2026-11-10").unwrap());
        assert!(r.nowhere.is_empty());
        assert_eq!(r.minipc_fresh, 1);
        assert_eq!(r.stale, ["e.hw (recorded 2026-01-01)", "gone.test (no such test any more)"]);
    }

    /// GP-ROUND: a Gaming-PC test is never red for not running in a gate boot, and is counted by its own file.
    #[test]
    fn gaming_pc_tests_are_counted_by_their_own_record_and_never_red() {
        let s = ktest::parse("KTEST ok a (1 ms)\nKTEST skip g.rtl: class GamingPc belongs to another run\n\
            KTEST skip g.old: class GamingPc belongs to another run\nKTEST skip h.hw: class Hardware belongs to another run\n\
            KTEST done passed=1 failed=0 skipped=3\n");
        assert_eq!(home_of("class GamingPc belongs to another run"), Some(Home::GamingPc));
        let ran: BTreeSet<String> = ["a"].map(String::from).into();
        let gp = parse_ran("g.rtl remote 2026-11-14 158\ng.old remote 2026-01-01 1\ngone gp 2026-11-14 158\n");
        let r = compute_both(std::slice::from_ref(&s), &ran, &BTreeMap::new(), &gp, days("2026-11-15").unwrap());
        assert!(r.nowhere.is_empty(), "{:?}", r.nowhere);
        assert_eq!((r.gamingpc, r.gamingpc_fresh, r.gamingpc_never), (2, 1, 0));
        assert_eq!(r.gamingpc_stale, ["g.old (recorded 2026-01-01)", "gone (no such test any more)"]);
        assert_eq!((r.minipc, r.stale.clone()), (1, alloc_vec(&["h.hw"])));
        let none = compute(std::slice::from_ref(&s), &ran, &BTreeMap::new(), 0);
        assert_eq!((none.gamingpc, none.gamingpc_never, none.nowhere.len()), (2, 2, 0));
    }

    fn alloc_vec(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_test_that_ran_both_ways_counts_once() {
        let a = ktest::parse("KTEST ok x (1 ms)\nKTEST skip y: class Safe belongs to another run\nKTEST done passed=1 failed=0 skipped=1\n");
        let b = ktest::parse("KTEST skip x: class QemuOnly belongs to another run\nKTEST ok y (1 ms)\nKTEST done passed=1 failed=0 skipped=1\n");
        let ran: BTreeSet<String> = ["x", "y"].map(String::from).into();
        let r = compute(&[a, b], &ran, &BTreeMap::new(), 0);
        assert_eq!((r.total, r.ran, r.nowhere.len()), (2, 2, 0));
    }

    /// `ktest::Class::ALL` through the kernel's rule and the ledger's reading of the kernel's line: a new class that
    /// the ledger files under the wrong home fails here.
    #[test]
    fn the_ledger_reads_every_class_as_the_kernel_runs_it() {
        for &c in ::ktest::Class::ALL {
            let line = format!("class {c:?} belongs to another run");
            let want = match c {
                ::ktest::Class::Run(r) | ::ktest::Class::RunHw(r) => {
                    assert!(c.runs_here(true, false, r) && !c.runs_here(true, false, ""), "{c:?}");
                    Home::Named(r.to_string())
                }
                _ if c.runs_here(true, false, "") || c.runs_here(true, true, "") => Home::Gate,
                // GP-ROUND: a real machine's class whose machine is the Gaming-PC.
                _ if c.on_machine(true) && !c.on_machine(false) => {
                    assert!(c.runs_here(false, false, ""), "{c:?}");
                    Home::GamingPc
                }
                _ => {
                    assert!(c.runs_here(false, false, "") || !c.runs_here(true, false, ""), "{c:?}");
                    Home::MiniPc
                }
            };
            assert_eq!(home_of(&line), Some(want), "{c:?}");
        }
    }

    /// The register's fixed runs (testreg/runs.rs) and the ledger's homes say the same of every class.
    #[test]
    fn the_registers_runs_match_the_ledgers_homes() {
        use crate::testreg::runs::{FixedRun, class_runs};
        for &c in ::ktest::Class::ALL {
            let text = format!("{c:?}");
            let cr = class_runs(&text).unwrap();
            let has = |r: FixedRun| cr.runs.contains(&r);
            let minipc = has(FixedRun::MinipcDesktop) || has(FixedRun::MinipcBare) || has(FixedRun::MinipcHand);
            match home_of(&format!("class {text} belongs to another run")).unwrap() {
                Home::Named(n) => assert_eq!(cr.named, Some(n), "{text}"),
                Home::MiniPc => assert!(!has(FixedRun::Gate) && minipc, "{text}"),
                Home::GamingPc => assert_eq!(cr.runs, [FixedRun::Gamingpc], "{text}"),
                Home::Gate => assert!(has(FixedRun::Gate) && cr.named.is_none(), "{text}"),
            }
        }
    }

    fn scratch(what: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("xtask-ledger-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn check_is_red_for_a_test_in_no_run_and_green_when_only_minipc_tests_are_stale() {
        let root = scratch("check");
        let s = ktest::parse(PLAIN);
        start(&root).unwrap();
        record_boot(&root, "plain", "KTEST ok a.plain (1 ms)\n");
        record_boot(&root, "nv", "KTEST ok c.nv (1 ms)\nKTEST ok b.nv (1 ms)\n");
        let e = check(&root, std::slice::from_ref(&s)).unwrap_err();
        assert!(e.starts_with("1 test(s)"), "{e}");
        record_boot(&root, "nmi", "KTEST ok f.gate (1 ms)\n");
        check(&root, std::slice::from_ref(&s)).unwrap();
        let r = compute(std::slice::from_ref(&s), &ran_names(&root), &BTreeMap::new(), 0);
        assert_eq!((r.minipc, r.minipc_fresh, r.minipc_never, r.stale.len()), (2, 0, 2, 2));
        assert!(check(&root, &[]).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The red's message names each missed test with its run in the form `xtask reds` reads back (a ledger red that
    /// follows from a red boot is told from one of its own by these names).
    #[test]
    fn the_reds_message_names_the_missed_tests_as_xtask_reds_reads_them() {
        let root = scratch("names");
        let s = ktest::parse(PLAIN);
        start(&root).unwrap();
        record_boot(&root, "nv", "KTEST ok c.nv (1 ms)\n");
        let e = check(&root, std::slice::from_ref(&s)).unwrap_err();
        let named = |n: &str, r: Option<&str>| (n.to_string(), r.map(String::from));
        assert_eq!(crate::reds::derive::ledger_names(&e), Some(vec![named("a.plain", None), named("b.nv", Some("nv/10-nvme")), named("f.gate", Some("gate/nmi-nested"))]));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_interim_ledger_leaves_only_stable_tests_to_the_full_run() {
        let root = scratch("interim");
        let s = ktest::parse(PLAIN);
        start(&root).unwrap();
        record_boot(&root, "plain", "KTEST ok a.plain (1 ms)\nKTEST ok c.nv (1 ms)\n");
        let stable: BTreeSet<String> = ["f.gate"].map(String::from).into();
        // b.nv is not stable: red in both modes.
        assert!(check_interim(&root, std::slice::from_ref(&s), &stable, "1 stable test left").is_err());
        assert!(check(&root, std::slice::from_ref(&s)).is_err());
        let stable: BTreeSet<String> = ["b.nv", "f.gate"].map(String::from).into();
        check_interim(&root, std::slice::from_ref(&s), &stable, "2 stable tests left").unwrap();
        // The full run stays as strict as before: a stable test that did not run is red.
        let e = check(&root, std::slice::from_ref(&s)).unwrap_err();
        assert!(e.starts_with("2 test(s)"), "{e}");
        let mut r = compute(std::slice::from_ref(&s), &ran_names(&root), &BTreeMap::new(), 0);
        assert_eq!(split_left(&mut r, &stable), ["b.nv (run nv/10-nvme)", "f.gate (run gate/nmi-nested)"]);
        assert!(r.nowhere.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_boots_of_one_name_lose_nothing() {
        let root = scratch("append");
        start(&root).unwrap();
        std::thread::scope(|t| {
            for b in 0..4 {
                let root = &root;
                t.spawn(move || {
                    for i in 0..50 {
                        record_boot(root, "same", &format!("KTEST ok t{b}.{i} (1 ms)\n"));
                    }
                });
            }
        });
        assert_eq!(ran_names(&root).len(), 200);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Made honest: an earlier gate's ledger that cannot be taken away is red, its names never count for this gate.
    /// Outcome 3: a boot whose names cannot be written is reported, and its tests stay in no run (red).
    #[test]
    fn a_stuck_ledger_is_red_and_a_lost_record_is_reported() {
        let root = scratch("stuck");
        crate::util::stuck_dir(&dir(&root));
        assert!(start(&root).unwrap_err().starts_with("cannot clear"));
        crate::util::unstick(&dir(&root));
        start(&root).unwrap();
        std::fs::set_permissions(dir(&root), std::os::unix::fs::PermissionsExt::from_mode(0o500)).unwrap();
        crate::util::take_warnings();
        record_boot(&root, "plain", "KTEST ok a.plain (1 ms)\n");
        assert!(crate::util::take_warnings()[0].contains("cannot record boot plain"));
        assert!(ran_names(&root).is_empty());
        crate::util::unstick(&dir(&root));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dates() {
        assert_eq!(days("1970-01-01"), Some(0));
        assert_eq!(days("2026-11-03").unwrap() - days("2026-10-04").unwrap(), 30);
        assert_eq!(days("nonsense"), None);
    }
}
