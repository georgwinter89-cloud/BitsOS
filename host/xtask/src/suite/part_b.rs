//! Part B of the gate, its half with QEMU (`cargo xtask test-qemu`; `cargo xtask test` runs it after part A's steps):
//! the sysroot, the ledger's start, every ktest boot and the scenario scripts as jobs of one scheduler (crate::sched),
//! then each step's verdict in the table's order, and the ledger. The steps keep their names, their red messages and
//! the ledger's check; their seconds overlap now, since their jobs run side by side.
use super::gate::Gate;
use super::host_steps::{GATE_BOOTS, GATE_STEPS, GateBoot, Part};
use super::jobs::{self, Group, Plan, Ran};
use super::ktest_split;
use super::*;
use crate::ktest::{Boot, KtestOpts, Summary};
use std::collections::BTreeMap;

/// The steps of part B: the gate table's (suite/host_steps.rs `GATE_STEPS`) of `Part::B`, in its order.
pub(super) fn steps() -> Vec<&'static str> {
    GATE_STEPS.iter().filter(|s| s.part == Part::B).map(|s| s.name).collect()
}

/// The steps whose verdicts come from part B's jobs and the ledger: part B's after the ledger's start.
fn verdict_steps() -> Vec<&'static str> {
    let b = steps();
    let start = b.iter().position(|s| *s == "ledger start").expect("part B starts the ledger");
    b[start + 1..].to_vec()
}

/// A ktest boot of the gate's own table: the debug kernel, the default time, the given tests and conditions.
pub(in crate::suite) fn gate_boot(name: &str, filters: &[&str], net: &str, extra: &[&str], config: &[&str]) -> KtestOpts {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect();
    KtestOpts { name: name.into(), filters: v(filters), timeout: ktest::DEFAULT_TIMEOUT_S, build: BuildOpts::default(), net: net.into(), extra: v(extra), config: v(config), exclude: vec![], results: None }
}

/// A boot of the plain step: the debug kernel, virtio, no more devices or lines.
fn plain_boot(name: &str, filter: &str) -> KtestOpts {
    gate_boot(name, &[filter], "virtio", &[], &[])
}

/// The boot of a `GATE_BOOTS` row.
fn row_boot(b: &GateBoot) -> KtestOpts {
    gate_boot(&b.name.replace(' ', "-"), b.filters, b.net, b.extra, b.config)
}

/// The conditions of step `step`'s boots (the plain and the release step: every test, split into the area boots by
/// `ktest_split`; a row of `GATE_BOOTS`): the gate boots with them, and `xtask reds` runs a test of that step alone
/// under the same ones.
pub(crate) fn boot_opts_for(step: &str) -> Option<KtestOpts> {
    match step {
        "ktest" => Some(plain_boot("ktest", "")),
        "ktest release" => Some(release_ktest_opts("ktest-release", "")),
        s => GATE_BOOTS.iter().find(|b| b.name == s).map(row_boot),
    }
}

/// The scripts the classes of the plain boots' tests name, read from the tree's sources with the register's rule
/// (register::named_scripts): the list the boots' "belongs to another run" lines give, known before any boot, so the
/// scripts run beside the boots. `exclude`: the names an interim run leaves out of the boots.
fn named_scripts(root: &Path, exclude: &[String]) -> Result<BTreeSet<String>, String> {
    let wanted = crate::stable::with_exclude("", exclude);
    let known: Vec<_> = ktest::known(root)?.into_iter().filter(|f| ::ktest::matches(&wanted, &f.name)).collect();
    Ok(crate::testreg::register::named_scripts(known.iter().map(|f| f.class.as_str())))
}

/// The boots' own list against the one the scripts ran from: a script a boot names that did not run, or one that ran
/// though no boot names it, is red with its name. A boot that did not end lists fewer: it is red in its own step.
fn named_problems(statically: &BTreeSet<String>, plain: &[Summary]) -> Vec<String> {
    let listed: BTreeSet<String> = plain.iter().flat_map(crate::ledger::scripts_named).collect();
    let mut p: Vec<String> = listed.difference(statically).map(|s| format!("{s}: a boot names it, the sources' list did not, so it did not run")).collect();
    if plain.iter().all(|s| s.done.is_some()) {
        p.extend(statically.difference(&listed).map(|s| format!("{s}: the sources' list names it, no boot did")));
    }
    p
}

/// One step's verdict over its boots: `ktest::verdict`, and red when it has none (a step that ran nothing is no pass).
fn boots_verdict(step: &str, boots: &[&Boot]) -> Result<(), String> {
    match boots {
        [] => Err(format!("{step}: no boot ran")),
        b => ktest::verdict(b),
    }
}

