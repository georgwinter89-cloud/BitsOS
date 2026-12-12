//! Waiting for child processes: wait4, waitid and the wait status as text.

use super::{SysResult, nr, raw, ret};

/// wait4(pid, &status, options, NULL): (pid, raw status). With WNOHANG and nothing ended: Ok((0, 0)).
pub fn wait4(pid: isize, options: usize) -> SysResult<(usize, i32)> {
    let mut st = 0i32;
    // SAFETY: the kernel writes one int into st; rusage is NULL.
    ret(unsafe { raw(nr::WAIT4, [pid as usize, &mut st as *mut i32 as usize, options, 0, 0, 0]) }).map(|p| (p, st))
}
pub const WNOHANG: usize = 1;

/// waitid(P_ALL, 0, NULL, WEXITED | WNOWAIT, NULL): blocks until some child has ended and leaves it a zombie, for a
/// later wait4 to collect. Init's harvest waits with it so it never takes a child that std's spawn still waits for.
pub fn wait_any_ended() -> SysResult<()> {
    use uapi::ab::wait::{P_ALL, WEXITED, WNOWAIT};
    // SAFETY: infop and rusage are NULL; the kernel writes nothing.
    ret(unsafe { raw(uapi::ab::nr_more::WAITID, [P_ALL as usize, 0, 0, (WEXITED | WNOWAIT) as usize, 0, 0]) }).map(drop)
}

/// The wait status as text: `exit N` or `signal N` (or `stopped`/`status 0x..`).
pub fn status_text(st: i32) -> String {
    let sig = st & 0x7f;
    if sig == 0 {
        format!("exit {}", (st >> 8) & 0xff)
    } else if sig == 0x7f {
        "stopped".to_string()
    } else {
        format!("signal {sig}")
    }
}
