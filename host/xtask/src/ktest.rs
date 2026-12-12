//! `xtask ktest`: boot the ktest kernel in QEMU (one instance per filter, in parallel) and read the COM1 protocol.
use crate::image::{self, BuildOpts, ImageOpts};
use crate::qemu::{self, QemuOpts};
use crate::testreg::record::{Phase, Run, RunKind};
use crate::util::*;
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub started: Option<(u32, String)>,
    /// Each passed test with its milliseconds; a line a script wrote (`(checked by this script)`) has none.
    pub ok: Vec<(String, Option<u64>)>,
    pub fails: Vec<(String, String)>,
    pub skips: Vec<(String, String)>,
    pub done: Option<(u32, u32, u32)>,
    pub panic: Option<String>,
    /// `KTEST note <test>: <text>` lines: the kernel writes one only when something went wrong after a test
    /// that may still say `ok` (the boot-stack canary was reached, another CPU missed its NMI sample).
    pub notes: Vec<(String, String)>,
}

fn field(line: &str, key: &str) -> Option<u32> {
    let i = line.find(key)? + key.len();
    line[i..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// Lines may carry a CR, a prefix from firmware output, or interleaved noise; only `KTEST ` lines count.
pub fn parse(log: &str) -> Summary {
    let mut s = Summary::default();
    for raw in log.lines() {
        let Some(at) = raw.find("KTEST ") else { continue };
        let l = raw[at + 6..].trim();
        if let Some(r) = l.strip_prefix("start") {
            let filter = r.split("filter=").nth(1).unwrap_or("").trim().to_string();
            s.started = Some((field(r, "count=").unwrap_or(0), filter));
        } else if let Some(r) = l.strip_prefix("ok ") {
            let (n, rest) = r.split_once(" (").unwrap_or((r, ""));
            let ms = rest.strip_suffix(" ms)").and_then(|m| m.trim().parse().ok());
            s.ok.push((n.trim().to_string(), ms));
        } else if let Some(r) = l.strip_prefix("FAIL ") {
            let (n, why) = r.split_once(": ").or_else(|| r.strip_suffix(':').map(|n| (n, ""))).unwrap_or((r, ""));
            s.fails.push((n.trim().to_string(), why.trim().to_string()));
        } else if let Some(r) = l.strip_prefix("skip ") {
            let (n, why) = r.split_once(": ").or_else(|| r.strip_suffix(':').map(|n| (n, ""))).unwrap_or((r, ""));
            s.skips.push((n.trim().to_string(), why.trim().to_string()));
        } else if let Some(r) = l.strip_prefix("note ") {
            let (n, why) = r.split_once(": ").unwrap_or((r, ""));
            s.notes.push((n.trim().to_string(), why.trim().to_string()));
        } else if l.starts_with("done") {
            s.done = Some((field(l, "passed=").unwrap_or(0), field(l, "failed=").unwrap_or(0), field(l, "skipped=").unwrap_or(0)));
        } else if let Some(r) = l.strip_prefix("PANIC") {
            s.panic = Some(r.trim().to_string());
        }
    }
    s
}

impl Summary {
    /// Reasons this run is red (empty = green).
    pub fn problems(&self) -> Vec<String> {
        self.problem_list().into_iter().map(|(p, _)| p).collect()
    }

    /// The problems a test's own record carries: a FAIL, note or skip of a ktest name. The others (a panic, a missing
    /// or wrong done line, a FAIL of no ktest name) are the boot's, and its step's red names them.
    pub fn tests_problems(&self) -> Vec<String> {
        self.problem_list().into_iter().filter(|(_, test)| *test).map(|(p, _)| p).collect()
    }

    /// Each reason with whether it is a test's own.
    fn problem_list(&self) -> Vec<(String, bool)> {
        let named = |n: &str| crate::stable::is_ktest_name(n);
        let mut p = Vec::new();
        for (n, w) in &self.fails {
            p.push((format!("FAIL {n}: {w}"), named(n)));
        }
        // A note makes the run red: a stack overflow into the boot stack's canary (INT-W28) or a silent CPU
        // after a test is a defect the test's own `ok` does not see.
        for (n, w) in &self.notes {
            p.push((format!("NOTE {n}: {w}"), named(n)));
        }
        if let Some(m) = &self.panic {
            p.push((format!("PANIC {m}"), false));
        }
        // Georg 30.10.: a test of another run is the only `skip` there is. Any other reason is a test that ended
        // itself as skipped: not passed, not a run (TS-1).
        for (n, w) in &self.skips {
            if !crate::ledger::is_other_run(w) {
                p.push((format!("SKIP {n}: {w} (a test that cannot do its work is FAIL)"), named(n)));
            }
        }
        match self.done {
            None => p.push(("no `KTEST done` line".into(), false)),
            Some((_, f, _)) if f > 0 && self.fails.is_empty() => p.push((format!("done line says failed={f}"), false)),
            _ => {}
        }
        p
    }
}

/// The ceiling of one ktest boot in seconds (`--timeout` changes it). History: 120 s (A1), 300 s (A2), 600 s
/// (INT-W21), each time raised because more tests made the gate red with zero failures in whatever test ran at the
/// budget, never a hang. Since wave 46 (20.11.2026: 1527 tests passed in 595 s, then the budget) a boot ends on
/// silence instead (`QUIET_S`), as a hang shows itself, and this ceiling only guards against a boot that keeps
/// printing forever.
pub const DEFAULT_TIMEOUT_S: u64 = 3600;

/// A ktest boot whose serial log has not grown for this long hangs: every test prints its result, and the longest
/// silence measured in a loaded gate is 53 s (a test's own 60 s kill of a stuck program, wave 45's gate).
pub const QUIET_S: u64 = 180;

pub struct KtestOpts {
    /// The boot's name: its image, its QEMU, its serial log and its records; a boot of several filters names each of
    /// them `<name>-<filter>`.
    pub name: String,
    pub filters: Vec<String>,
    pub timeout: u64,
    pub build: BuildOpts,
    /// More CONFIG lines (`--config-extra "k=v;k2=v2"`), e.g. `ktest_hw=on;ktest_nmi_check=on`.
    pub config: Vec<String>,
    /// Network card for the boots (`none|user|virtio|igb`); the gate uses virtio so NW/MC tests see a card.
    pub net: String,
    /// QEMU arguments after `--` (extra devices for topology tests).
    pub extra: Vec<String>,
    /// Tests every boot leaves out by name (`xtask test --interim`: the stable ones; see `stable::ktest_exclude`).
    pub exclude: Vec<String>,
    /// Where each test's result goes, and the step the records name (the gate's step, or the scenario that started
    /// `xtask ktest`).
    pub results: Option<(Run, String)>,
}

/// The name of each boot of `o` with its filter. Names, not places in a list: the records of one boot are found
/// again by its name in the next run.
pub fn boots(o: &KtestOpts) -> Vec<(String, String)> {
    let n = o.filters.len();
    o.filters.iter().map(|f| (label(&o.name, f, n), f.clone())).collect()
}

fn label(base: &str, f: &str, n: usize) -> String {
    if n == 1 {
        return base.into();
    }
    let clean: String = f.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    format!("{base}-{}", if clean.is_empty() { "all".into() } else { clean })
}

/// Two HDA controllers with a duplex codec each, playing into WAV files of the run (never the host's sound
/// devices), so the sound ktests (sn.hda.*, sn.mix.two/switch/resample) have their device (SN-2 CR 4, SN-3 CR 1).
/// Every `xtask ktest` boot has them: inside its run a test without its device is FAIL.
fn audio_args(root: &Path, name: &str) -> Vec<String> {
    let dir = root.join("target/xtask/runs/gate-audio");
    report(std::fs::create_dir_all(&dir), || format!("cannot make {} for the boots' sound files", dir.display()));
    let mut v = Vec::new();
    for i in 0..2 {
        let wav = dir.join(format!("{name}{i}.wav"));
        report_absent(std::fs::remove_file(&wav), || format!("cannot remove the old {}", wav.display()));
        v.extend([
            "-audiodev".to_string(),
            format!("wav,id=a{i},path={},out.frequency=48000,out.channels=2,out.format=s16", wav.display()),
            "-device".to_string(),
            format!("intel-hda,id=h{i}"),
            "-device".to_string(),
            format!("hda-duplex,bus=h{i}.0,audiodev=a{i},mixer=off"),
        ]);
    }
    v
}

/// One line per kind of class for the tests of other runs: they are many, and their names are in the log.
fn other_runs_line(s: &Summary) -> Option<String> {
    let mut m: std::collections::BTreeMap<&str, u32> = std::collections::BTreeMap::new();
    for (_, w) in &s.skips {
        if let Some(c) = w.strip_prefix("class ").and_then(|c| c.strip_suffix(" belongs to another run")) {
            *m.entry(c).or_insert(0) += 1;
        }
    }
    if m.is_empty() {
        return None;
    }
    Some(m.iter().map(|(c, n)| format!("{c} {n}")).collect::<Vec<_>>().join(", "))
}

/// The step's red when only tests of its boots are red: each of them has its record, so `xtask reds` reads the step
/// as a collector of them. A red of a boot itself (a hang, a panic, no done line, its count) is named after it.
pub const RED: &str = "ktest: red";

/// A step's verdict over its boots: green when none is red, `RED` when only their tests are, else `RED; <boot>:
/// <problem>; ...` with each problem of a boot itself.
pub fn verdict(boots: &[&Boot]) -> Result<(), String> {
    if boots.iter().all(|b| b.problems.is_empty()) {
        return Ok(());
    }
    let own: Vec<String> = boots.iter().flat_map(|b| b.own().into_iter().map(move |p| format!("{}: {p}", b.name))).collect();
    if own.is_empty() { Err(RED.into()) } else { Err(format!("{RED}; {}", own.join("; "))) }
}

/// The boot a record names: the step itself for the one boot named `ktest`, else `<step>/<name>`.
fn record_boot(step: &str, name: &str) -> String {
    if name == "ktest" { step.to_string() } else { format!("{step}/{name}") }
}

/// The QEMU of boot `name` with the sound devices `audio` (audio_args; its job needs none, only its vCPUs and memory).
pub fn boot_qemu(o: &KtestOpts, name: &str, audio: Vec<String>) -> QemuOpts {
    let mut q = QemuOpts::new(name);
    q.timeout = o.timeout;
    q.quiet = Some(QUIET_S);
    q.net = o.net.clone();
    // A USB keyboard and tablet on the stick's controller, so the US transfer ktests (us.xfer.timeout,
    // us.xfer.hid_pipes) run in every gate (US-3 change request); extra arguments come after them.
    q.extra = ["-device", "usb-kbd,bus=xhci.0", "-device", "usb-tablet,bus=xhci.0"].iter().map(|s| s.to_string()).collect();
    q.extra.extend(audio);
    q.extra.extend(o.extra.iter().cloned());
    q.echo = false;
    q
}

/// The ktest kernel of `o`'s build, once for all its boots.
pub fn build_kernel(root: &Path, o: &KtestOpts) -> Result<image::Artefacts, String> {
    let _one = image_work();
    let t = Instant::now();
    let art = image::build(root, ktest_build(o))?;
    if let Some((r, _)) = &o.results {
        r.phase(Phase::Image, "ktest build", t.elapsed().as_secs_f64());
    }
    Ok(art)
}

fn ktest_build(o: &KtestOpts) -> BuildOpts {
    BuildOpts { ktest: true, ..o.build }
}

/// How a boot's serial log reaches the run's own output: as it comes (the one boot of `xtask ktest`), as one block when
/// it ended (the gate's boots, which run side by side: the gate's log keeps every boot's lines, unmixed), or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Echo {
    Live,
    Block,
    Quiet,
}

/// One boot's end: what its kernel said and why it is red (empty: green).
pub struct Boot {
    pub name: String,
    pub summary: Summary,
    pub problems: Vec<String>,
}

impl Boot {
    /// The problems of the boot itself (no test's record carries them): all but its summary's tests' own.
    pub fn own(&self) -> Vec<String> {
        let tests = self.summary.tests_problems();
        self.problems.iter().filter(|p| !tests.contains(p)).cloned().collect()
    }
}

/// The kernels and images of one process are made one at a time: the build and the initramfs work keep temporary
/// files under the process's id (image.rs, package.rs, package/initrd.rs), so two of one process at once would share
/// them. Scenario scripts make theirs in processes of their own.
static IMAGE_WORK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The lock of `IMAGE_WORK`. A panic while another job held it leaves nothing to repair: the lock guards no data.
fn image_work() -> std::sync::MutexGuard<'static, ()> {
    IMAGE_WORK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The tests of filter `wanted` that the tree's sources register: what the kernel's `KTEST start count=` has to say.
pub fn count_problem(s: &Summary, wanted: &str, known: &[String]) -> Option<String> {
    let want = known.iter().filter(|n| ::ktest::matches(wanted, n)).count();
    match s.started {
        Some((n, _)) if n as usize != want => Some(format!(
            "the kernel counts {n} test(s) for filter {wanted:?}, the tree's sources register {want} (testreg::scan_ktest): a test is missing from the boots or the scan"
        )),
        _ => None,
    }
}

/// Why a boot that ran is red: its tests' own reds, how QEMU ended, and its count against the tree's sources.
fn boot_problems(s: &Summary, r: &qemu::RunResult, log: &str, wanted: &str, timeout: u64, known: &Result<Vec<String>, String>) -> Vec<String> {
    let mut problems = s.problems();
    if r.timed_out {
        // Name where it stopped: the next test after this one hung (or the budget ran out there).
        let last = log.lines().rev().find(|l| l.starts_with("KTEST ok ") || l.starts_with("KTEST FAIL ") || l.starts_with("KTEST skip ")).unwrap_or("none");
        problems.push(format!("stopped: no new serial line for {QUIET_S} s (a hang) or the ceiling of {timeout} s; last result before it: {last}"));
    } else if let Some(c @ (qemu::EXIT_FAIL | qemu::EXIT_PANIC)) = r.exit {
        problems.push(format!("QEMU exit code {c}"));
    } else if s.done.is_none() {
        problems.push(qemu::describe_exit(r.exit, false).1);
    }
    match known {
        Ok(k) => problems.extend(count_problem(s, wanted, k)),
        Err(e) => problems.push(format!("the boot's count cannot be checked: {e}")),
    }
    problems
}

/// Boot `name` of `o` with filter `filter` on the kernel `art`: its image, its QEMU, its records and its report
/// lines. `known` is every ktest the tree's sources register for this kernel.
pub fn boot_one(root: &Path, o: &KtestOpts, art: &image::Artefacts, name: &str, filter: &str, echo: Echo, known: &Result<Vec<String>, String>) -> Boot {
    let wanted = crate::stable::with_exclude(filter, &o.exclude);
    let rec = o.results.as_ref().map(|(r, _)| r);
    let mut q = boot_qemu(o, name, audio_args(root, name));
    q.echo = echo == Echo::Live;
    let io = ImageOpts { name: name.to_string(), generation: 1, config_extra: [format!("ktest={wanted}")].into_iter().chain(o.config.iter().cloned()).collect(), build: ktest_build(o), test_pairing: false };
    let ran = (|| -> Result<(qemu::RunResult, f64), String> {
        {
            let _one = image_work();
            // The image's own seconds, not the wait for the lock.
            let t = Instant::now();
            image::make_image_from(root, &io, art)?;
            if let Some(r) = rec {
                r.phase(Phase::Image, name, t.elapsed().as_secs_f64());
            }
        }
        let t = Instant::now();
        let r = qemu::run(root, &q)?;
        Ok((r, t.elapsed().as_secs_f64()))
    })();
    let mut out = String::new();
    let (s, problems, log) = match ran {
        Err(e) => (Summary::default(), vec![e], None),
        Ok((r, guest_secs)) => {
            let log = std::fs::read_to_string(&r.log).unwrap_or_default();
            let s = parse(&log);
            if let Some((run, step)) = &o.results {
                run.phase(Phase::Guest, name, guest_secs);
                crate::testreg::ktestrec::write(run, &s, step, &record_boot(step, name), &q);
            }
            let problems = boot_problems(&s, &r, &log, &wanted, o.timeout, known);
            if echo == Echo::Block {
                out.push_str(&format!("ktest {name}: its serial log ({}):\n{log}", r.log.display()));
                if !log.ends_with('\n') {
                    out.push('\n');
                }
            }
            (s, problems, Some(r.log))
        }
    };
    let fl = if filter.is_empty() { "(all)".to_string() } else { filter.to_string() };
    let fl = if o.exclude.is_empty() { fl } else { format!("{fl} without {} stable name(s)", o.exclude.len()) };
    match s.done {
        Some((p, f, k)) => out.push_str(&format!("ktest {name} filter {fl}: passed={p} failed={f} skipped={k}\n")),
        None => out.push_str(&format!("ktest {name} filter {fl}: ok={} fail={} skip={} (no done line)\n", s.ok.len(), s.fails.len(), s.skips.len())),
    }
    if let Some(l) = other_runs_line(&s) {
        out.push_str(&format!("  belongs to another run: {l}\n"));
    }
    for p in &problems {
        out.push_str(&format!("  RED: {p}\n"));
    }
    if let Some(l) = log.filter(|_| !problems.is_empty()) {
        out.push_str(&format!("  log: {}\n", l.display()));
    }
    // One write: the boots and scripts that end beside it print too.
    print_block(&out);
    Boot { name: name.to_string(), summary: s, problems }
}

/// Text written to stdout in one piece; a failed write is reported.
pub fn print_block(text: &str) {
    use std::io::Write;
    let mut o = std::io::stdout().lock();
    report(o.write_all(text.as_bytes()).and_then(|()| o.flush()), || "cannot write to stdout".into());
}

/// The ktests the tree's sources register for a kernel `xtask ktest` builds (those under a cfg the ktest kernel is
/// not built with are in no boot).
pub fn known(root: &Path) -> Result<Vec<crate::testreg::scan_ktest::Found>, String> {
    Ok(crate::testreg::scan_ktest::scan(root)?.into_iter().filter(|f| f.off_cfgs().is_empty()).collect())
}

pub fn known_names(root: &Path) -> Result<Vec<String>, String> {
    Ok(known(root)?.into_iter().map(|f| f.name).collect())
}

pub fn cmd_ktest(root: &Path, mut a: Args) -> Result<(), String> {
    let timeout = a.num::<u64>("--timeout")?.unwrap_or(DEFAULT_TIMEOUT_S);
    let split = a.value("--split")?;
    let areas = a.flag("--areas");
    let net = a.value("--net")?.unwrap_or_else(|| "virtio".into());
    let extra_cfg = a.value("--config-extra")?.unwrap_or_default();
    let exclude_stable = a.flag("--exclude-stable");
    let config: Vec<String> = extra_cfg.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    let build = BuildOpts::parse(&mut a);
    let pos = a.positionals()?;
    if areas && (split.is_some() || !pos.is_empty()) {
        return Err("--areas runs the gate's area boots (suite/ktest_split.rs): no FILTER and no --split beside it".into());
    }
    let filters: Vec<String> = match split {
        Some(s) => s.split(',').map(|x| x.trim().to_string()).collect(),
        None => vec![pos.first().cloned().unwrap_or_default()],
    };
    let extra = a.extra.clone();
    let exclude = if exclude_stable { crate::stable::boot_exclude(root, &crate::stable::load(root)?)? } else { Vec::new() };
    // Alone, or a scenario's child: then its boots are that scenario's.
    let results = Run::join_or_open(root, RunKind::Ktest).map(|r| {
        let step = r.scenario.clone().unwrap_or_else(|| "ktest".into());
        (r, step)
    });
    let one = |name: String, filters: Vec<String>| KtestOpts { name, filters, timeout, build, net: net.clone(), extra: extra.clone(), config: config.clone(), exclude: exclude.clone(), results: results.clone() };
    let groups = if areas {
        let base = if build.release { "ktest-release" } else { "ktest" };
        let (split, lines) = crate::suite::ktest_split::boots(&Default::default());
        for l in lines {
            println!("{l}");
        }
        split.into_iter().map(|b| one(format!("{base}-{}", b.name), vec![b.filter])).collect()
    } else {
        vec![one("ktest".into(), filters)]
    };
    let ran = crate::suite::jobs::run_boots(root, groups)?;
    verdict(&ran.iter().flatten().collect::<Vec<_>>())?;
    println!("ktest: green");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "BdsDxe: loading\r\nKTEST start count=3 filter=\r\nKTEST ok mm::alloc (2 ms)\nKTEST skip hw::x: class Hardware belongs to another run\nKTEST FAIL sched::y: expected 3 got 4\nKTEST done passed=1 failed=1 skipped=1\n";

    #[test]
    fn parses_all_line_kinds() {
        let s = parse(GOOD);
        assert_eq!(s.started, Some((3, String::new())));
        assert_eq!(s.ok, vec![("mm::alloc".to_string(), Some(2))]);
        assert_eq!(parse("KTEST ok a.b (checked by this script)\n").ok, vec![("a.b".to_string(), None)]);
        assert_eq!(s.skips, vec![("hw::x".to_string(), "class Hardware belongs to another run".to_string())]);
        assert_eq!(s.fails, vec![("sched::y".to_string(), "expected 3 got 4".to_string())]);
        assert_eq!(s.done, Some((1, 1, 1)));
        assert_eq!(s.problems(), vec!["FAIL sched::y: expected 3 got 4"]);
    }

    #[test]
    fn a_test_that_skips_itself_is_red() {
        let s = parse("KTEST start count=2 filter=\nKTEST ok a (1 ms)\nKTEST skip b: no igb card\nKTEST done passed=1 failed=0 skipped=1\n");
        let p = s.problems();
        assert_eq!(p.len(), 1);
        assert!(p[0].starts_with("SKIP b: no igb card"), "{p:?}");
    }

    #[test]
    fn other_runs_are_counted_by_class() {
        let s = parse("KTEST skip a: class Program belongs to another run\nKTEST skip b: class Program belongs to another run\nKTEST skip c: class Run(\"x/y\") belongs to another run\nKTEST done passed=0 failed=0 skipped=3\n");
        assert!(s.problems().is_empty());
        assert_eq!(other_runs_line(&s).unwrap(), "Program 2, Run(\"x/y\") 1");
    }

    #[test]
    fn a_canary_note_after_an_ok_is_red() {
        let s = parse("KTEST start count=1 filter=\nKTEST ok x (1 ms)\nKTEST note x: stack overflow in x: the boot stack (256 KiB) was used into its last 16 KiB (canary 512 bytes)\nKTEST done passed=1 failed=0 skipped=0\n");
        assert_eq!(s.ok, vec![("x".to_string(), Some(1))]);
        assert_eq!(s.notes.len(), 1);
        let p = s.problems();
        assert_eq!(p.len(), 1);
        assert!(p[0].starts_with("NOTE x: stack overflow in x:"), "{p:?}");
    }

    #[test]
    fn an_nmi_note_is_red() {
        let s = parse("KTEST start count=1 filter=\nKTEST ok y (1 ms)\nKTEST note y: nmi sample: Timeout\nKTEST done passed=1 failed=0 skipped=0\n");
        assert_eq!(s.problems(), vec!["NOTE y: nmi sample: Timeout"]);
    }

    #[test]
    fn green_run_has_no_problems() {
        let s = parse("KTEST start count=1 filter=mm\nKTEST ok a (1 ms)\nKTEST done passed=1 failed=0 skipped=0\n");
        assert!(s.problems().is_empty());
        assert_eq!(s.started.unwrap().1, "mm");
    }

    #[test]
    fn panic_and_missing_done_are_red() {
        let s = parse("KTEST start count=2 filter=\nKTEST ok a (1 ms)\nKTEST PANIC page fault at 0x10\n");
        let p = s.problems();
        assert!(p.iter().any(|x| x.starts_with("PANIC page fault")));
        assert!(p.iter().any(|x| x.contains("no `KTEST done`")));
        assert!(!parse("").problems().is_empty());
    }

    /// A test's FAIL, note or skip is its own (its record says it); a panic, a missing or wrong done line and a FAIL
    /// of no ktest name (no record carries it) are the boot's, and the step's red names them.
    #[test]
    fn a_boots_own_problems_are_told_from_its_tests() {
        let s = parse("KTEST start count=4 filter=\nKTEST FAIL a.red: 3 != 4\nKTEST ok b.ok (1 ms)\nKTEST note b.ok: late\nKTEST skip c.self: no card\nKTEST FAIL Odd Name: x\nKTEST PANIC page fault at 0x10\n");
        let own: Vec<String> = s.problems().into_iter().filter(|p| !s.tests_problems().contains(p)).collect();
        assert_eq!(own, ["FAIL Odd Name: x", "PANIC page fault at 0x10", "no `KTEST done` line"]);
        let wrong = parse("KTEST start count=1 filter=\nKTEST ok a.b (1 ms)\nKTEST done passed=1 failed=2 skipped=0\n");
        assert_eq!(wrong.problems().len() - wrong.tests_problems().len(), 1);
        // A step's red: the plain form when only tests are red, each boot's own problems named after it otherwise.
        let boot = |name: &str, log: &str, extra: &[&str]| {
            let summary = parse(log);
            let mut problems = summary.problems();
            problems.extend(extra.iter().map(|e| e.to_string()));
            Boot { name: name.into(), summary, problems }
        };
        let tests_red = boot("ktest-gx", "KTEST start count=1 filter=\nKTEST FAIL a.red: 3 != 4\nKTEST done passed=0 failed=1 skipped=0\n", &[]);
        let green = boot("ktest-fs", "KTEST start count=1 filter=\nKTEST ok b.ok (1 ms)\nKTEST done passed=1 failed=0 skipped=0\n", &[]);
        let hung = boot("ktest-ul", "KTEST start count=1 filter=\nKTEST ok b.ok (1 ms)\nKTEST done passed=1 failed=0 skipped=0\n", &["QEMU exit code 3"]);
        assert_eq!(verdict(&[&green]), Ok(()));
        assert_eq!(verdict(&[&tests_red, &green]), Err(RED.into()));
        assert_eq!(verdict(&[&tests_red, &hung]), Err(format!("{RED}; ktest-ul: QEMU exit code 3")));
        assert_eq!(verdict(&[&boot("ktest-rest", "KTEST start count=1 filter=\nKTEST PANIC oops\n", &[])]), Err(format!("{RED}; ktest-rest: PANIC oops; ktest-rest: no `KTEST done` line")));
    }

    /// A boot is named by its group and its filter, not by its place in the list (W59: the scheduler finds a boot's
    /// seconds by its name in the next run's records, and the gate's boots run side by side, so each has a name of
    /// its own); its records name `<step>/<name>`, the one boot named `ktest` its step.
    #[test]
    fn labels() {
        assert_eq!(label("ktest", "", 1), "ktest");
        assert_eq!(label("ktest-gx", "gx.", 1), "ktest-gx");
        assert_eq!(label("ktest", "mm::x", 3), "ktest-mm__x");
        assert_eq!(label("ktest", "", 2), "ktest-all");
        assert_eq!((record_boot("ktest", "ktest"), record_boot("ktest", "ktest-gx")), ("ktest".to_string(), "ktest/ktest-gx".to_string()));
    }

    /// A boot whose kernel counts other tests for its filter than the tree's sources register is red, with both numbers.
    #[test]
    fn the_count_of_a_boot_is_checked_against_the_sources() {
        let known: Vec<String> = ["gx.a", "gx.b", "fs.c"].map(String::from).into();
        let s = parse("KTEST start count=2 filter=gx.\nKTEST done passed=2 failed=0 skipped=0\n");
        assert_eq!(count_problem(&s, "gx.", &known), None);
        let short = parse("KTEST start count=1 filter=-gx.\n");
        let p = count_problem(&short, "-gx.,-fs.", &known).unwrap();
        assert!(p.starts_with("the kernel counts 1 test(s) for filter \"-gx.,-fs.\", the tree's sources register 0"), "{p}");
        assert_eq!(count_problem(&parse(""), "gx.", &known), None, "no start line: the boot is red for that already");
    }

    /// A boot that ran green is red when its count is not the sources', or when the sources cannot be read.
    #[test]
    fn a_boot_is_red_on_its_count() {
        let known: Result<Vec<String>, String> = Ok(["gx.a", "gx.b"].map(String::from).into());
        let pass = qemu::RunResult { exit: Some(qemu::EXIT_PASS), timed_out: false, log: "k.log".into() };
        let log = "KTEST start count=2 filter=gx.\nKTEST ok gx.a\nKTEST ok gx.b\nKTEST done passed=2 failed=0 skipped=0\n";
        assert_eq!(boot_problems(&parse(log), &pass, log, "gx.", 60, &known), Vec::<String>::new());
        let one = "KTEST start count=1 filter=gx.\nKTEST ok gx.a\nKTEST done passed=1 failed=0 skipped=0\n";
        let p = boot_problems(&parse(one), &pass, one, "gx.", 60, &known);
        assert!(p.len() == 1 && p[0].starts_with("the kernel counts 1 test(s) for filter \"gx.\""), "{p:?}");
        let p = boot_problems(&parse(log), &pass, log, "gx.", 60, &Err("no sources".into()));
        assert_eq!(p, ["the boot's count cannot be checked: no sources"]);
    }

    /// The scenarios' waits end as a ktest boot does: their shell and Python bounds are these two (W62 KR).
    #[test]
    fn the_scenarios_wait_as_a_ktest_boot() {
        let tests = crate::util::root().join("host/tests");
        for (file, quiet, ceiling) in [
            ("lib-wait.bash", format!("QUIET_S={QUIET_S}"), format!("CEILING_S={DEFAULT_TIMEOUT_S}")),
            ("cp/qmp_events.py", format!("QUIET_S = {QUIET_S}"), format!("CEILING_S = {DEFAULT_TIMEOUT_S}")),
        ] {
            let text = std::fs::read_to_string(tests.join(file)).unwrap_or_else(|e| panic!("host/tests/{file}: {e}"));
            for want in [&quiet, &ceiling] {
                assert!(text.lines().any(|l| l == want), "host/tests/{file} has no line '{want}'");
            }
        }
    }
}
