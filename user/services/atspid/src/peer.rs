//! Who may ask C3: root (the checks' command line) and, of the session's user, only the desktop (bitscomp, either
//! build). Durchblick's rule: the element list goes to the desktop; agents get it from bitscomp only while Georg's
//! keyboard release holds, and no other program of the session reads Brave's page or acts in it through here.
//! The program comes from the kernel's record at `connect` (BitsOS's SO_PEERSEC label
//! `bitsos:program:2:<program id>:<init|own>:<dev>:<ino>:<path>`, checked against the file at that path, as settingsd does);
//! a kernel without that record (Linux, the host tests) is asked through `/proc/<pid>/exe`. bitscomp gave root up
//! and is not dumpable, so its exe link is closed to uid 1000: on BitsOS the label is what decides.

use std::os::fd::{AsFd, AsRawFd};
use std::path::PathBuf;
use usys::label::{labelled, on_disk};

pub const DESKTOP: &[&str] = &[usys::label::DESKTOP_EXE];

/// The program at the other end of `s`, connected by process `pid`.
pub fn program(s: &impl AsFd, pid: i32) -> Option<String> {
    let fd = usize::try_from(s.as_fd().as_raw_fd()).expect("an open descriptor is not negative");
    // A label that could not be asked names nobody; no label at all (Linux) leaves it to /proc.
    let Ok(label) = usys::peer_label(fd) else { return None };
    if let Some(label) = label {
        if let Some(told) = labelled(&label, on_disk) {
            return told;
        }
    }
    // A process that ended, or a path that is not text: nobody, which `allowed` refuses.
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    exe.into_os_string().into_string().ok()
}

/// Root, or the session's user through the desktop or a program `extra` names (`serve --peer`, the host tests).
pub fn allowed(uid: u32, session: u32, exe: Option<&str>, extra: &[PathBuf]) -> Result<(), String> {
    let known = |e: &str| DESKTOP.contains(&e) || extra.iter().any(|x| x.as_os_str() == e);
    match (uid, exe) {
        (0, _) => Ok(()),
        (u, Some(e)) if u == session && known(e) => Ok(()),
        (u, e) if u == session => Err(format!("Fremde Programme liest Durchblick nur für den Schreibtisch ({} fragt)", e.unwrap_or("ein unbekanntes Programm"))),
        (u, _) => Err(format!("Benutzer {u} darf fremde Programme nicht lesen")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_root_and_the_desktop() {
        assert!(allowed(0, 1000, None, &[]).is_ok());
        assert!(allowed(1000, 1000, Some("/boot/BITSOS2/bin/bitscomp"), &[]).is_ok());
        assert!(allowed(1000, 1000, Some("/bin/bitscomp"), &[]).is_err(), "not the desktop's place");
        assert!(allowed(1000, 1000, Some("/data/home/1000/.steam/game"), &[]).is_err(), "a game of the session");
        assert!(allowed(1000, 1000, None, &[]).is_err(), "a program nobody can name");
        assert!(allowed(1001, 1000, Some("/boot/BITSOS2/bin/bitscomp"), &[]).is_err(), "another user");
        assert!(allowed(1000, 1000, Some("/t/bridge"), &[PathBuf::from("/t/bridge")]).is_ok());
    }
}
