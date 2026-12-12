//! W67-4 on CachyOS: init's collecting thread with no child at all. Its own binary, because the thread collects every
//! child of the test process.

use std::process::Command;
use std::time::{Duration, Instant};

use initlib::harvest::{self, Harvest};

/// The CPU time (user and system, in clock ticks) of this process's thread named `name`; a thread just started may
/// not carry its name yet.
fn ticks(name: &str) -> u64 {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(t) = thread_ticks(name) {
            return t;
        }
        assert!(Instant::now() < end, "no thread named {name}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn thread_ticks(name: &str) -> Option<u64> {
    for t in std::fs::read_dir("/proc/self/task").expect("/proc/self/task").flatten() {
        let comm = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
        if comm.trim() != name {
            continue;
        }
        let stat = std::fs::read_to_string(t.path().join("stat")).expect("the thread's stat");
        let rest = stat.rsplit_once(") ").expect("stat's comm").1;
        let f: Vec<&str> = rest.split(' ').collect();
        // utime and stime are fields 14 and 15 of stat, 12 and 13 after the state.
        return Some(f[11].parse::<u64>().expect("utime") + f[12].parse::<u64>().expect("stime"));
    }
    None
}

/// With no child, wait(2) answers ECHILD at once: the thread sleeps until the round's wake instead of asking again
/// and again, and a wake after a start lets it collect that child. Fails if the thread spins on ECHILD (a core busy
/// for as long as init has no child), or if a wake does not send it back into wait(2): then init never collects
/// again (no service restarts, zombies stay).
#[test]
fn with_no_child_the_harvest_sleeps_until_a_wake() {
    let h = Harvest::start().expect("thread");
    let quiet = |what: &str| {
        let t0 = ticks("init-reap");
        std::thread::sleep(Duration::from_millis(500));
        let used = ticks("init-reap") - t0;
        // A spinning thread uses about 50 ticks in 0.5 s; one asleep none.
        assert!(used <= 5, "{what}: the thread used {used} ticks in 0.5 s");
    };
    quiet("before any child");
    let child = harvest::spawn(Command::new("/bin/true").arg("x")).expect("true");
    let pid = child.id() as usize;
    // As each round ends: init may have children now.
    h.wake();
    let end = Instant::now() + Duration::from_secs(10);
    let mut ended = Vec::new();
    while ended.is_empty() {
        assert!(Instant::now() < end, "the child started after the wake was not collected");
        std::thread::sleep(Duration::from_millis(20));
        let (got, failed) = h.take();
        assert_eq!(failed, None);
        ended.extend(got);
    }
    assert_eq!(ended, vec![(pid, 0)]);
    // Dropped without a wait, as init does: the thread took it already.
    drop(child);
    quiet("with no child again");
}
