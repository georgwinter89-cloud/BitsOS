//! Part A's host tests: the six `cargo test` steps and the measure build. First every step is built, listed and its
//! doc tests run, one step after the other (each build with all of cargo's jobs, as before), the measure build beside
//! them in a target folder of its own; then the binaries of all steps run side by side within the host's threads
//! (suite/hostjobs.rs). No test binary runs beside a build. The steps' lines and records come when all have ended,
//! in `GATE_STEPS`' order, with the counts that show every listed test ran.
use super::gate::Gate;
use super::host_steps::{HOST_STEPS, MEASURE_BUILD};
use super::hostbins::{self, Built, host_threads};
use super::hostjobs::{self, Done, Ready};
use crate::testreg::libtest::Counts;
use super::*;
use crate::testreg::hostrun::{REPORT_TIME, Recorder, binary_tests_failed, run_piped, tests_failed};
use std::sync::Mutex;

/// One step after its build, record pass, listings and doc tests.
struct Prepared {
    step: usize,
    secs: f64,
    /// A red before any binary ran (the build, a listing, the doc tests).
    reds: Vec<String>,
    doc: Counts,
    doc_libs: usize,
}

pub(super) fn host_phase(gate: &mut Gate) {
    let root = gate.root;
    let steps: Vec<usize> = (0..HOST_STEPS.len()).filter(|&i| gate.wants(HOST_STEPS[i].name)).collect();
    let measure = gate.wants(MEASURE_BUILD.name);
    let mut interim = gate.interim.take();
    let rec = gate.rec.clone();
    let t0 = Instant::now();
    let (prepared, ready, measured) = std::thread::scope(|s| {
        let m = measure.then(|| {
            s.spawn(move || {
                let t = Instant::now();
                let r = (MEASURE_BUILD.run)(root);
                (t.elapsed(), r)
            })
        });
        let mut ready = Vec::new();
        let prepared: Vec<Prepared> = steps.iter().map(|&i| prepare(root, i, interim.as_mut(), rec.as_ref(), &mut ready)).collect();
        let measured = m.map(|h| h.join().unwrap_or_else(|_| (Duration::ZERO, Err("the measure build's thread panicked".into()))));
        (prepared, ready, measured)
    });
    gate.interim = interim;
    let built = t0.elapsed();
    let bins = ready.len();
    let mut stdout = std::io::stdout();
    let echo: Mutex<&mut (dyn std::io::Write + Send)> = Mutex::new(&mut stdout);
    let done = hostjobs::run_all(ready, &hostjobs::earlier_secs(root), rec.as_ref(), &echo);
    let ran = t0.elapsed() - built;
    println!(
        "xtask: host tests side by side: builds, listings and doc tests {} s{}; {bins} binaries in {} s on {} threads",
        built.as_secs(),
        measured.as_ref().map_or(String::new(), |(d, _)| format!(" (the measure build beside them {} s)", d.as_secs())),
        ran.as_secs(),
        host_threads()
    );
    let mut total = (0, 0, Counts::default());
    for p in &prepared {
        let mine: Vec<&Done> = done.iter().filter(|d| d.step == p.step).collect();
        let (n, r) = step_result(p, &mine, &mut total);
        let end = mine.iter().map(|d| d.at).max().unwrap_or_default();
        println!("xtask: counts: {}: {n}", HOST_STEPS[p.step].name);
        gate.ended(HOST_STEPS[p.step].name, Duration::from_secs_f64(p.secs) + end, r);
    }
    println!("xtask: counts: all host steps: {} binaries, {} doc libraries, {}", total.0, total.1, counts_text(&total.2));
    if let Some((d, r)) = measured {
        gate.ended(MEASURE_BUILD.name, d, r);
    }
}

fn counts_text(c: &Counts) -> String {
    format!("passed {}, failed {}, ignored {}, measured {}", c.passed, c.failed, c.ignored, c.measured)
}

/// A step's counts line and verdict: red with `hostrun::tests_failed` when only tests of its binaries failed (each has
/// its record), else red with every red binary named.
fn step_result(p: &Prepared, done: &[&Done], total: &mut (usize, usize, Counts)) -> (String, Result<(), String>) {
    let mut c = Counts::default();
    let mut reds = p.reds.clone();
    for d in done {
        if let Some(x) = &d.counts {
            c.add(x);
        }
        if let Err(e) = &d.result {
            reds.push(format!("{}: {e}", d.key));
        }
    }
    let line = format!("{} binaries, {}; doc: {} libraries, {}", done.len(), counts_text(&c), p.doc_libs, counts_text(&p.doc));
    total.0 += done.len();
    total.1 += p.doc_libs;
    total.2.add(&c);
    total.2.add(&p.doc);
    let what = HOST_STEPS[p.step].what;
    let only_tests = p.reds.is_empty() && done.iter().all(|d| d.result.as_ref().err().is_none_or(|e| *e == binary_tests_failed()));
    let r = match (reds.is_empty(), only_tests) {
        (true, _) => Ok(()),
        (false, true) => Err(tests_failed(what)),
        (false, false) => Err(format!("{what}: {}", reds.join("; "))),
    };
    (line, r)
}

