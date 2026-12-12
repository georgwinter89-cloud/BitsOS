//! Starting a program as the leader of a new session that owns the terminal on its fd 0, the way getty or a
//! terminal emulator starts a login shell (setsid, TIOCSCTTY, tcsetpgrp). ash enables job control only when
//! its process group is the terminal's foreground group (linux-7.3.1/drivers/tty/tty_jobctrl.c:365 tiocsctty,
//! :493 tiocspgrp).

use std::os::unix::process::CommandExt;
use std::process::Command;

const SETSID: usize = 112;
const GETPID: usize = 39;
const SETGROUPS: usize = 116;
const SETRESUID: usize = 117;
const SETRESGID: usize = 119;
const TIOCSCTTY: usize = 0x540E;
const TIOCSPGRP: usize = 0x5410;

/// Who the program runs as (STB: the console shell is the user's, uid 1000): its uid, gid and supplementary groups
/// (at most `GROUPS_MAX`, fixed so the hook needs no allocation).
#[derive(Clone, Copy, Debug)]
pub struct Ids {
    pub uid: u32,
    pub gid: u32,
    pub groups: [u32; GROUPS_MAX],
    pub ngroups: usize,
}

pub const GROUPS_MAX: usize = 8;

/// Makes `cmd`'s child a session leader with fd 0 as its controlling terminal and its own group in the
/// foreground. `steal` = 1 takes the terminal from another session (Linux allows it to CAP_SYS_ADMIN, here
/// root). setsid failing fails the spawn; a terminal that refuses (fd 0 is not a terminal, or it belongs to
/// another session) leaves a working program without job control and a line on fd 2. `ids`: after the terminal is
/// its own, the child drops to these ids (setgroups, setresgid, setresuid, as login does), so the root-only steal
/// happens first; std's `Command::uid` would drop before this hook runs. A drop that fails fails the spawn.
pub fn console_session(cmd: &mut Command, steal: bool, ids: Option<Ids>) {
    let arg = steal as usize;
    let hook = move || -> std::io::Result<()> {
        // Only raw syscalls between fork and exec: async-signal-safe, no allocation, no locks.
        // SAFETY: setsid and getpid take no pointers.
        let sid = unsafe { super::raw(SETSID, [0; 6]) };
        if sid < 0 {
            return Err(std::io::Error::from_raw_os_error(-sid as i32));
        }
        // SAFETY: TIOCSCTTY takes an integer argument, not a pointer.
        let r = unsafe { super::raw(super::nr::IOCTL, [0, TIOCSCTTY, arg, 0, 0, 0]) };
        if r < 0 {
            note(b"init: console shell without job control (TIOCSCTTY failed, errno ", -r);
            return Ok(());
        }
        // SAFETY: getpid takes no pointers.
        let pgrp = unsafe { super::raw(GETPID, [0; 6]) } as i32;
        // SAFETY: TIOCSPGRP reads one int (pid_t) from &pgrp, a local that lives across the call.
        let r = unsafe { super::raw(super::nr::IOCTL, [0, TIOCSPGRP, &pgrp as *const i32 as usize, 0, 0, 0]) };
        if r < 0 {
            note(b"init: console shell not in the foreground (TIOCSPGRP failed, errno ", -r);
        }
        if let Some(i) = ids {
            let n = i.ngroups.min(GROUPS_MAX);
            // SAFETY: setgroups reads `n` u32 values from `i.groups`, a copy on this stack; the others take integers.
            let steps = unsafe {
                [
                    super::raw(SETGROUPS, [n, i.groups.as_ptr() as usize, 0, 0, 0, 0]),
                    super::raw(SETRESGID, [i.gid as usize, i.gid as usize, i.gid as usize, 0, 0, 0]),
                    super::raw(SETRESUID, [i.uid as usize, i.uid as usize, i.uid as usize, 0, 0, 0]),
                ]
            };
            if let Some(r) = steps.into_iter().find(|r| *r < 0) {
                return Err(std::io::Error::from_raw_os_error(-r as i32));
            }
        }
        Ok(())
    };
    // SAFETY: the hook runs in the forked child before exec and only makes raw system calls on locals (see
    // above); it touches no lock, allocator or state shared with the parent.
    unsafe {
        cmd.pre_exec(hook);
    }
}

/// Writes `msg`, the decimal `errno` and ")\n" to fd 2 from a stack buffer (usable between fork and exec).
fn note(msg: &[u8], errno: isize) {
    let mut buf = [0u8; 128];
    let mut n = 0;
    for &b in msg.iter().take(100) {
        buf[n] = b;
        n += 1;
    }
    let mut digits = [0u8; 20];
    let mut d = 0;
    let mut v = errno.unsigned_abs();
    loop {
        digits[d] = b'0' + (v % 10) as u8;
        d += 1;
        v /= 10;
        if v == 0 || d == digits.len() {
            break;
        }
    }
    while d > 0 && n < buf.len() - 2 {
        d -= 1;
        buf[n] = digits[d];
        n += 1;
    }
    buf[n] = b')';
    buf[n + 1] = b'\n';
    n += 2;
    // SAFETY: write reads n bytes from buf, a local array of at least n bytes.
    unsafe {
        super::raw(super::nr::WRITE, [2, buf.as_ptr() as usize, n, 0, 0, 0]);
    }
}
