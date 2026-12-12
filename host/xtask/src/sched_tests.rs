//! The scheduler's rules with made-up jobs whose work sleeps and counts what runs beside it.
use super::*;
use std::sync::Mutex;

fn job(name: &str, vcpus: u32, mem_mb: u64, prio: Option<f64>) -> Job {
    Job { name: name.into(), vcpus, mem_mb, after: None, alone: false, prio }
}

/// What ran: per job its start and end, in the order of a shared clock of steps.
#[derive(Default)]
struct Trace {
    events: Mutex<Vec<(usize, bool)>>,
}

impl Trace {
    fn work(&self, i: usize, ms: u64) -> usize {
        self.events.lock().unwrap().push((i, true));
        std::thread::sleep(Duration::from_millis(ms));
        self.events.lock().unwrap().push((i, false));
        i
    }

    /// Per moment (after each event) the set of running jobs.
    fn running_sets(&self) -> Vec<Vec<usize>> {
        let mut now = Vec::new();
        let mut v = Vec::new();
        for (i, start) in self.events.lock().unwrap().iter() {
            if *start {
                now.push(*i);
            } else {
                now.retain(|x| x != i);
            }
            v.push(now.clone());
        }
        v
    }

    fn starts(&self) -> Vec<usize> {
        self.events.lock().unwrap().iter().filter(|(_, s)| *s).map(|(i, _)| *i).collect()
    }
}

fn plenty() -> Option<u64> {
    None
}

/// The sum of the running jobs' vCPUs and memory never passes the budget, over many made-up job sets.
#[test]
fn the_budget_is_never_exceeded() {
    let mut seed: u64 = 0x5eed;
    let mut rnd = |m: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % m
    };
    let budget = Budget { vcpus: 8, mem_mb: 8192 };
    for _ in 0..6 {
        let jobs: Vec<Job> = (0..24).map(|i| job(&format!("j{i}"), 1 + rnd(8) as u32, 512 * (1 + rnd(16)), Some(rnd(100) as f64))).collect();
        let ms: Vec<u64> = (0..jobs.len()).map(|_| 1 + rnd(15)).collect();
        let t = Trace::default();
        let r = run(&jobs, budget, &plenty, &|i| t.work(i, ms[i])).unwrap();
        assert_eq!(r.len(), jobs.len());
        assert!(r.iter().enumerate().all(|(i, x)| x.as_ref() == Ok(&i)));
        let mut peak = (0, 0);
        for set in t.running_sets() {
            let v: u32 = set.iter().map(|&i| jobs[i].vcpus).sum();
            let m: u64 = set.iter().map(|&i| jobs[i].mem_mb).sum();
            assert!(v <= budget.vcpus && m <= budget.mem_mb, "{set:?}: {v} vCPUs, {m} MB");
            peak = (peak.0.max(v), peak.1.max(m));
        }
        assert!(peak.0 > 1, "jobs ran beside each other: {peak:?}");
    }
}

/// The longest job by its records starts first; without any record the declared order holds and the plan says so;
/// a job without a record goes before the ones with records.
#[test]
fn the_longest_first_and_the_ones_without_a_record_before_them() {
    let jobs = [job("short", 1, 1, Some(3.0)), job("long", 1, 1, Some(90.0)), job("mid", 1, 1, Some(10.0))];
    assert_eq!(order(&jobs), [1, 2, 0]);
    let none = [job("a", 1, 1, None), job("b", 1, 1, None)];
    assert_eq!(order(&none), [0, 1]);
    let b = Budget { vcpus: 1, mem_mb: 1 };
    assert_eq!(plan_lines(&none, &order(&none), &b)[0], "sched: no records for any of the 2 job(s): declared order");
    let partial = [job("old", 1, 1, Some(50.0)), job("new", 1, 1, None), job("older", 1, 1, Some(70.0))];
    assert_eq!(order(&partial), [1, 2, 0]);
    assert_eq!(plan_lines(&partial, &order(&partial), &b)[0], "sched: 1 job(s) without a record go first, in declared order: new");
    // With one vCPU they run in that order.
    let t = Trace::default();
    run(&partial, b, &plenty, &|i| t.work(i, 1)).unwrap();
    assert_eq!(t.starts(), [1, 2, 0]);
}

