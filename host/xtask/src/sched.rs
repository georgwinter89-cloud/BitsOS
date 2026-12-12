//! One scheduler for the gate's QEMU jobs (plan/notes/tests-schneller.md speed-up 3): every job (a ktest boot, a
//! scenario script) declares its vCPUs and memory, and the sum of what runs stays under a budget taken from the host.
//! The longest job starts first, a folder's scripts run one after another in file-name order (they share the folder's
//! ports), and the jobs marked alone run at the end, one at a time, with nothing beside them (the quiet phase).
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub name: String,
    pub vcpus: u32,
    pub mem_mb: u64,
    /// The job that must have ended before this one starts (the script before it in its folder).
    pub after: Option<usize>,
    /// Runs in the quiet phase at the end, one at a time, nothing beside it.
    pub alone: bool,
    /// Its seconds from the records (a script: what is left of its folder's chain from it on); None: no record.
    pub prio: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub vcpus: u32,
    pub mem_mb: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Running,
    Done,
}

/// What the running jobs declared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InUse {
    pub vcpus: u32,
    pub mem_mb: u64,
    pub jobs: usize,
    /// A job runs that may have nothing beside it (an alone one, or one larger than the budget).
    pub solo: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    Start(usize),
    Wait,
    Done,
}

/// The memory the host keeps beside the gate: the repo's rule waits below 6 GB available, and a larger host keeps an
/// eighth of its memory, since wave builders run beside the gate.
const RESERVE_MB: u64 = 6 * 1024;

/// `4G` or `512M` (QEMU's `-m`, a script's `# mem:` mark through mark_mb) in MB.
pub fn mem_mb(v: &str) -> Option<u64> {
    let (n, per) = match (v.strip_suffix('G'), v.strip_suffix('M')) {
        (Some(n), _) => (n, 1024),
        (_, Some(n)) => (n, 1),
        _ => return None,
    };
    n.parse::<u64>().ok().filter(|n| *n > 0)?.checked_mul(per)
}

/// A script's `# mem:` mark in MB: mem_mb's forms, or `0` for a script that starts no guest (its `# vcpus: 0`). The
/// one reader of the mark (testreg/marks.rs, the scheduler's script jobs).
pub fn mark_mb(v: &str) -> Option<u64> {
    if v == "0" { Some(0) } else { mem_mb(v) }
}

/// `MemTotal` and `MemAvailable` of /proc/meminfo's text, in MB.
pub fn meminfo(text: &str) -> Result<(u64, u64), String> {
    let kb = |key: &str| -> Result<u64, String> {
        let l = text.lines().find(|l| l.split(':').next() == Some(key)).ok_or_else(|| format!("/proc/meminfo has no {key} line"))?;
        let mut w = l.split_whitespace().skip(1);
        match (w.next().map(str::parse::<u64>), w.next()) {
            (Some(Ok(n)), Some("kB")) => Ok(n / 1024),
            _ => Err(format!("/proc/meminfo: {l:?} is not `{key}: <n> kB`")),
        }
    };
    Ok((kb("MemTotal")?, kb("MemAvailable")?))
}

fn reserve(total_mb: u64) -> u64 {
    RESERVE_MB.max(total_mb / 8)
}

fn read_meminfo(file: &Path) -> Result<(u64, u64), String> {
    meminfo(&std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?)
}

/// What the host has beside its reserve now, read from `file` (/proc/meminfo).
pub fn host_free(file: &Path) -> Result<u64, String> {
    let (total, avail) = read_meminfo(file)?;
    Ok(avail.saturating_sub(reserve(total)))
}

/// The budget of this host: its CPU threads (as this process may use them) and what `file` (/proc/meminfo) says is
/// available, less the reserve; with the line that says so.
pub fn budget_of_host(file: &Path) -> Result<(Budget, String), String> {
    let cpus = std::thread::available_parallelism().map_err(|e| format!("the host's CPU count: {e}"))?.get() as u32;
    let (total, avail) = read_meminfo(file)?;
    let b = Budget { vcpus: cpus, mem_mb: avail.saturating_sub(reserve(total)) };
    let line = format!("sched: budget {} vCPUs and {} MB (the host's {cpus} CPU threads; {avail} MB available less a reserve of {} MB)", b.vcpus, b.mem_mb, reserve(total));
    Ok((b, line))
}

