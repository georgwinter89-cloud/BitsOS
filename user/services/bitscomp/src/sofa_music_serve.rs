//! INT-GM6 (GM-6m's change request 1): bitscomp starts the music player `/bin/bitsmusik serve` once per session,
//! as the session's own uid 1000 (never as root: init's services run as root), on a thread of its own (B4). Its
//! stderr is bitscomp's: those lines are its B6 events (a uid-1000 process cannot write /dev/kmsg). Exit code 1
//! means another instance already answers on the socket: no restart. Any other end restarts it after a wait that
//! doubles from 1 s up to 60 s, and starts again at 1 s once a run lasted a minute.
//!
//! The three helpers (this player, assist and bitsbench) start with an empty signal mask (`unmasked`): std hands
//! a child the parent thread's mask, and bitscomp blocks SIGHUP, SIGINT and SIGTERM for its signalfd, so a helper
//! started with a plain `Command` never ended on a SIGTERM and passed the mask to every program it started.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub const EXE: &str = "/bin/bitsmusik";
const FIRST: Duration = Duration::from_secs(1);
const MOST: Duration = Duration::from_secs(60);

/// The player's program: `/bin/bitsmusik` when it is there.
pub fn exe() -> Option<PathBuf> {
    Some(PathBuf::from(EXE)).filter(|p| crate::spawn::executable(p))
}

/// The wait before the next start, after a run of `ran` that followed a wait of `prev`.
pub fn next_wait(prev: Duration, ran: Duration) -> Duration {
    if ran >= MOST { FIRST } else { (prev * 2).clamp(FIRST, MOST) }
}

/// What to do after the player ended with `code` (None: by a signal).
pub fn restart(code: Option<i32>) -> bool {
    code != Some(1)
}

/// `c` starts its child with an empty signal mask. The pid is the child's own (fork and exec, no trampoline), so
/// the assist guard still accepts the helper by it; no parent-death signal: a helper may outlive its bitscomp.
pub fn unmasked(mut c: Command) -> Command {
    // SAFETY: `unblock_all` only calls sigemptyset and pthread_sigmask on a local set: async-signal-safe, no
    // allocation, as the closure between fork and exec needs.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut c, || {
            crate::spawn::unblock_all();
            Ok(())
        });
    }
    c
}

/// Starts the keeper thread when there is a player and bitscomp runs as uid 1000.
pub fn start(euid: u32) {
    let Some(exe) = exe() else { return };
    if euid != 1000 {
        eprintln!("bitscomp: music: not starting {} as uid {euid} (only the session's uid 1000)", exe.display());
        return;
    }
    if let Err(e) = std::thread::Builder::new().name("bitscomp-musikd".into()).spawn(move || keep(&exe)) {
        eprintln!("bitscomp: music: no keeper thread: {e} (the music card stays greyed)");
    }
}

fn keep(exe: &Path) {
    let mut wait = Duration::ZERO;
    loop {
        let began = Instant::now();
        let mut cmd = unmasked(Command::new(exe));
        cmd.arg("serve").stdin(std::process::Stdio::null());
        let code = match cmd.spawn() {
            Ok(mut c) => {
                eprintln!("bitscomp: music: started {} serve (pid {})", exe.display(), c.id());
                match c.wait() {
                    Ok(s) => s.code(),
                    Err(e) => {
                        eprintln!("bitscomp: music: waiting for the player failed: {e} (not restarted)");
                        return;
                    }
                }
            }
            Err(e) => {
                eprintln!("bitscomp: music: {} did not start: {e} (not restarted)", exe.display());
                return;
            }
        };
        if !restart(code) {
            eprintln!("bitscomp: music: another player already answers (exit 1), not restarted");
            return;
        }
        wait = next_wait(wait, began.elapsed());
        eprintln!("bitscomp: music: player ended ({}), restart in {} s", code.map_or("signal".to_string(), |c| format!("exit {c}")), wait.as_secs());
        std::thread::sleep(wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_up_to_a_minute_and_resets_after_a_long_run() {
        let s = Duration::from_secs;
        assert_eq!(next_wait(Duration::ZERO, s(0)), s(1));
        assert_eq!(next_wait(s(1), s(2)), s(2));
        assert_eq!(next_wait(s(32), s(2)), s(60));
        assert_eq!(next_wait(s(60), s(2)), s(60));
        assert_eq!(next_wait(s(60), s(61)), s(1));
    }

    fn sig_blk(pid: u32) -> String {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        status.lines().find_map(|l| l.strip_prefix("SigBlk:")).unwrap().trim().to_string()
    }

    #[test]
    fn a_helper_starts_with_an_empty_signal_mask_although_its_starter_blocks_signals() {
        // SAFETY: plain sigset_t values on the stack that sigemptyset/sigaddset fill before pthread_sigmask reads
        // them; the old mask of this test thread is put back before the end.
        let old = unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            let mut old: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for s in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
                libc::sigaddset(&mut set, s);
            }
            assert_eq!(libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old), 0);
            old
        };
        let mut plain = Command::new("sleep").arg("30").spawn().unwrap();
        let mut c = unmasked(Command::new("sleep"));
        let mut child = c.arg("30").spawn().unwrap();
        // SAFETY: `old` is the mask pthread_sigmask filled above.
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut()) };
        let (blk_plain, blk) = (sig_blk(plain.id()), sig_blk(child.id()));
        for p in [&mut plain, &mut child] {
            p.kill().unwrap();
            p.wait().unwrap();
        }
        assert_eq!(blk_plain, "0000000000004003", "the starter's mask reaches a plain child");
        assert_eq!(blk, "0000000000000000");
    }

    #[test]
    fn exit_one_is_another_player_and_ends_the_keeper() {
        assert!(!restart(Some(1)));
        assert!(restart(Some(0)));
        assert!(restart(Some(2)));
        assert!(restart(None));
    }
}
