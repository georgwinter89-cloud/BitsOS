//! W67-4 on CachyOS: init's collecting thread with the real wait4, as a child subreaper (the same kernel path as PID
//! 1: an orphan is handed to it). Its own binary, because the thread collects every child of the test process.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use initlib::harvest::{self, Harvest};

fn state(pid: usize) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(") ").and_then(|(_, rest)| rest.chars().next())
}

/// An orphan handed to init and the shell that left it both leave the process table (no zombie) while the main
/// thread never looks, as a round held up for seconds in a jam; the round's later take names both. Fails with init's
/// old once-per-round wait4, where an orphan stays a zombie until the next round comes round.
#[test]
fn an_orphan_is_collected_while_the_round_is_held_up() {
    // SAFETY: prctl with two integer arguments; it touches no memory of this process.
    assert_eq!(unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1 as libc::c_ulong) }, 0, "subreaper");
    let h = Harvest::start().expect("thread");
    let mut sh = harvest::spawn(Command::new("/bin/sh").args(["-c", "sleep 0.3 >/dev/null & echo $!"]).stdout(Stdio::piped())).expect("sh");
    let shell = sh.id() as usize;
    // As each round ends: init may have children now.
    h.wake();
    let mut out = String::new();
    sh.stdout.take().expect("stdout").read_to_string(&mut out).expect("read the orphan's pid");
    // Dropped without a wait, as init does: the thread collects it.
    drop(sh);
    let orphan: usize = out.trim().parse().expect("the orphan's pid");
    let end = Instant::now() + Duration::from_secs(10);
    while state(orphan).is_some() || state(shell).is_some() {
        assert!(Instant::now() < end, "still in the table: orphan {orphan} {:?}, shell {shell} {:?}", state(orphan), state(shell));
        std::thread::sleep(Duration::from_millis(20));
    }
    let (ended, failed) = h.take();
    let pids: Vec<usize> = ended.iter().map(|&(p, _)| p).collect();
    assert!(pids.contains(&orphan) && pids.contains(&shell), "{ended:?}");
    assert_eq!(failed, None);
}
