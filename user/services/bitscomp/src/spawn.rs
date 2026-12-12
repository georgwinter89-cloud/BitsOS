//! WY-7: how bitscomp starts a program without forking itself on the loop thread. A fork copies the page tables
//! of the whole compositor (its frame images and caches: thousands of pages, shared copy-on-write, MM-5b) and
//! every page it then draws into faults back once (QEMU 2560x1440: ~3 ms per start, ten Strg+Alt+Enter read in
//! one turn held a frame 30 ms). A `pre_exec` closure (the parent-death signal) forces std onto that fork path,
//! so bitscomp starts its own small trampoline instead (`bitscomp exec PPID PROGRAM ARG...`) with posix_spawn
//! (glibc: clone with CLONE_VM|CLONE_VFORK, no copy; the loop waits only for the trampoline's exec), and the
//! trampoline sets the parent-death signal and becomes the program (execvp, the signal survives the exec as
//! with the closure before). Process group, environment and the pid bitscomp waits for are the same as before.
//!
//! The signal mask: std hands a child the parent's (both its paths), and bitscomp blocks SIGTERM, SIGINT and
//! SIGHUP for its signalfd (calloop `Signals`), so foot never saw the SIGTERM of bitscomp's end and was killed a
//! second later. The child starts with an empty mask now, as a program expects (`unblock_all`).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// bitscomp's own file for the trampoline (None: /proc/self/exe unreadable, or not a file we can name: the fork
/// path is used).
pub fn trampoline() -> Option<&'static Path> {
    static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();
    EXE.get_or_init(|| match std::env::current_exe() {
        Ok(p) => Some(p).filter(|p| p.is_absolute() && p.is_file()),
        Err(e) => {
            crate::report::error("spawn.no_trampoline", e);
            None
        }
    })
    .as_deref()
}

/// Kills and reaps bitscomp's own child `c`; the wait runs even when the kill failed, so no zombie stays behind. A
/// child that ended already is no error (InvalidInput: std reaped it in an earlier `try_wait`; ECHILD: nobody is
/// left to reap); any other failure is the event `name` (`step=kill` or `step=wait`), and the end goes on the same.
pub fn end_child(c: &mut std::process::Child, name: &str) {
    if let Err(e) = c.kill()
        && e.kind() != std::io::ErrorKind::InvalidInput
    {
        crate::report::warn(name, &format!("pid={} step=kill err={}", c.id(), svcevents::q(&e.to_string())));
    }
    if let Err(e) = c.wait()
        && e.raw_os_error() != Some(libc::ECHILD)
    {
        crate::report::warn(name, &format!("pid={} step=wait err={}", c.id(), svcevents::q(&e.to_string())));
    }
}

/// Whether `cmd` can be started: a path to an executable file, or a name found in `path` (execvp's search).
/// Checked before the start, so a missing program is still refused by `spawn` (the trampoline would only
/// report it from the child).
pub fn found(cmd: &str, path: &str, exe: impl Fn(&Path) -> bool) -> bool {
    if cmd.is_empty() {
        return false;
    }
    if cmd.contains('/') {
        return exe(Path::new(cmd));
    }
    path.split(':').map(|d| if d.is_empty() { "." } else { d }).any(|d| exe(&Path::new(d).join(cmd)))
}

/// The PATH a started program sees: the one in `env` (applied to the child), else bitscomp's own.
pub fn child_path(env: &[(String, String)], own: Option<String>) -> String {
    env.iter().rev().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone()).or(own).unwrap_or_default()
}

/// An executable regular file (access X_OK, as execvp asks).
pub fn executable(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return false };
    // SAFETY: `c` is a valid NUL-terminated string that outlives the call; access only reads it.
    p.is_file() && unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 }
}

/// The trampoline (`bitscomp exec PPID PROGRAM ARG...`): parent-death signal, then the program. Returns the exit
/// code only when it could not become the program.
pub fn exec_child(args: &[String]) -> i32 {
    use std::os::unix::process::CommandExt;
    let (Some(ppid), Some(cmd)) = (args.first().and_then(|p| p.parse::<libc::pid_t>().ok()), args.get(1)) else {
        eprintln!("bitscomp exec: want PPID PROGRAM [ARG]...");
        return 2;
    };
    unblock_all();
    // A crashed or killed bitscomp takes its started programs with it (SIGTERM), as a clean end does.
    // SAFETY: prctl and getppid touch no memory; EINVAL on a kernel without PR_SET_PDEATHSIG is ignored. A
    // parent already gone before the prctl: the program is not started.
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
        if libc::getppid() != ppid {
            libc::raise(libc::SIGTERM);
            return 143;
        }
    }
    let e = std::process::Command::new(cmd).args(&args[2..]).exec();
    eprintln!("bitscomp: cannot start {cmd}: {e}");
    127
}

/// A forked child that ends (SIGTERM) when the thread that starts it ends, so a crashed or killed bitscomp takes it
/// along as a clean end does (started from a thread that lives as long as the child, such as a service's keeper,
/// that is bitscomp's end too); its signal mask starts empty.
pub fn ends_with_us(c: &mut std::process::Command) {
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: prctl, getppid, raise and unblock_all are async-signal-safe and touch no memory of the parent (the
    // prctl fails only for a bad signal, and SIGTERM is none). A parent already gone before the prctl: the child
    // ends itself.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(c, move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            if libc::getppid() != parent {
                libc::raise(libc::SIGTERM);
            }
            unblock_all();
            Ok(())
        });
    }
}

