//! W67-4: init's ended children are collected the moment they end, by a thread that blocks in wait(2), not once per
//! round. A round can take far longer than its interval when the system is jammed (on 03.12. the namespace lock was
//! held 14 s and the address-space lock 8.7 s, and every round renames files under /etc and starts programs), and 9
//! zombies of Brave stood under init then. The round still says who ended (`reap.rs`): it takes what this thread
//! collected, so the matching of service pids stays on the round's thread.
//!
//! The thread only waits until some child has ended (waitid with WNOWAIT, which collects nothing) and then collects
//! under [`SPAWN`], which every start of a program in init holds ([`spawn`]): when exec fails in a child, std's spawn
//! collects that child itself and panics if another thread took it first (`wait() should either return Ok`).
//!
//! With no child at all, wait(2) answers ECHILD at once; the thread then sleeps until the end of the next round
//! ([`Harvest::wake`]), when init may have started programs. An orphan is handed to init only while some process
//! descends from it, so init then has children and the thread is in wait(2); a child the kernel itself gives init
//! while it has none is collected after the next round, as before. Any other wait error puts the thread to sleep the
//! same way and is handed to the round, which then collects itself, as init always did, until the thread's wait works
//! again: no end goes unseen while the error lasts.

use std::io;
use std::process::{Child, Command};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use usys::Errno;

/// Held while a program starts and while ended children are collected, so a collection never takes the child of a
/// spawn that is still under way.
static SPAWN: Mutex<()> = Mutex::new(());

fn spawn_guard() -> MutexGuard<'static, ()> {
    SPAWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts `cmd` as every program in init must be started while the harvest runs.
pub fn spawn(cmd: &mut Command) -> io::Result<Child> {
    let _g = spawn_guard();
    cmd.spawn()
}

/// A wait(2) call that failed with something other than "no child" or EINTR, and which call it was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaitFailed {
    pub call: &'static str,
    pub errno: Errno,
}

impl std::fmt::Display for WaitFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} failed ({})", self.call, self.errno)
    }
}

/// Ended children and the wait error that stopped the collection, if one did.
pub type Collected = (Vec<(usize, i32)>, Option<WaitFailed>);

/// Every child that has ended by now (wait4(-1, WNOHANG) until none), while no spawn is under way.
pub fn collect_ended() -> Collected {
    let _g = spawn_guard();
    let mut ended = Vec::new();
    loop {
        match usys::wait4(-1, usys::WNOHANG) {
            Ok((0, _)) | Err(usys::ECHILD) => return (ended, None),
            Ok(e) => ended.push(e),
            Err(usys::EINTR) => {}
            Err(errno) => return (ended, Some(WaitFailed { call: "wait4", errno })),
        }
    }
}

/// What the thread collected since the round last looked.
#[derive(Default)]
struct State {
    /// (pid, wait status), in the order they ended.
    ended: Vec<(usize, i32)>,
    /// The last wait(2) error other than "no child" and how many came since the round last looked: the round then
    /// collects itself (`reap.rs`), and the thread waits for the next wake.
    failed: Option<(WaitFailed, u32)>,
    wake: bool,
}

pub struct Harvest {
    state: Mutex<State>,
    cv: Condvar,
}

impl Harvest {
    /// The thread collecting children: it blocks in [`usys::wait_any_ended`] until one has ended and takes them with
    /// [`collect_ended`]. Started after init's signal mask is set, so the thread inherits it and never takes a signal
    /// meant for init's signalfd.
    pub fn start() -> io::Result<Arc<Harvest>> {
        let h = Arc::new(Harvest { state: Mutex::new(State::default()), cv: Condvar::new() });
        let t = h.clone();
        std::thread::Builder::new().name("init-reap".into()).spawn(move || t.run())?;
        Ok(h)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self) {
        loop {
            let failed = match usys::wait_any_ended() {
                Ok(()) => {
                    let (ended, failed) = collect_ended();
                    let mut s = self.lock();
                    s.ended.extend(ended);
                    match failed {
                        None => continue,
                        Some(f) => Some(f),
                    }
                }
                Err(usys::EINTR) => continue,
                Err(usys::ECHILD) => None,
                Err(errno) => Some(WaitFailed { call: "waitid", errno }),
            };
            let mut s = self.lock();
            if let Some(f) = failed {
                let times = s.failed.map_or(0, |(_, n)| n);
                s.failed = Some((f, times.saturating_add(1)));
            }
            while !s.wake {
                s = self.cv.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
            s.wake = false;
        }
    }

    /// Every child collected since the last take, in order, and the last wait error with how many came since then.
    pub fn take(&self) -> (Vec<(usize, i32)>, Option<(WaitFailed, u32)>) {
        let mut s = self.lock();
        (std::mem::take(&mut s.ended), s.failed.take())
    }

    /// Init may have children again (a round ended): a thread asleep after ECHILD or an error waits again.
    pub fn wake(&self) {
        self.lock().wake = true;
        self.cv.notify_one();
    }
}
