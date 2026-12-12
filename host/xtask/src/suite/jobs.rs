//! The QEMU work of a run as the scheduler's jobs (crate::sched): the boots of ktest groups (their vCPUs and memory
//! from their QEMU options) and scenario scripts (from their `# vcpus:` and `# mem:` marks). The gate's part B runs both
//! in one plan, `fullrun` its other scripts, `xtask ktest` its boots.
use super::{ScenarioCtx, Script, run_script};
use crate::ktest::{self, Boot, Echo, KtestOpts};
use crate::sched::{self, Job};
use crate::testreg::id::TestId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A ktest group of the plan: its boots run in the quiet phase when `alone`.
pub(super) struct Group {
    pub opts: KtestOpts,
    pub alone: bool,
}

pub(super) struct Plan {
    pub groups: Vec<Group>,
    /// In folder order, each folder's scripts by file name.
    pub scripts: Vec<Script>,
    /// The scripts of the quiet phase (`scenario:<folder>/<script>`; RE's set of tests with an open load row).
    pub alone: BTreeSet<TestId>,
    /// The gate's boots print their serial log as one block when they end; else the one boot of a run echoes it live.
    pub gate: bool,
}

/// What ran: per group its boots, per script its verdict, and the span of each group's jobs and of the scripts'.
pub(super) struct Ran {
    pub boots: Vec<Vec<Boot>>,
    pub group_span: Vec<Option<(Instant, Instant)>>,
    pub scripts: Vec<(String, (bool, String))>,
    pub script_span: Option<(Instant, Instant)>,
}

/// One span over spans: the first start to the last end.
pub(super) fn span_of(spans: impl IntoIterator<Item = Option<(Instant, Instant)>>) -> Option<(Instant, Instant)> {
    let s: Vec<(Instant, Instant)> = spans.into_iter().flatten().collect();
    Some((s.iter().map(|x| x.0).min()?, s.iter().map(|x| x.1).max()?))
}

/// A span's seconds (none: 0).
pub(super) fn secs(span: Option<(Instant, Instant)>) -> f64 {
    span.map_or(0.0, |(a, b)| (b - a).as_secs_f64())
}

enum Work {
    Boot { group: usize, name: String, filter: String },
    Script(usize),
}

/// A job's result with the place it goes to (its group, its script).
enum Out {
    Boot(usize, Boot),
    Script(usize, (bool, String)),
}

/// A script's job: its vCPUs and memory from its marks. A script without them cannot be planned: its red names
/// what is missing.
pub(super) fn script_job(s: &Script) -> Result<Job, String> {
    let file = format!("host/tests/{}/{}.sh", s.lane, s.name);
    let (vcpus, mem) = match (s.marks.vcpus, s.marks.mem.as_deref()) {
        (Some(v), Some(m)) => (v, m),
        (v, m) => {
            let missing: Vec<&str> = [("# vcpus:", v.is_none()), ("# mem:", m.is_none())].into_iter().filter(|(_, no)| *no).map(|(w, _)| w).collect();
            return Err(format!("{file} has no {} mark: the scheduler cannot know what its guests need", missing.join(" and no ")));
        }
    };
    let mem_mb = sched::mark_mb(mem).ok_or_else(|| format!("{file}: its `# mem:` mark {mem:?} is not <n>G, <n>M or 0"))?;
    Ok(Job { name: format!("{}/{}", s.lane, s.name), vcpus, mem_mb, after: None, alone: false, prio: None })
}

/// A boot's job: the vCPUs and memory its QEMU gets.
pub(super) fn boot_job(o: &KtestOpts, name: &str) -> Result<Job, String> {
    let q = ktest::boot_qemu(o, name, Vec::new());
    let mem = sched::mem_mb(&q.mem).ok_or_else(|| format!("{name}: QEMU's memory {:?} is not <n>G or <n>M", q.mem))?;
    Ok(Job { name: name.to_string(), vcpus: crate::qemu::vcpus(&q), mem_mb: mem, after: None, alone: false, prio: None })
}

