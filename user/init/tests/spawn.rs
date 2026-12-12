//! W67-4 on CachyOS: a program whose start fails while init's harvest runs. Its own binary, because the harvest
//! collects every child of the test process.

use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

use initlib::harvest::{self, Harvest};

/// 200 starts whose child fails before exec each answer their error while the harvest waits beside a long-lived
/// child, and the harvest collects none of them (init would name each as an unknown orphan). Fails with a harvest
/// that collects in a blocking wait4(-1) beside a spawn: it takes the failed child before std's own waitpid, and
/// std panics ("wait() should either return Ok or panic") inside init's round.
#[test]
fn a_start_that_fails_before_exec_is_an_error_not_a_panic() {
    let h = Harvest::start().expect("thread");
    let mut long = harvest::spawn(Command::new("/bin/sleep").arg("60")).expect("sleep");
    // As each round ends: init may have children now.
    h.wake();
    for i in 0..200 {
        let mut cmd = Command::new("/bin/true");
        // SAFETY: the hook calls nothing; it only answers an error, as a failed exec or sigprocmask in init's hook does.
        unsafe { cmd.pre_exec(|| Err(io::Error::from_raw_os_error(13))) };
        let got = harvest::spawn(&mut cmd).err().and_then(|e| e.raw_os_error());
        assert_eq!(got, Some(13), "start {i}");
    }
    let pid = long.id() as usize;
    long.kill().expect("kill the long-lived child");
    let end = Instant::now() + Duration::from_secs(10);
    let mut ended = Vec::new();
    while ended.is_empty() {
        assert!(Instant::now() < end, "the long-lived child was not collected");
        std::thread::sleep(Duration::from_millis(20));
        let (got, failed) = h.take();
        assert_eq!(failed, None);
        ended.extend(got);
    }
    assert_eq!(ended, vec![(pid, 9)], "only the killed child, none of the failed starts");
}
