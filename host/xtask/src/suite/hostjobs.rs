//! Runs the host steps' test binaries side by side (suite/pool.rs) and judges each: its exit status, its `test result`
//! line, and that it ran as many tests as its `--list` named. Each binary's output is written as one block when it
//! ends (its `Running` line, its lines, its counts), so every reader of the log (the records, `stable-list`) sees it
//! as cargo printed it. A red binary does not stop the others.
use super::hostbins::{Bin, host_threads};
use super::host_steps::HOST_STEPS;
use super::pool::{self, Job};
use crate::testreg::hostrun::{LIBTEST_FAILED, Recorder, binary_tests_failed, run_piped};
use crate::testreg::libtest::{Counts, result_counts};
use crate::testreg::record::Run;
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A binary of a step, ready to run.
pub struct Ready {
    /// Its step's index in `HOST_STEPS`.
    pub step: usize,
    pub bin: Bin,
    /// How many tests its `--list` names with the run's filters.
    pub listed: usize,
    /// libtest's arguments of the step (an interim run's `--skip`s, the nightly's per-test seconds).
    pub args: Vec<String>,
}

/// The counts of every `test result:` line of `out` (one per binary; `cargo test --doc` has one per library).
pub fn result_lines(out: &str) -> Vec<Counts> {
    out.lines().filter_map(result_counts).collect()
}

/// The verdict of one binary from its exit, its output and its listing: green only when it exited 0 and its last
/// `test result` line (its own) counts every listed test. Red with `hostrun::binary_tests_failed` only when libtest's
/// failure status, its one result line with failed tests and every listed test ran say that tests of it failed.
pub fn judge(status: std::process::ExitStatus, out: &str, listed: usize) -> (Option<Counts>, Result<(), String>) {
    let lines = result_lines(out);
    // The binary's own line is its last: a test that starts the binary again as a child (bitscomp's spawn trampoline
    // is the test binary in a test build) passes that child's libtest run through before it.
    let counts = lines.last().copied();
    let r = if let Some(sig) = status.signal() {
        Err(format!("killed by signal {sig}"))
    } else if lines.is_empty() {
        Err(format!("0 `test result` lines, want its own as the last ({status})"))
    } else if counts.is_some_and(|c| c.ran() != listed) {
        Err(format!("listed {listed} tests, its result counts {}", counts.unwrap().ran()))
    } else if status.code() == Some(LIBTEST_FAILED) && counts.is_some_and(|c| c.failed > 0) {
        Err(binary_tests_failed())
    } else if status.code() == Some(LIBTEST_FAILED) {
        // No failed test carries this red: it is the binary's own, never the plain form of failed tests.
        Err(format!("failed ({status}) though its result line counts no failed test"))
    } else if !status.success() {
        Err(format!("failed ({status})"))
    } else {
        Ok(())
    };
    (counts, r)
}

/// One binary's end: its verdict, counts and when it ended.
pub struct Done {
    pub step: usize,
    pub key: String,
    pub counts: Option<Counts>,
    pub result: Result<(), String>,
    /// When it ended, from the start of the runs.
    pub at: Duration,
}

/// The weight of a binary in the pool: the tests libtest runs in it at once. So the pool never runs more tests at once
/// than one binary alone could (the host's threads), the limit every test met before. Binaries need no groups that
/// keep them apart: the W59 audit found no socket, port or path two binaries share (the host tests bind port 0 or the
/// lane's range inside one binary; their scratch folders carry the process id or a name one binary alone uses;
/// bitsrun's `bitsrun-child-probe` is a root path bitspkg's `vercmp` never writes; the one nested cargo, crates/mcp
/// tests/services.rs into target/user, meets no other build while the binaries run).
pub fn weight(r: &Ready) -> usize {
    r.listed.min(r.bin.threads()).max(1)
}