/// The scripts' jobs in their folders' chains: each waits for the script before it in its folder, except the alone
/// ones, which leave the chain for the quiet phase; a script's seconds are what is left of its chain from it on.
/// The scripts that cannot be planned come back as reds.
fn script_jobs(scripts: &[Script], alone: &BTreeSet<TestId>, secs: &BTreeMap<String, f64>) -> (Vec<(usize, Job)>, Vec<(usize, String)>) {
    let (mut jobs, mut red) = (Vec::new(), Vec::new());
    let mut last: Option<(&str, usize)> = None;
    for (i, s) in scripts.iter().enumerate() {
        let mut j = match script_job(s) {
            Ok(j) => j,
            Err(e) => {
                red.push((i, e));
                continue;
            }
        };
        j.alone = alone.contains(&TestId::Scenario { folder: s.lane.clone(), script: s.name.clone() });
        if !j.alone {
            j.after = last.filter(|(l, _)| *l == s.lane).map(|(_, at)| at);
            last = Some((&s.lane, jobs.len()));
        }
        j.prio = secs.get(&j.name).copied();
        jobs.push((i, j));
    }
    // What is left of each chain from a script on: its own seconds and those of every later one with a record.
    for k in (0..jobs.len()).rev() {
        if let Some(own) = jobs[k].1.prio {
            let later = jobs[k + 1..].iter().find(|(_, n)| n.after == Some(k)).and_then(|(_, n)| n.prio).unwrap_or(0.0);
            jobs[k].1.prio = Some(own + later);
        }
    }
    (jobs, red)
}

/// The seconds of earlier gate runs in this tree's records; records that cannot be read are reported and the jobs
/// keep their declared order.
fn durations(root: &Path) -> crate::sched_hist::Durations {
    let dir = crate::util::xdir(root).join("results");
    crate::util::report(crate::sched_hist::read(&dir), || "sched: the records' seconds".into()).unwrap_or_default()
}

