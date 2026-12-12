//! The service's only unsafe code (no_new_privs and the seccomp filter are usys's): PR_SET_DUMPABLE and the filter
//! probe's fork (libc wrappers; each block names what it touches). SO_PEERCRED and the text console's devices go
//! through usys (the lib's `peer_check`, `console_tty`; the filter probe makes the console's calls through it too).

use bitsinstall::filter::Insn;

fn err(what: &str) -> String {
    let e = std::io::Error::last_os_error();
    format!("{what}: errno {}", e.raw_os_error().unwrap_or(0))
}

/// Not dumpable: no core file, and /proc/<pid>/mem and friends stay closed to others (Linux `SUID_DUMP_DISABLE`).
pub fn not_dumpable() -> Result<(), String> {
    // SAFETY: prctl with integer arguments only.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(err("prctl(PR_SET_DUMPABLE, 0)"));
    }
    Ok(())
}

/// no_new_privs, then the filter for this thread and every thread it starts (call while it has one thread;
/// `usys::seccomp::set_filter`, shared with ctxd's extract worker).
pub fn seccomp(prog: &[Insn]) -> Result<(), String> {
    let prog: Vec<(u16, u8, u8, u32)> = prog.iter().map(|i| (i.code, i.jt, i.jf, i.k)).collect();
    usys::seccomp::set_filter(&prog).map(drop).map_err(|e| format!("seccomp: {e}"))
}

pub fn euid() -> u32 {
    // SAFETY: geteuid takes nothing and cannot fail.
    unsafe { libc::geteuid() }
}

/// For the filter probe: a fork-style clone, which the filter must answer by ending the process.
pub fn raw_fork() -> i64 {
    // SAFETY: clone with flags = SIGCHLD and a null stack is fork: the child leaves at once through _exit.
    let r = unsafe { libc::syscall(libc::SYS_clone, libc::SIGCHLD as libc::c_long, 0 as libc::c_long, 0 as libc::c_long, 0 as libc::c_long, 0 as libc::c_long) };
    if r == 0 {
        // SAFETY: the child ends without running destructors or flushing the parent's buffers.
        unsafe { libc::_exit(0) };
    }
    r
}