/// Runs every binary, the longest first (`secs`: their earlier seconds by key), within the host's threads; writes each
/// block to `echo` when it ends.
pub fn run_all(ready: Vec<Ready>, secs: &BTreeMap<String, f64>, run: Option<&Run>, echo: &Mutex<&mut (dyn Write + Send)>) -> Vec<Done> {
    let mut ready = ready;
    // Stable: without earlier seconds the build's order stays.
    ready.sort_by(|a, b| secs.get(&b.bin.key).unwrap_or(&0.0).total_cmp(secs.get(&a.bin.key).unwrap_or(&0.0)));
    let t0 = Instant::now();
    let who: Vec<(usize, String)> = ready.iter().map(|r| (r.step, r.bin.key.clone())).collect();
    let jobs = ready.into_iter().map(|r| Job { weight: weight(&r), work: Box::new(move || run_one(r, run, echo, t0)) as Box<dyn FnOnce() -> Done + Send> }).collect();
    let ends = pool::run(host_threads(), jobs);
    ends.into_iter()
        .zip(who)
        .map(|(e, (step, key))| {
            e.unwrap_or_else(|p| Done { step, key, counts: None, result: Err(format!("its runner panicked: {p}")), at: t0.elapsed() })
        })
        .collect()
}

fn run_one(r: Ready, run: Option<&Run>, echo: &Mutex<&mut (dyn Write + Send)>, t0: Instant) -> Done {
    let hs = &HOST_STEPS[r.step];
    let t = Instant::now();
    // The binary's `Running` line as cargo printed it: its block's first line, and what tells the records its target.
    let mut out = format!("{}\n", r.bin.header).into_bytes();
    let mut rec = Recorder::new(hs, run);
    rec.line(&r.bin.header);
    let ran = run_piped(&mut r.bin.command(&r.args), &r.bin.key, &mut rec, &mut out);
    let secs = t.elapsed().as_secs_f64();
    let text = String::from_utf8_lossy(&out).into_owned();
    let (counts, result) = match ran {
        Ok(st) => judge(st, &text, r.listed),
        Err(e) => (None, Err(e)),
    };
    let c = counts.unwrap_or_default();
    let verdict = match &result {
        Ok(()) => "green".to_string(),
        Err(e) => format!("RED: {e}"),
    };
    let line = format!(
        "xtask: counts: {}: {}: listed {}, passed {}, failed {}, ignored {}, measured {}; {secs:.1} s; {verdict}\n",
        hs.name, r.bin.key, r.listed, c.passed, c.failed, c.ignored, c.measured
    );
    {
        let mut e = echo.lock().unwrap_or_else(|p| p.into_inner());
        crate::util::report(e.write_all(&out).and_then(|()| e.write_all(line.as_bytes())).and_then(|()| e.flush()), || format!("{}: writing its output", r.bin.key));
    }
    Done { step: r.step, key: r.bin.key, counts, result, at: t0.elapsed() }
}

/// The earlier seconds of each binary (`<crate>::<target>`) from this tree's gate runs' result records
/// (testreg::views::read_gate, which sched_hist reads the QEMU jobs' from): the slowest of its tests. A binary's time
/// is at least its slowest test's; for the order that is enough (it judges nothing).
pub fn earlier_secs(root: &Path) -> BTreeMap<String, f64> {
    let dir = crate::util::xdir(root).join("results");
    let mut m = BTreeMap::new();
    if !dir.is_dir() {
        return m;
    }
    let recs = match crate::testreg::views::read_gate(&[dir]) {
        Ok((tests, _)) => tests,
        Err(e) => {
            crate::util::warn("host tests: the earlier records cannot be read, the binaries run in the build's order", &e);
            return m;
        }
    };
    for r in recs {
        let (Some(s), Some(rest)) = (r.secs, r.id.strip_prefix("host:")) else { continue };
        let Some((krate, target, _)) = crate::stable::host_key_parts(rest) else { continue };
        let e = m.entry(format!("{krate}::{target}")).or_insert(0.0_f64);
        *e = e.max(s);
    }
    m
}

#[cfg(test)]
#[path = "hostjobs_tests.rs"]
mod tests;