/// The scripts of one folder never run at the same time and keep their order, even when a later one is the longest.
#[test]
fn a_folder_runs_one_script_after_another() {
    let mut jobs = vec![job("f/10", 1, 1, Some(1.0)), job("f/20", 1, 1, Some(500.0)), job("f/30", 1, 1, Some(2.0)), job("g/10", 1, 1, Some(3.0))];
    jobs[1].after = Some(0);
    jobs[2].after = Some(1);
    let t = Trace::default();
    run(&jobs, Budget { vcpus: 16, mem_mb: 1 << 20 }, &plenty, &|i| t.work(i, 3)).unwrap();
    let folder: Vec<usize> = t.starts().into_iter().filter(|&i| i < 3).collect();
    assert_eq!(folder, [0, 1, 2]);
    for set in t.running_sets() {
        assert!(set.iter().filter(|&&i| i < 3).count() <= 1, "{set:?}");
    }
    // A chain that points forward cannot start: refused before anything runs.
    let mut bad = vec![job("x/10", 1, 1, None), job("x/20", 1, 1, None)];
    bad[0].after = Some(1);
    assert!(run(&bad, Budget { vcpus: 4, mem_mb: 4 }, &plenty, &|i| i).unwrap_err().contains("comes after it"));
}

/// A job larger than the whole budget is not dropped and never waits forever: it runs with nothing beside it.
#[test]
fn a_job_larger_than_the_budget_runs_alone() {
    let jobs = [job("small1", 2, 100, Some(5.0)), job("huge", 20, 100, Some(9.0)), job("small2", 2, 100, Some(1.0)), job("fat", 1, 99_999, Some(2.0))];
    let b = Budget { vcpus: 8, mem_mb: 1000 };
    assert!(plan_lines(&jobs, &order(&jobs), &b).iter().any(|l| l == "sched: huge wants 20 vCPU(s), 100 MB, more than the budget: it runs with nothing beside it"));
    let t = Trace::default();
    let r = run(&jobs, b, &plenty, &|i| t.work(i, 3)).unwrap();
    assert!(r.iter().all(|x| x.is_ok()));
    for set in t.running_sets() {
        if set.contains(&1) || set.contains(&3) {
            assert_eq!(set.len(), 1, "{set:?}");
        }
    }
    assert_eq!(t.starts().len(), 4);
}

/// The alone jobs start only after every other job ended, one at a time; an alone job is in no chain.
#[test]
fn alone_jobs_run_at_the_end_one_at_a_time() {
    let mut jobs = vec![job("q1", 1, 1, Some(100.0)), job("n1", 1, 1, Some(1.0)), job("q2", 1, 1, None), job("n2", 1, 1, Some(2.0))];
    jobs[0].alone = true;
    jobs[2].alone = true;
    let t = Trace::default();
    run(&jobs, Budget { vcpus: 8, mem_mb: 8 }, &plenty, &|i| t.work(i, 3)).unwrap();
    let starts = t.starts();
    assert_eq!(&starts[2..], [2, 0], "the alone ones last, without-a-record first: {starts:?}");
    for set in t.running_sets() {
        if set.contains(&0) || set.contains(&2) {
            assert_eq!(set.len(), 1, "{set:?}");
        }
    }
    let lines = plan_lines(&jobs, &order(&jobs), &Budget { vcpus: 8, mem_mb: 8 });
    assert!(lines.iter().any(|l| l == "sched: quiet phase: 2 job(s) wait for every other job and run one at a time: q2, q1"), "{lines:?}");
    jobs[3].after = Some(2);
    assert!(check(&jobs).unwrap_err().contains("an alone job is in no chain"));
}