/// The groups of the ktest steps: (step, group), interim's names left out.
fn ktest_groups(gate: &mut Gate, alone: &BTreeSet<TestId>) -> Vec<(&'static str, Group)> {
    let alone_k: BTreeSet<String> = alone.iter().filter_map(|id| if let TestId::Ktest(n) = id { Some(n.clone()) } else { None }).collect();
    let (split, lines) = ktest_split::boots(&alone_k);
    for l in lines {
        println!("{l}");
    }
    let mut want: Vec<(&'static str, KtestOpts, bool)> = Vec::new();
    for sp in &split {
        want.push(("ktest", plain_boot(&format!("ktest-{}", sp.name), &sp.filter), sp.alone));
    }
    // The filtered boots, each for tests the plain boots cannot run (why each: suite/host_steps.rs `GATE_BOOTS`).
    for b in GATE_BOOTS {
        want.push((b.name, row_boot(b), false));
    }
    // C1 (A1 open point 6): the Mini-PC runs a release kernel and MCP runs the Safe tests on a 64 KiB thread, so the
    // release build's Safe and Display tests run too, as over MCP (ktest_hw=on), each measured against 48 KiB
    // (CONTRACTS section 5; a test over it is a red `KTEST note`); split as the plain boot is.
    for sp in &split {
        want.push(("ktest release", release_ktest_opts(&format!("ktest-release-{}", sp.name), &sp.filter), sp.alone));
    }
    let mut out = Vec::new();
    for (step, o, alone) in want {
        if !gate.wants(step) {
            continue;
        }
        if let Some(opts) = gate.boot(step, o) {
            out.push((step, Group { opts, alone }));
        }
    }
    out
}

/// The scripts the classes name and the ones every gate runs: the found ones in folder order, and the reds of names
/// without a script a QEMU run can start.
fn scenario_scripts(gate: &mut Gate, named: &BTreeSet<String>) -> (Vec<Script>, Vec<String>) {
    let mut wanted = named.clone();
    // No class names the Reload scenario, and CONTRACTS section 5 wants it in every gate (a Reload regression
    // crashed the Mini-PC on 20.10.).
    wanted.extend(ALWAYS_IN_GATE.iter().map(|s| s.to_string()));
    if let Some(i) = gate.interim.as_mut() {
        wanted = i.scripts(wanted, named);
    }
    println!("scenario boots: {} script(s) named by test classes", wanted.len());
    let (mut found, mut bad) = (Vec::new(), Vec::new());
    for run in &wanted {
        match script_of(gate.root, run) {
            Some(s) if s.marks.minipc => bad.push(format!("{run}: carries `# minipc:`, no QEMU run starts it")),
            Some(s) => found.push(s),
            None => bad.push(format!("{run}: no such script host/tests/{run}.sh")),
        }
    }
    (found, bad)
}

/// A step's seconds and verdict.
type Verdicts = BTreeMap<&'static str, (f64, Result<(), String>)>;

/// The verdicts of the steps part B's jobs ran, and the ledger's universe (every plain and release boot's summary).
/// `steps_of[g]` is the step of the plan's group g; `scen_bad` the scenario step's reds known before its scripts ran;
/// the scripts that ran go to `ran_scripts`. When the jobs could not run, the steps that had jobs are red with why.
fn verdicts(steps_of: &[&'static str], ran: Result<Ran, String>, named: &Result<BTreeSet<String>, String>, mut scen_bad: Vec<String>, ran_scripts: &mut BTreeSet<String>) -> (Verdicts, Vec<Summary>) {
    let mut verdict = Verdicts::new();
    let mut universe: Vec<Summary> = Vec::new();
    let ran = match ran {
        Ok(r) => r,
        Err(e) => {
            // The plain step is red without boots too; the filtered and release steps whose boots an interim run
            // left out were never part of this run.
            for s in verdict_steps().into_iter().filter(|s| *s == "ktest" || *s == "scenario boots" || steps_of.contains(s)) {
                verdict.insert(s, (0.0, Err(e.clone())));
            }
            return (verdict, universe);
        }
    };
    let mut plain = Vec::new();
    for step in verdict_steps().into_iter().filter(|s| s.starts_with("ktest")) {
        let ks: Vec<usize> = (0..steps_of.len()).filter(|&g| steps_of[g] == step).collect();
        if ks.is_empty() {
            if step == "ktest" {
                verdict.insert(step, (0.0, Err("the plain boots cannot leave out every test".into())));
            }
            continue;
        }
        let boots: Vec<&Boot> = ks.iter().flat_map(|&g| &ran.boots[g]).collect();
        let span = jobs::secs(jobs::span_of(ks.iter().map(|&g| ran.group_span[g])));
        verdict.insert(step, (span, boots_verdict(step, &boots)));
        if step == "ktest" || step == "ktest release" {
            universe.extend(boots.iter().map(|b| b.summary.clone()));
        }
        if step == "ktest" {
            plain.extend(boots.iter().map(|b| b.summary.clone()));
        }
    }
    if let Ok(n) = named {
        scen_bad.extend(named_problems(n, &plain));
    }
    for (name, (ok, msg)) in &ran.scripts {
        println!("scenario boots: {name}: {} {msg}", if *ok { "ok" } else { "FAIL" });
        ran_scripts.insert(name.clone());
        if !ok {
            scen_bad.push(format!("{name}: {msg}"));
        }
    }
    let r = if scen_bad.is_empty() { Ok(()) } else { Err(scen_bad.join("; ")) };
    verdict.insert("scenario boots", (jobs::secs(ran.script_span), r));
    (verdict, universe)
}

/// What part B's jobs are, known before any of them runs: the scheduler's plan, the step of each of its groups, the
/// scripts the classes name, and the scenario step's reds found while planning.
pub(super) struct Planned {
    pub plan: Plan,
    pub steps_of: Vec<&'static str>,
    pub named: Result<BTreeSet<String>, String>,
    pub scen_bad: Vec<String>,
}

/// Part B's plan: the tests of the open or regressed load rows of plan/KNOWN-REDS.md (`reds::open_load_tests`, the
/// one reader of that file) run in the quiet phase, the ktest boots and the scripts the classes name beside each other.
pub(super) fn plan(gate: &mut Gate) -> Planned {
    let root = gate.root;
    let (alone, mut scen_bad) = match crate::reds::open_load_tests(root) {
        Ok(a) => (a, Vec::new()),
        Err(e) => (BTreeSet::new(), vec![format!("the quiet phase's tests cannot be read, every job ran beside the others: {e}")]),
    };
    let groups = ktest_groups(gate, &alone);
    let exclude = gate.interim.as_ref().map(|i| i.exclude.clone()).unwrap_or_default();
    let named = named_scripts(root, &exclude);
    let (scripts, bad) = scenario_scripts(gate, named.as_ref().unwrap_or(&BTreeSet::new()));
    scen_bad.extend(bad);
    if let Err(e) = &named {
        scen_bad.push(format!("the scripts the classes name cannot be read: {e}"));
    }
    let steps_of: Vec<&'static str> = groups.iter().map(|(s, _)| *s).collect();
    let plan = Plan { groups: groups.into_iter().map(|(_, g)| g).collect(), scripts, alone, gate: true };
    Planned { plan, steps_of, named, scen_bad }
}

/// Part B's steps, recorded in `steps()`'s order; the scripts it ran go to `ran_scripts` (fullrun runs the others).
pub(super) fn part_b(gate: &mut Gate, ran_scripts: &mut BTreeSet<String>) {
    let root = gate.root;
    // INT-W9 (WL-4 CR 5): the gate's image carries the musl programs (/bin/sh, busybox, the ABI-diff set), so the
    // sysroot is built once in a worktree that has none (offline, from the read-only sources); here at the latest,
    // earlier when a script step before boots V2.
    gate.ensure_sysroot();
    // TS-1: the ledger counts every boot from here on.
    gate.step("ledger start", || crate::ledger::start(root));
    let Planned { plan, steps_of, named, scen_bad } = plan(gate);
    let ctx = ScenarioCtx { rec: gate.rec.clone(), step: "scenario boots", t0: gate.t0 };
    println!("xtask: part B: the ktest boots and the scenario scripts run side by side (crate::sched): a step's seconds are its jobs' span");
    let ran = jobs::run(root, &plan, Duration::from_secs(DEFAULT_SCRIPT_TIMEOUT_S), &ctx);
    let (mut verdict, universe) = verdicts(&steps_of, ran, &named, scen_bad, ran_scripts);
    let t = Instant::now();
    let ledger = match &gate.interim {
        Some(i) => crate::ledger::check_interim(root, &universe, &i.list.ktest, &i.line()),
        None => crate::ledger::check(root, &universe),
    };
    verdict.insert("ledger", (t.elapsed().as_secs_f64(), ledger));
    for s in verdict_steps() {
        if let Some((secs, r)) = verdict.remove(s) {
            gate.ended(s, Duration::from_secs_f64(secs), r);
        }
    }
}

/// `cargo xtask test-qemu`: part B alone, with a run file of its own (a gate run: the views count it with part A's).
pub(in crate::suite) fn test_qemu(root: &Path, interim: Option<Interim>, rec: Option<Run>, t0: Instant) -> Result<(), String> {
    let mut gate = Gate::new(root, interim, rec, t0);
    part_b(&mut gate, &mut BTreeSet::new());
    gate.finish()
}

#[cfg(test)]
#[path = "part_b_tests.rs"]
mod tests;