/// An empty signal mask for this thread (async-signal-safe: also used between fork and exec).
pub fn unblock_all() {
    // SAFETY: `set` is a local sigset_t that sigemptyset fills before pthread_sigmask reads it; no allocation.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::pthread_sigmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
    }
}

/// B4 (CR of PK-L1a): the calling thread runs in the Background class, for helper threads whose work never holds
/// a frame (the library's scan and icon decoding). SCHED_IDLE is the Background class in `sched::attr` (SC-6); on
/// Linux it is the same idle weight. A refusal leaves the thread in bitscomp's own class; the caller reports it.
pub fn background_class() -> std::io::Result<()> {
    let p = libc::sched_param { sched_priority: 0 };
    // SAFETY: `p` is a valid, live sched_param that the call only reads; pid 0 is the calling thread.
    if unsafe { libc::sched_setscheduler(0, libc::SCHED_IDLE, &p) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Started programs end with bitscomp: SIGTERM first (foot then hangs up its shell and exits cleanly), SIGKILL
/// for what still runs after one second, so a hung program cannot hold the end of bitscomp (B4).
pub fn end_children(children: &mut Vec<(std::process::Child, Instant)>) {
    signal_groups(children, libc::SIGTERM);
    if wait_bounded(children, Duration::from_secs(1)) {
        return;
    }
    for (c, _) in children.iter() {
        eprintln!("bitscomp: pid {} did not end on SIGTERM within 1 s: SIGKILL to its group", c.id());
    }
    signal_groups(children, libc::SIGKILL);
    if !wait_bounded(children, Duration::from_secs(1)) {
        // A process stuck in the kernel does not hold bitscomp's end (B4); it stays a zombie until bitscomp is gone.
        let left: Vec<u32> = children.iter().map(|(c, _)| c.id()).collect();
        eprintln!("bitscomp: pids {left:?} still there 1 s after SIGKILL: not waited for");
    }
}

/// Each started program leads its own process group (wm.rs spawn), so the negative pid reaches the group.
fn signal_groups(children: &[(std::process::Child, Instant)], sig: libc::c_int) {
    for (c, _) in children {
        // SAFETY: kill(2) on the process group of our own unreaped child (its pid is still ours, and as group
        // leader it keeps the pgid alive); no memory is touched. ESRCH for an already empty group is ignored.
        unsafe { libc::kill(-(c.id() as libc::pid_t), sig) };
    }
}

/// Reaps until all are gone or `limit` has passed; true when none is left.
fn wait_bounded(children: &mut Vec<(std::process::Child, Instant)>, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    loop {
        children.retain_mut(|(c, _)| match c.try_wait() {
            Ok(status) => status.is_none(),
            // Not ours to wait for any more (ECHILD: reaped already) or not to be asked: counted as ended.
            Err(e) => {
                if e.raw_os_error() != Some(libc::ECHILD) {
                    crate::report::error("child.unwaitable", format!("pid {}: {e}", c.id()));
                }
                false
            }
        });
        if children.is_empty() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_follows_execvp() {
        let have = |p: &Path| p == Path::new("/usr/bin/foot") || p == Path::new("./tool") || p == Path::new("/opt/x");
        assert!(found("foot", "/bin:/usr/bin", have));
        assert!(!found("foot", "/bin", have));
        assert!(found("tool", "/bin::/usr/bin", have), "an empty PATH entry is the current directory");
        assert!(found("/opt/x", "", have));
        assert!(!found("/opt/y", "/opt", have));
        assert!(!found("", "/usr/bin", |_| true));
    }

    #[test]
    fn the_childs_path_is_searched() {
        let env = vec![("HOME".to_string(), "/".to_string()), ("PATH".to_string(), "/bin".to_string())];
        assert_eq!(child_path(&env, Some("/usr/bin".into())), "/bin");
        assert_eq!(child_path(&env[..1], Some("/usr/bin".into())), "/usr/bin");
        assert_eq!(child_path(&[], None), "");
    }

    #[test]
    fn a_child_is_ended_and_reaped_and_one_that_ended_already_is_no_error() {
        let c = crate::report::tests::capture();
        let mut live = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        end_child(&mut live, "spawn.test.end_failed");
        assert!(live.try_wait().unwrap().is_some(), "killed and reaped");
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        gone.wait().unwrap();
        end_child(&mut gone, "spawn.test.end_failed");
        assert_eq!(crate::report::tests::lines(&c), Vec::<String>::new());
    }

    #[test]
    fn trampoline_refuses_bad_arguments() {
        assert_eq!(exec_child(&[]), 2);
        assert_eq!(exec_child(&["x".into(), "foot".into()]), 2);
    }

    #[test]
    fn the_test_binary_is_its_own_trampoline_file() {
        assert!(trampoline().is_some_and(|p| p.is_absolute()));
        assert!(executable(trampoline().unwrap()));
        assert!(!executable(Path::new("/nonexistent/bitscomp")));
    }
}
