//! VORRANG: whether a connection on ctxd's socket is the desktop (bitscomp, either build). The socket takes
//! any program of the session's uid; most habit events only teach what Georg did and may come from anyone,
//! but the Vorrang ones stand for his own input in the task manager and his own "Ja" to a high priority, which
//! only the desktop sees (`habits_vorrang::screened`). The answer is the kernel's, never the message's:
//! SO_PEERCRED's uid and BitsOS's record of the program that called `connect` (SO_PEERSEC
//! `bitsos:program:2:<program id>:<init|own>:<dev>:<ino>:<path>`, checked against the file at that path, as atspid and
//! settingsd do). A kernel without that record (Linux, the host tests) is asked through `/proc/<pid>/exe`.
//! bitscomp is not dumpable on BitsOS, so its exe link is closed to uid 1000 there: the record decides.

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use usys::label::{labelled, on_disk};

pub const DESKTOP: &[&str] = &[usys::label::DESKTOP_EXE];

/// The desktop's program files (the test build also takes `CTXD_TEST_DESKTOP`, paths split by `:`).
pub fn is_desktop(exe: &str) -> bool {
    DESKTOP.contains(&exe) || crate::knobs::var("CTXD_TEST_DESKTOP").is_some_and(|v| v.split(':').any(|p| p == exe))
}

/// Whether the peer of `s` is the desktop of ctxd's own user.
pub fn desktop(s: &UnixStream) -> bool {
    let fd = usize::try_from(s.as_raw_fd()).expect("an open descriptor is not negative");
    // No record of the peer is no desktop: the answer fails closed.
    let Ok((pid, uid, _)) = usys::peer_cred(fd) else { return false };
    let me = usys::geteuid().expect("geteuid cannot fail") as u32;
    if pid == 0 || uid != me {
        return false;
    }
    // No label, then /proc; a label that could not be asked, a process that ended or a path that is not text is
    // no desktop.
    let Ok(label) = usys::peer_label(fd) else { return false };
    let exe = match label.and_then(|l| labelled(&l, on_disk)) {
        Some(told) => told,
        None => std::fs::read_link(format!("/proc/{pid}/exe")).ok().and_then(|p| p.into_os_string().into_string().ok()),
    };
    exe.is_some_and(|e| is_desktop(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bitscomp_s_files() {
        assert!(is_desktop("/boot/BITSOS2/bin/bitscomp") && !is_desktop("/bin/bitscomp"));
        assert!(!is_desktop("/bin/ctxd") && !is_desktop("/data/home/1000/boot/BITSOS2/bin/bitscomp") && !is_desktop(""));
    }

    #[test]
    fn a_socket_pair_of_this_test_is_not_the_desktop() {
        let (a, _b) = UnixStream::pair().unwrap();
        assert!(!desktop(&a), "the test binary is not bitscomp");
    }
}
