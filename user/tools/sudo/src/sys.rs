//! The only unsafe code of sudo and passwd: ids, the terminal's echo, poll and the boot clock (libc wrappers; each
//! block names what it touches).
#![allow(unsafe_code)]

use std::os::fd::AsRawFd;

fn err(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// (real uid, effective uid, real gid).
pub fn ids() -> (u32, u32, u32) {
    // SAFETY: getuid, geteuid and getgid take nothing and cannot fail.
    unsafe { (libc::getuid(), libc::geteuid(), libc::getgid()) }
}

/// The target's groups, then its gid and uid in all three places (setgroups, setresgid, setresuid), as sudo's
/// `set_perms` does before it runs the command.
pub fn become_user(uid: u32, gid: u32, groups: &[u32]) -> Result<(), String> {
    // SAFETY: setgroups reads `groups.len()` gids from the slice, which lives across the call.
    if unsafe { libc::setgroups(groups.len(), groups.as_ptr()) } != 0 {
        return Err(err("setgroups"));
    }
    // SAFETY: integer arguments only.
    if unsafe { libc::setresgid(gid, gid, gid) } != 0 {
        return Err(err("setresgid"));
    }
    // SAFETY: integer arguments only.
    if unsafe { libc::setresuid(uid, uid, uid) } != 0 {
        return Err(err("setresuid"));
    }
    Ok(())
}

pub fn isatty(fd: &impl AsRawFd) -> bool {
    // SAFETY: isatty only looks at the descriptor.
    unsafe { libc::isatty(fd.as_raw_fd()) == 1 }
}

/// The terminal's echo is off until this is dropped (sudo's `tgetpass`: ECHO, ECHOE, ECHOK, ECHONL off). TCSADRAIN
/// as sudo's `sudo_term_noecho`: what was typed ahead stays (TCSAFLUSH would drop a password typed quickly).
pub struct EchoOff {
    fd: i32,
    old: libc::termios,
}

pub fn echo_off(fd: &impl AsRawFd) -> Result<EchoOff, String> {
    let fd = fd.as_raw_fd();
    // SAFETY: termios is plain data; tcgetattr fills it.
    let mut old: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: tcgetattr writes into `old`, a local that outlives the call.
    if unsafe { libc::tcgetattr(fd, &mut old) } != 0 {
        return Err(err("tcgetattr"));
    }
    let mut t = old;
    t.c_lflag &= !(libc::ECHO | libc::ECHOE | libc::ECHOK | libc::ECHONL);
    // SAFETY: tcsetattr reads `t`, a local.
    if unsafe { libc::tcsetattr(fd, libc::TCSADRAIN, &t) } != 0 {
        return Err(err("tcsetattr"));
    }
    Ok(EchoOff { fd, old })
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        // SAFETY: tcsetattr reads `self.old`; a terminal that went away has nothing left to restore.
        unsafe { libc::tcsetattr(self.fd, libc::TCSADRAIN, &self.old) };
    }
}

/// Whether `fd` has input within `ms` (Ok(false): the time ran out).
pub fn readable(fd: &impl AsRawFd, ms: i32) -> Result<bool, String> {
    let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    loop {
        // SAFETY: poll reads and writes the one pollfd, a local.
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r >= 0 {
            return Ok(r > 0);
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Err(err("poll"));
        }
    }
}

/// Seconds of CLOCK_BOOTTIME (only moves forward; the time stamps' and faillock's clock).
pub fn boottime() -> i64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime writes into `ts`, a local; CLOCK_BOOTTIME always exists on Linux and BitsOS.
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) };
    ts.tv_sec
}

/// The session of this process (getsid(0)).
pub fn sid() -> u32 {
    // SAFETY: integer argument only; getsid(0) cannot fail for the caller itself.
    unsafe { libc::getsid(0) as u32 }
}

pub fn ppid() -> u32 {
    // SAFETY: getppid takes nothing.
    unsafe { libc::getppid() as u32 }
}

/// sudo's umask rule: the command gets the caller's umask joined with 022.
pub fn umask_join(add: u32) {
    // SAFETY: umask with an integer; read and set again.
    unsafe {
        let old = libc::umask(0o022);
        libc::umask(old | add);
    }
}

/// Whether `path` takes writes now (access W_OK: a read-only mount answers EROFS, root included).
pub fn writable(path: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(path) else { return false };
    // SAFETY: access reads the NUL-terminated path, a local that outlives the call.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// The limits sudo lifts for itself (sudo's limits.c `saved_limits`), restored for the command before it runs.
/// (The constants' type differs between libcs: u32 here, cast back at each call.)
const LIMITS: [u32; 8] = [
    libc::RLIMIT_AS as u32,
    libc::RLIMIT_CPU as u32,
    libc::RLIMIT_DATA as u32,
    libc::RLIMIT_FSIZE as u32,
    libc::RLIMIT_NOFILE as u32,
    libc::RLIMIT_NPROC as u32,
    libc::RLIMIT_RSS as u32,
    libc::RLIMIT_STACK as u32,
];

/// The caller's limits, as they were before `unlimit`.
pub struct Limits(Vec<(u32, libc::rlimit)>);

/// sudo's `unlimit_sudo`: every limit in `LIMITS` to infinity (where the kernel refuses that, as RLIMIT_NOFILE above
/// nr_open, to its hard limit), so the caller's limits cannot kill or starve sudo between the password check and its
/// count (an RLIMIT_FSIZE of 0 would make every faillock write fail). Any refusal ends sudo: it never runs on with
/// the caller's limits.
pub fn unlimit() -> Result<Limits, String> {
    let mut saved = Vec::with_capacity(LIMITS.len());
    for r in LIMITS {
        let mut old = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: getrlimit writes into `old`, a local.
        if unsafe { libc::getrlimit(r as _, &mut old) } != 0 {
            return Err(err("getrlimit"));
        }
        let inf = libc::rlimit { rlim_cur: libc::RLIM_INFINITY, rlim_max: libc::RLIM_INFINITY };
        // SAFETY: setrlimit reads `inf`, a local.
        if unsafe { libc::setrlimit(r as _, &inf) } != 0 {
            let hard = libc::rlimit { rlim_cur: old.rlim_max, rlim_max: old.rlim_max };
            // SAFETY: setrlimit reads `hard`, a local.
            if unsafe { libc::setrlimit(r as _, &hard) } != 0 {
                return Err(err("setrlimit"));
            }
        }
        saved.push((r, old));
    }
    Ok(Limits(saved))
}

impl Limits {
    /// sudo's `restore_limits`: the caller's limits again, for the command.
    pub fn restore(&self) -> Result<(), String> {
        for (r, old) in &self.0 {
            // SAFETY: setrlimit reads `old`, kept in self.
            if unsafe { libc::setrlimit(*r as _, old) } != 0 {
                return Err(err("setrlimit"));
            }
        }
        Ok(())
    }
}
