//! Jobs side by side within a budget: the host test binaries against the host's threads. Jobs start in the order
//! given (the caller puts the longest first); the first job that fits starts whenever one ends. A job fits when its
//! weight and the running ones' stay within the budget, or when nothing runs (a job heavier than the budget runs
//! alone).
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::channel;

pub struct Job<'a, T> {
    pub weight: usize,
    pub work: Box<dyn FnOnce() -> T + Send + 'a>,
}

/// Runs every job and gives their results in the jobs' order; a job that panicked gives `Err` with the panic's
/// message (a job that never sent would leave the pool waiting for ever).
pub fn run<'a, T: Send + 'a>(budget: usize, jobs: Vec<Job<'a, T>>) -> Vec<Result<T, String>> {
    let n = jobs.len();
    let mut waiting: Vec<(usize, Job<'a, T>)> = jobs.into_iter().enumerate().collect();
    let mut out: Vec<Option<Result<T, String>>> = (0..n).map(|_| None).collect();
    std::thread::scope(|s| {
        let (tx, rx) = channel::<(usize, Result<T, String>)>();
        // (index, weight) of each running job.
        let mut running: Vec<(usize, usize)> = Vec::new();
        loop {
            while let Some(at) = next_fit(&waiting, &running, budget) {
                let (i, job) = waiting.remove(at);
                running.push((i, job.weight));
                let tx = tx.clone();
                let work = job.work;
                s.spawn(move || {
                    let r = catch_unwind(AssertUnwindSafe(work)).map_err(|p| crate::util::panic_text(p.as_ref()));
                    // The receiver lives until every job has sent.
                    tx.send((i, r)).expect("the pool waits for every job");
                });
            }
            if running.is_empty() {
                break;
            }
            let (i, r) = rx.recv().expect("a running job sends its result");
            running.retain(|(j, _)| *j != i);
            out[i] = Some(r);
        }
    });
    out.into_iter().map(|r| r.expect("every job ran")).collect()
}

/// The first waiting job that may start now.
fn next_fit<T>(waiting: &[(usize, Job<'_, T>)], running: &[(usize, usize)], budget: usize) -> Option<usize> {
    let used: usize = running.iter().map(|(_, w)| w).sum();
    waiting.iter().position(|(_, j)| running.is_empty() || used + j.weight <= budget)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    /// (now, most) running weight, moved by each job.
    struct Load(Mutex<(usize, usize)>);

    impl Load {
        fn job<'a>(&'a self, weight: usize, ms: u64, log: &'a Mutex<Vec<(usize, bool)>>, id: usize) -> Job<'a, usize> {
            Job {
                weight,
                work: Box::new(move || {
                    {
                        let mut l = self.0.lock().unwrap();
                        l.0 += weight;
                        l.1 = l.1.max(l.0);
                    }
                    log.lock().unwrap().push((id, true));
                    std::thread::sleep(Duration::from_millis(ms));
                    log.lock().unwrap().push((id, false));
                    self.0.lock().unwrap().0 -= weight;
                    id
                }),
            }
        }
    }

    /// The running weight never passes the budget, every job runs once and the results keep the jobs' order; a job
    /// heavier than the whole budget still runs, alone.
    #[test]
    fn the_running_weight_stays_within_the_budget() {
        let load = Load(Mutex::new((0, 0)));
        let log = Mutex::new(Vec::new());
        let weights = [3, 5, 2, 4, 1, 4, 3, 2];
        let jobs = weights.iter().enumerate().map(|(i, w)| load.job(*w, 30, &log, i)).collect();
        assert_eq!(run(6, jobs), (0..weights.len()).map(Ok).collect::<Vec<_>>());
        let most = load.0.lock().unwrap().1;
        assert!(most <= 6 && most >= 5, "most running weight {most}: within the budget, and jobs did overlap");
        let load = Load(Mutex::new((0, 0)));
        let log = Mutex::new(Vec::new());
        let jobs = vec![load.job(9, 30, &log, 0), load.job(1, 30, &log, 1)];
        assert_eq!(run(4, jobs), [Ok(0), Ok(1)]);
        assert_eq!(*log.lock().unwrap(), [(0, true), (0, false), (1, true), (1, false)], "the heavy job ran alone");
    }

    /// A job that panics gives its message as `Err` and the pool still ends, with the other jobs' results.
    #[test]
    fn a_job_that_panics_is_an_error_not_a_hang() {
        let jobs: Vec<Job<'_, usize>> = vec![
            Job { weight: 1, work: Box::new(|| panic!("the runner broke")) },
            Job { weight: 1, work: Box::new(|| 7) },
            Job { weight: 1, work: Box::new(|| std::panic::panic_any(3_u8)) },
        ];
        assert_eq!(run(1, jobs), [Err("the runner broke".into()), Ok(7), Err("a panic without a message".into())]);
    }
}