/// Runs the plan's boots and scripts under one budget of this host, the sysroot first when a script needs it.
pub(super) fn run(root: &Path, plan: &Plan, timeout: Duration, ctx: &ScenarioCtx) -> Result<Ran, String> {
    if plan.scripts.iter().any(|s| crate::sysroot_need::needs_sysroot(root, &s.path)) {
        crate::abi_diff::sysroot(root)?;
    }
    let (budget, line) = sched::budget_of_host(Path::new("/proc/meminfo"))?;
    println!("{line}");
    let hist = durations(root);
    let mut works: Vec<Work> = Vec::new();
    let mut jobs: Vec<Job> = Vec::new();
    let mut names = BTreeSet::new();
    for (g, gr) in plan.groups.iter().enumerate() {
        for (name, filter) in ktest::boots(&gr.opts) {
            if !names.insert(name.clone()) {
                return Err(format!("two boots are named {name}: their images and logs would be one"));
            }
            let mut j = boot_job(&gr.opts, &name)?;
            (j.alone, j.prio) = (gr.alone, hist.boot.get(&name).copied());
            jobs.push(j);
            works.push(Work::Boot { group: g, name, filter });
        }
    }
    let (sj, unplanned) = script_jobs(&plan.scripts, &plan.alone, &hist.scenario);
    let base = jobs.len();
    for (i, mut j) in sj {
        j.after = j.after.map(|a| a + base);
        jobs.push(j);
        works.push(Work::Script(i));
    }
    let n_boots = base;
    let echo = |gr: &Group| match (plan.gate, n_boots == 1 && plan.scripts.is_empty()) {
        (true, _) if gr.opts.filters.len() == 1 => Echo::Block,
        (true, _) => Echo::Quiet,
        (false, true) => Echo::Live,
        (false, false) => Echo::Quiet,
    };
    // One kernel per build (the debug and the release ktest kernel), made by the first of its boots while the
    // scripts already run; its other boots wait for it.
    let kernels: BTreeMap<bool, OnceLock<Result<crate::image::Artefacts, String>>> = plan.groups.iter().map(|g| (g.opts.build.release, OnceLock::new())).collect();
    let known = if plan.groups.is_empty() { Ok(Vec::new()) } else { ktest::known_names(root) };
    let spans: Mutex<Vec<Option<(Instant, Instant)>>> = Mutex::new(vec![None; works.len()]);
    let work = |k: usize| -> Out {
        let t = Instant::now();
        let out = match &works[k] {
            Work::Boot { group, name, filter } => {
                let gr = &plan.groups[*group];
                let b = match kernels[&gr.opts.build.release].get_or_init(|| ktest::build_kernel(root, &gr.opts)) {
                    Ok(art) => ktest::boot_one(root, &gr.opts, art, name, filter, echo(gr), &known),
                    Err(e) => red_boot(name, format!("the ktest kernel did not build: {e}")),
                };
                Out::Boot(*group, b)
            }
            Work::Script(i) => Out::Script(*i, run_script(root, &plan.scripts[*i], timeout, ctx)),
        };
        spans.lock().unwrap_or_else(|e| e.into_inner())[k] = Some((t, Instant::now()));
        out
    };
    let results = sched::run(&jobs, budget, &sched::host_free_now, &work)?;
    let spans = spans.into_inner().unwrap_or_else(|e| e.into_inner());
    let mut ran = Ran { boots: plan.groups.iter().map(|_| Vec::new()).collect(), group_span: Vec::new(), scripts: Vec::new(), script_span: None };
    let mut by_group: Vec<Vec<usize>> = plan.groups.iter().map(|_| Vec::new()).collect();
    let mut script_out: BTreeMap<usize, (bool, String)> = unplanned.into_iter().map(|(i, e)| (i, (false, e))).collect();
    let mut script_ks = Vec::new();
    for (k, r) in results.into_iter().enumerate() {
        match (r, &works[k]) {
            (Ok(Out::Boot(g, b)), _) => ran.boots[g].push(b),
            (Ok(Out::Script(i, v)), _) => {
                script_out.insert(i, v);
            }
            (Err(e), Work::Boot { group, name, .. }) => ran.boots[*group].push(red_boot(name, e)),
            (Err(e), Work::Script(i)) => {
                script_out.insert(*i, (false, e));
            }
        }
        match &works[k] {
            Work::Boot { group, .. } => by_group[*group].push(k),
            Work::Script(_) => script_ks.push(k),
        }
    }
    ran.group_span = by_group.iter().map(|ks| span_of(ks.iter().map(|&k| spans[k]))).collect();
    ran.script_span = span_of(script_ks.iter().map(|&k| spans[k]));
    ran.scripts = script_out.into_iter().map(|(i, v)| (format!("{}/{}", plan.scripts[i].lane, plan.scripts[i].name), v)).collect();
    Ok(ran)
}

/// A boot that did not get to its QEMU, with its line in the log.
fn red_boot(name: &str, why: String) -> Boot {
    ktest::print_block(&format!("ktest {name}: RED: {why}\n"));
    Boot { name: name.to_string(), summary: Default::default(), problems: vec![why] }
}

/// `xtask ktest`'s boots alone: no scripts, its groups' boots side by side under the host's budget.
pub fn run_boots(root: &Path, groups: Vec<KtestOpts>) -> Result<Vec<Vec<Boot>>, String> {
    let plan = Plan { groups: groups.into_iter().map(|opts| Group { opts, alone: false }).collect(), scripts: Vec::new(), alone: BTreeSet::new(), gate: false };
    let ctx = ScenarioCtx { rec: None, step: "ktest", t0: Instant::now() };
    Ok(run(root, &plan, Duration::ZERO, &ctx)?.boots)
}

#[cfg(test)]
#[path = "jobs_tests.rs"]
mod tests;