/// Builds a step, records and lists its binaries (into `ready`) and runs its doc tests.
fn prepare(root: &Path, i: usize, interim: Option<&mut Interim>, rec: Option<&Run>, ready: &mut Vec<Ready>) -> Prepared {
    let hs = &HOST_STEPS[i];
    let t = Instant::now();
    let mut p = Prepared { step: i, secs: 0.0, reds: Vec::new(), doc: Counts::default(), doc_libs: 0 };
    match binaries(root, i, interim) {
        Ok(b) => {
            p.doc_libs = b.built.doc_libs;
            p.reds = b.reds;
            ready.extend(b.ready);
            if p.doc_libs > 0 {
                match doc_tests(root, i, &b.args, p.doc_libs, &b.built.doc_off, rec) {
                    Ok(c) => p.doc = c,
                    Err(e) => p.reds.push(e),
                }
            } else {
                println!("xtask: {}: no library with doc tests, so no `cargo test --doc` (cargo test runs none either)", hs.name);
            }
        }
        Err(e) => p.reds.push(e),
    }
    p.secs = t.elapsed().as_secs_f64();
    println!("xtask: {}: built, listed and doc tests run in {:.0} s", hs.name, p.secs);
    p
}

/// A step's binaries ready to run, the libtest arguments of its run, and the binaries that could not be listed (red;
/// the others still run).
struct Binaries {
    built: Built,
    ready: Vec<Ready>,
    args: Vec<String>,
    reds: Vec<String>,
}

/// The step's binaries, each with its listed count and the run's libtest arguments.
fn binaries(root: &Path, i: usize, interim: Option<&mut Interim>) -> Result<Binaries, String> {
    let hs = &HOST_STEPS[i];
    let built = hostbins::build(root, hs)?;
    let bins = hostbins::record(root, hs)?;
    same_binaries(hs.what, &built.exes, &bins.iter().map(|b| b.exe.clone()).collect::<Vec<_>>())?;
    let mut reds = Vec::new();
    let mut listed = Vec::new();
    for b in bins {
        match hostbins::list(&b, &[]) {
            Ok(l) => listed.push((b, l)),
            Err(e) => reds.push(e),
        }
    }
    let mut args = match interim {
        Some(i) => i.host_skips(hs.name, &listed.iter().map(|(_, (t, _))| t.as_str()).collect::<Vec<_>>().join("\n")),
        None => Vec::new(),
    };
    let mut ready = Vec::new();
    for (b, (_, n)) in listed {
        let n = if args.is_empty() { Ok(n) } else { hostbins::list(&b, &args).map(|l| l.1) };
        match n {
            Ok(listed) => ready.push(Ready { step: i, bin: b, listed, args: Vec::new() }),
            Err(e) => reds.push(e),
        }
    }
    if hs.nightly(root) {
        args.extend(REPORT_TIME.map(String::from));
    }
    for r in &mut ready {
        r.args = args.clone();
    }
    Ok(Binaries { built, ready, args, reds })
}

/// `cargo test --doc` of the step with its libtest arguments, as one block: green when cargo is and every library
/// with doc tests the build named has its `Doc-tests` block and result line.
fn doc_tests(root: &Path, i: usize, args: &[String], libs: usize, off: &[String], rec: Option<&Run>) -> Result<Counts, String> {
    let hs = &HOST_STEPS[i];
    let mut c = hostbins::doc_command(&(hs.mk)(root), off, args);
    let what = format!("{} (doc tests)", hs.what);
    let mut out = Vec::new();
    let st = run_piped(&mut c, &what, &mut Recorder::new(hs, rec), &mut out)?;
    let text = String::from_utf8_lossy(&out).into_owned();
    crate::util::report(std::io::Write::write_all(&mut std::io::stdout().lock(), &out), || format!("{what}: writing its output"));
    doc_verdict(&what, st, &text, libs)
}

/// The build pass and the record pass name the same test binaries, or the step is red: a binary only one of them
/// knows would run under the wrong environment, or not at all.
fn same_binaries(what: &str, built: &[PathBuf], recorded: &[PathBuf]) -> Result<(), String> {
    let mut a: Vec<&Path> = built.iter().map(PathBuf::as_path).collect();
    let mut b: Vec<&Path> = recorded.iter().map(PathBuf::as_path).collect();
    a.sort();
    b.sort();
    if a != b {
        return Err(format!("{what}: the build made {} test binaries, cargo test starts {}: {a:?} against {b:?}", a.len(), b.len()));
    }
    Ok(())
}

/// The doc run's verdict: green only when cargo is and every one of the `libs` libraries with doc tests has its
/// `Doc-tests` block and result line (a lost block would otherwise pass unseen).
fn doc_verdict(what: &str, st: std::process::ExitStatus, text: &str, libs: usize) -> Result<Counts, String> {
    let blocks = text.lines().filter(|l| l.trim_start().starts_with("Doc-tests ")).count();
    let results = hostjobs::result_lines(text);
    let mut sum = Counts::default();
    results.iter().for_each(|r| sum.add(r));
    if !st.success() {
        return Err(format!("{what}: failed ({st})"));
    }
    if blocks != libs || results.len() != libs {
        return Err(format!("{what}: {blocks} Doc-tests blocks and {} result lines, the build has {libs} libraries with doc tests", results.len()));
    }
    Ok(sum)
}

#[cfg(test)]
#[path = "hostphase_tests.rs"]
mod tests;