/// The head of the queue waits while the host has too little memory left beside what runs; nothing runs past it.
#[test]
fn the_head_waits_for_the_hosts_memory() {
    let jobs = [job("big", 1, 4000, Some(9.0)), job("small", 1, 10, Some(1.0))];
    let o = order(&jobs);
    let b = Budget { vcpus: 8, mem_mb: 100_000 };
    let one = InUse { vcpus: 1, mem_mb: 10, jobs: 1, solo: false };
    let st = [State::Pending, State::Pending];
    assert_eq!(next(&jobs, &o, &st, one, &b, Some(3000)), Pick::Wait);
    assert_eq!(next(&jobs, &o, &st, one, &b, Some(5000)), Pick::Start(0));
    // Nothing of the gate runs: it starts whatever the host says.
    assert_eq!(next(&jobs, &o, &st, InUse::default(), &b, Some(0)), Pick::Start(0));
    assert_eq!(next(&jobs, &o, &[State::Done, State::Done], InUse::default(), &b, None), Pick::Done);
}

/// A job that panics is a red result with its name and the panic's message, and the other jobs still run.
#[test]
fn a_panicking_job_is_red_and_the_others_run() {
    let jobs = [job("ok", 1, 1, None), job("boom", 1, 1, None), job("ok2", 1, 1, None)];
    let r = run(&jobs, Budget { vcpus: 4, mem_mb: 4 }, &plenty, &|i| if i == 1 { panic!("made up") } else { i }).unwrap();
    assert_eq!(r[0], Ok(0));
    assert_eq!(r[1], Err("the job boom panicked: made up".to_string()));
    assert_eq!(r[2], Ok(2));
}

/// /proc/meminfo's two lines in MB, and a file without them or with an odd one is an error with its reason; a mark's
/// or QEMU's memory in MB.
#[test]
fn meminfo_and_memory_words_are_read() {
    let text = "MemTotal:       48000000 kB\nMemFree:         4000000 kB\nMemAvailable:   40960000 kB\n";
    assert_eq!(meminfo(text), Ok((46875, 40000)));
    assert_eq!(meminfo("MemTotal: 1 kB\n").unwrap_err(), "/proc/meminfo has no MemAvailable line");
    assert!(meminfo("MemTotal: many kB\nMemAvailable: 1 kB\n").unwrap_err().contains("is not `MemTotal: <n> kB`"));
    assert!(meminfo("").is_err());
    let dir = std::env::temp_dir().join(format!("xt-sched-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("meminfo");
    std::fs::write(&f, text).unwrap();
    assert_eq!(host_free(&f), Ok(40000 - 6144));
    let (b, line) = budget_of_host(&f).unwrap();
    assert_eq!(b.mem_mb, 40000 - 6144);
    assert!(b.vcpus >= 1 && line.contains("less a reserve of 6144 MB"), "{line}");
    assert!(host_free(&dir.join("none")).unwrap_err().contains("none"));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((mem_mb("4G"), mem_mb("512M"), mem_mb("2G")), (Some(4096), Some(512), Some(2048)));
    assert_eq!((mem_mb("4"), mem_mb("0G"), mem_mb("G"), mem_mb(""), mem_mb("4T"), mem_mb("4€")), (None, None, None, None, None, None));
    assert_eq!(mem_mb(&format!("{}G", u64::MAX)), None, "a size past u64 is none, no overflow");
    assert_eq!((mark_mb("0"), mark_mb("4G"), mark_mb("512M")), (Some(0), Some(4096), Some(512)), "a mark: 0 for no guest");
    assert_eq!((mark_mb("0G"), mark_mb("0M"), mark_mb("4"), mark_mb("")), (None, None, None, None), "no guest is `0` alone");
}