pub fn too_big(j: &Job, b: &Budget) -> bool {
    j.vcpus > b.vcpus || j.mem_mb > b.mem_mb
}

/// The order jobs are tried in: the jobs without a record first, in their declared order (one of them may be the
/// longest), then the longest first; equal ones keep their declared order.
pub fn order(jobs: &[Job]) -> Vec<usize> {
    let mut o: Vec<usize> = (0..jobs.len()).collect();
    o.sort_by(|&a, &b| match (jobs[a].prio, jobs[b].prio) {
        (None, None) => a.cmp(&b),
        (None, Some(_)) => std::cmp::Ordering::Less,
        (Some(_), None) => std::cmp::Ordering::Greater,
        (Some(x), Some(y)) => y.total_cmp(&x).then(a.cmp(&b)),
    });
    o
}

/// A job's predecessor comes before it and is no alone job (an alone job leaves its folder's chain), so every
/// pending job can start once what is before it ended.
pub fn check(jobs: &[Job]) -> Result<(), String> {
    for (i, j) in jobs.iter().enumerate() {
        match j.after {
            Some(a) if a >= i => return Err(format!("sched: {} waits for {}, which comes after it", j.name, jobs.get(a).map_or("nothing", |p| &p.name))),
            Some(a) if jobs[a].alone || j.alone => return Err(format!("sched: {} waits for {}, and an alone job is in no chain", j.name, jobs[a].name)),
            _ => {}
        }
    }
    Ok(())
}

/// The next job to start. The first ready job in `order` that is not alone is the head: it starts when it fits beside
/// what runs (and in what the host has left, `host_mb`), or when nothing runs; else nothing starts, so a large job is
/// never passed over for good. The alone jobs start one at a time once every other job has ended.
pub fn next(jobs: &[Job], order: &[usize], state: &[State], used: InUse, budget: &Budget, host_mb: Option<u64>) -> Pick {
    if state.iter().all(|s| *s == State::Done) {
        return Pick::Done;
    }
    if used.solo {
        return Pick::Wait;
    }
    let pending = |i: usize| state[i] == State::Pending;
    let ready = |i: usize| pending(i) && jobs[i].after.is_none_or(|a| state[a] == State::Done);
    if order.iter().any(|&i| pending(i) && !jobs[i].alone) {
        let Some(&head) = order.iter().find(|&&i| !jobs[i].alone && ready(i)) else { return Pick::Wait };
        let j = &jobs[head];
        let fits = used.vcpus + j.vcpus <= budget.vcpus && used.mem_mb + j.mem_mb <= budget.mem_mb && host_mb.is_none_or(|h| j.mem_mb <= h);
        return if fits || used.jobs == 0 { Pick::Start(head) } else { Pick::Wait };
    }
    if used.jobs > 0 {
        return Pick::Wait;
    }
    order.iter().find(|&&i| ready(i)).map_or(Pick::Wait, |&i| Pick::Start(i))
}

fn describe(j: &Job) -> String {
    format!("{} vCPU(s), {} MB", j.vcpus, j.mem_mb)
}

/// The plan as the log shows it: the budget, the order, the jobs without a record, the alone ones and the too large.
fn plan_lines(jobs: &[Job], order: &[usize], budget: &Budget) -> Vec<String> {
    let mut v = Vec::new();
    let none: Vec<&str> = order.iter().filter(|&&i| jobs[i].prio.is_none()).map(|&i| jobs[i].name.as_str()).collect();
    if none.len() == jobs.len() {
        v.push(format!("sched: no records for any of the {} job(s): declared order", jobs.len()));
    } else if !none.is_empty() {
        v.push(format!("sched: {} job(s) without a record go first, in declared order: {}", none.len(), none.join(", ")));
    }
    for (n, &i) in order.iter().enumerate() {
        let j = &jobs[i];
        let prio = j.prio.map_or("no record".to_string(), |s| format!("{s:.0} s"));
        let after = j.after.map_or(String::new(), |a| format!(", after {}", jobs[a].name));
        v.push(format!("sched: plan {:>3}. {} ({}, {prio}{after}{})", n + 1, j.name, describe(j), if j.alone { ", alone" } else { "" }));
    }
    let alone: Vec<&str> = order.iter().filter(|&&i| jobs[i].alone).map(|&i| jobs[i].name.as_str()).collect();
    if !alone.is_empty() {
        v.push(format!("sched: quiet phase: {} job(s) wait for every other job and run one at a time: {}", alone.len(), alone.join(", ")));
    }
    for j in jobs.iter().filter(|j| too_big(j, budget)) {
        v.push(format!("sched: {} wants {}, more than the budget: it runs with nothing beside it", j.name, describe(j)));
    }
    v
}

