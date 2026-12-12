//! The end of a file view's process: what it still holds for bitscomp goes out before the process does. A dialog
//! answers and ends in one turn; when bitscomp had not read the look before it yet, the answer waited in the outbox
//! and went with the process, so the program never heard back (Mini-PC 09.12.: Brave dropped every download).

use std::os::unix::net::UnixStream;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

use crate::files_wire::Out;

/// How long bitscomp may take no byte at all before the rest is given up (it is gone or hangs; while it reads,
/// the wait goes on).
pub const STALL: Duration = Duration::from_secs(5);

/// Writes everything `out` holds to `desk`, waiting while bitscomp takes bytes. Err: how much is lost and why (the
/// link failed, or `stall` passed without bitscomp taking a byte).
pub fn drain(out: &mut Out, desk: &UnixStream, stall: Duration) -> Result<(), String> {
    let mut w = desk;
    loop {
        let held = out.held();
        out.flush(&mut w).map_err(|e| format!("{held} bytes to bitscomp not sent: {e}"))?;
        if !out.pending() {
            return Ok(());
        }
        let t = Timespec { tv_sec: stall.as_secs() as i64, tv_nsec: i64::from(stall.subsec_nanos()) };
        let mut fds = [PollFd::new(desk, PollFlags::OUT)];
        match poll(&mut fds, Some(&t)) {
            Ok(0) => return Err(format!("{} bytes to bitscomp not sent: it took none for {} ms", out.held(), stall.as_millis())),
            Ok(_) => {}
            Err(e) if e == Errno::INTR => {}
            Err(e) => return Err(format!("{} bytes to bitscomp not sent: poll: {e}", out.held())),
        }
    }
}

#[cfg(test)]
#[path = "files_drain_tests.rs"]
mod tests;
