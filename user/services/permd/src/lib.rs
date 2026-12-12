//! permd (PM-3): Georg's rules per program. The rules are settings keys `perm.<program>.*` in settingsd (visible,
//! changed and undone there; only Georg's own input on the desktop or root changes them, settingsd's rules.rs),
//! one set of keys for every installed program (`keys`), handed to the kernel as rule text (`kernel`, the node
//! /dev/bitsos/permd only the boot's /bin/permd as root may open). The kernel's default for foreign programs is
//! permd's too (`keys::DEFAULT`, Georg 01.12.: they ask for the microphone, the camera and screen capture, as
//! GNOME and KDE do with Flatpak portals; the rest is allowed until Georg sets a rule). BitsOS's own programs are
//! allowed everything (the kernel's `ProgramId::is_own`).
//!
//! permd is the only answerer of the kernel's asks (`asks`): each one becomes the question „<Programm> möchte
//! auf das Mikrofon zugreifen“ with einmal / immer / nie, asked through bitsinstall's parts (bitscomp's dialog on
//! permd's confirmer socket, else the text console; only real input counts). „immer“ and „nie“ are kept as
//! settings (root's change, undone in settingsd like any other) before the kernel gets the answer. No answer by
//! the ask's deadline: the kernel's class default.
//!
//! `programs` maps ids to packages, `control` is the socket bitspkg's hook uses at install and removal,
//! `mcp` the read-only tool for Claude (changing the rules stays Georg's).
#![forbid(unsafe_code)]

pub mod asks;
pub mod control;
pub mod core;
pub mod kernel;
pub mod keys;
pub mod mcp;
pub mod programs;

/// The control socket (root only): bitspkg's hook at install and removal.
pub const SOCKET: &str = bitspkg::permd::SOCKET;

/// Keeps a session with a service up for as long as permd runs: `session` connects and serves until it ends and
/// says why, and whether it got as far as serving (then the back-off starts small again). Each new reason is
/// said once; the next try waits 0.2 s, doubling up to 5 s.
pub fn keep_trying(what: &str, mut session: impl FnMut() -> (String, bool)) -> ! {
    const MIN: std::time::Duration = std::time::Duration::from_millis(200);
    const MAX: std::time::Duration = std::time::Duration::from_secs(5);
    let mut backoff = MIN;
    let mut last = String::new();
    loop {
        let (why, served) = session();
        if served {
            last.clear();
            backoff = MIN;
        }
        if why != last {
            bitsinstall::log::info(&format!("{what}: {why} (trying again)"));
            last = why;
        }
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(MAX);
    }
}