/// Runs every job (`work(index)` on a thread of its own) under `budget`; `host_mb` says what the host has left now
/// (None: not known; the budget alone counts). Each job's result by index; a job that panicked is an `Err` with the panic's message.
pub fn run<T: Send>(jobs: &[Job], budget: Budget, host_mb: &(dyn Fn() -> Option<u64> + Sync), work: &(dyn Fn(usize) -> T + Sync)) -> Result<Vec<Result<T, String>>, String> {
    check(jobs)?;
    let order = order(jobs);
    for l in plan_lines(jobs, &order, &budget) {
        println!("{l}");
    }
    let t0 = Instant::now();
    let mut state = vec![State::Pending; jobs.len()];
    let mut out: Vec<Option<Result<T, String>>> = (0..jobs.len()).map(|_| None).collect();
    let mut used = InUse::default();
    let mut started = vec![t0; jobs.len()];
    std::thread::scope(|s| -> Result<(), String> {
        let (tx, rx) = mpsc::channel::<(usize, Result<T, String>)>();
        loop {
            match next(jobs, &order, &state, used, &budget, if used.jobs > 0 { host_mb() } else { None }) {
                Pick::Done => return Ok(()),
                Pick::Start(i) => {
                    let j = &jobs[i];
                    let solo = j.alone || too_big(j, &budget);
                    (state[i], started[i]) = (State::Running, Instant::now());
                    used = InUse { vcpus: used.vcpus + j.vcpus, mem_mb: used.mem_mb + j.mem_mb, jobs: used.jobs + 1, solo };
                    let why = if j.alone { ", alone" } else if solo { ", nothing beside it (larger than the budget)" } else { "" };
                    println!(
                        "sched: start {} ({}) at +{} s{why}; in use {}/{} vCPU(s), {}/{} MB",
                        j.name,
                        describe(j),
                        t0.elapsed().as_secs(),
                        used.vcpus,
                        budget.vcpus,
                        used.mem_mb,
                        budget.mem_mb
                    );
                    let tx = tx.clone();
                    s.spawn(move || {
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(i))).map_err(|p| format!("the job {} panicked: {}", jobs[i].name, crate::util::panic_text(p.as_ref())));
                        // The receiver lives until every job ended.
                        tx.send((i, r)).expect("the scheduler waits for every job");
                    });
                }
                Pick::Wait if used.jobs == 0 => return Err("sched: nothing runs and nothing can start (a job waits for one that never ends)".into()),
                Pick::Wait => {
                    // A wait for the host's memory is looked at again every few seconds.
                    let (i, r) = match rx.recv_timeout(Duration::from_secs(5)) {
                        Ok(x) => x,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Err("sched: the jobs' channel closed while jobs ran".into()),
                    };
                    let j = &jobs[i];
                    state[i] = State::Done;
                    used = InUse { vcpus: used.vcpus - j.vcpus, mem_mb: used.mem_mb - j.mem_mb, jobs: used.jobs - 1, solo: false };
                    println!("sched: end {} after {} s at +{} s", j.name, started[i].elapsed().as_secs(), t0.elapsed().as_secs());
                    out[i] = Some(r);
                }
            }
        }
    })?;
    println!("sched: {} job(s) in {} s", jobs.len(), t0.elapsed().as_secs());
    Ok(out.into_iter().enumerate().map(|(i, r)| r.unwrap_or_else(|| Err(format!("the job {} left no result", jobs[i].name)))).collect())
}

/// What the host has left beside its reserve now; a /proc/meminfo that cannot be read is reported, and then the
/// budget alone counts.
pub fn host_free_now() -> Option<u64> {
    crate::util::report(host_free(Path::new("/proc/meminfo")), || "sched: the host's free memory".into())
}

#[cfg(test)]
#[path = "sched_tests.rs"]
mod tests;
