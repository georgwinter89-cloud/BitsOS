//! Who asks: the file view's own process and nobody else. The answer is the kernel's: `SO_PEERCRED`'s pid and uid
//! and BitsOS's record of the program that called `connect` (`SO_PEERSEC`, `usys::label`), checked against the file
//! at its path; a kernel without the record (Linux, the host tests) is asked through `/proc/<pid>/exe`. The file
//! view runs in the same file as the compositor (`bitscomp page dateien`, bitscomp's page_app.rs), so its argv
//! tells the two apart: read from `/proc/<pid>/cmdline` (root reads it although bitscomp is not dumpable), with
//! the process's start time read before and after (a pid given to another process in between names nobody) and
//! its program read once more (one that exec'ed another program after its connect is not the file view any more).
//! A process in a user or mount namespace of its own (a room of bubblewrap) is nobody too, as settingsd has it:
//! whoever made the namespace drives the program or chose the files it sees.
//!
//! Two steps, as settingsd has them: [`seen`] runs on the accept thread and asks only what the kernel holds in
//! memory (the socket, `/proc`), so a stranger is turned away there and never gets a thread; [`Seen::settle`] runs
//! on the asker's own thread and asks the file system whether the program is the very file at bitscomp's path.
//!
//! The socket and `/proc` reads, and the namespaces compared (user and mount), are settingsd's (`usys::label::peer`).
//! Where this check differs from settingsd's and ctxd's: bitseject is root and asks for another user, and it
//! needs the argv.

use usys::label::{Runs, recorded};
pub use usys::label::peer::Socket;

/// The person's uid: the file view runs as it.
pub const PERSON: u32 = 1000;
/// The file view's program: the desktop's file (the file view is a process of bitscomp).
pub const FILE_VIEW_EXE: &str = usys::label::DESKTOP_EXE;
/// The file view's words after the program (bitscomp's page_app.rs `argv`, page_kind.rs `FILES`). bitscomp cannot
/// be asked for them: it will depend on this crate for `client::ask`.
pub const FILE_VIEW_ARGS: [&[u8]; 2] = [b"page", b"dateien"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    NoPeer,
    NotThePerson(u32),
    /// Its program could not be told (gone, another file at its path, a namespace of its own).
    Untold,
    NotTheFileView(String),
    /// bitscomp, but not its file view (the compositor, another page).
    NotItsPage,
    /// In a user or mount namespace of its own.
    Apart,
    /// The pid changed hands, or the process ran another program, while it was looked at.
    Changed,
}

/// What the check reads of `/proc` (tests bring their own to play a pid that changes hands).
pub trait Procs {
    /// Field 22 of `/proc/<pid>/stat`: when it started, in clock ticks since boot.
    fn start(&self, pid: u32) -> Option<u64>;
    /// `/proc/<pid>/exe`: the path and the file behind it.
    fn runs(&self, pid: u32) -> Option<Runs>;
    /// `/proc/<pid>/cmdline`: the argv, NUL-separated.
    fn cmdline(&self, pid: u32) -> Option<Vec<u8>>;
    /// It lives in bitseject's own user and mount namespace (false when the kernel does not say).
    fn native(&self, pid: u32) -> bool;
}

pub struct ProcFs;

impl Procs for ProcFs {
    fn start(&self, pid: u32) -> Option<u64> {
        usys::label::peer::start(pid)
    }
    fn runs(&self, pid: u32) -> Option<Runs> {
        usys::label::peer::runs(pid)
    }
    fn cmdline(&self, pid: u32) -> Option<Vec<u8>> {
        std::fs::read(format!("/proc/{pid}/cmdline")).ok()
    }
    fn native(&self, pid: u32) -> bool {
        usys::label::peer::same_namespaces(pid, &["user", "mnt"])
    }
}

/// A peer that passed the checks of the kernel's memory: what it ran at connect (`first`, the record or `/proc`)
/// and what `/proc` said it runs after its argv was read (`now`), both at bitscomp's path.
#[derive(Debug)]
pub struct Seen {
    pub pid: u32,
    first: Runs,
    now: Runs,
}

/// The accept thread's step: who the peer of `s` is, from the kernel's memory alone. The record of connect decides
/// where there is one; only without one is `/proc` asked what the pid runs.
pub fn seen(s: &dyn Socket, procs: &dyn Procs) -> Result<Seen, Refused> {
    let (pid, uid) = s.cred().ok_or(Refused::NoPeer)?;
    if uid != PERSON {
        return Err(Refused::NotThePerson(uid));
    }
    let before = procs.start(pid).ok_or(Refused::Untold)?;
    let label = s.label().map_err(|_| Refused::Untold)?;
    let first = match label.as_deref().and_then(recorded) {
        Some(told) => told,
        None => procs.runs(pid),
    };
    let first = first.ok_or(Refused::Untold)?;
    if first.path != FILE_VIEW_EXE {
        return Err(Refused::NotTheFileView(first.path));
    }
    if !procs.native(pid) {
        return Err(Refused::Apart);
    }
    let argv = procs.cmdline(pid).ok_or(Refused::Untold)?;
    let now = procs.runs(pid).filter(|r| r.path == FILE_VIEW_EXE).ok_or(Refused::Changed)?;
    if procs.start(pid) != Some(before) {
        return Err(Refused::Changed);
    }
    let words: Vec<&[u8]> = argv.split(|b| *b == 0).collect();
    if words.get(1..3) != Some(&FILE_VIEW_ARGS[..]) {
        return Err(Refused::NotItsPage);
    }
    Ok(Seen { pid, first, now })
}

impl Seen {
    /// The asker's thread's step: both programs are the very file at bitscomp's path. `at` is the file system's
    /// answer for a path (device, inode), `usys::label::on_disk` in the service; it may wait for a disk.
    pub fn settle(self, at: &dyn Fn(&str) -> Option<(u64, u64)>) -> Result<u32, Refused> {
        self.first.told(at).ok_or(Refused::Untold)?;
        self.now.told(at).ok_or(Refused::Changed)?;
        Ok(self.pid)
    }
}

impl Refused {
    /// For the event line.
    pub fn why(&self) -> String {
        match self {
            Refused::NoPeer => "no peer".into(),
            Refused::NotThePerson(u) => format!("uid {u}"),
            Refused::Untold => "its program could not be told".into(),
            Refused::NotTheFileView(e) => format!("program {e}"),
            Refused::NotItsPage => "bitscomp, but not its file view".into(),
            Refused::Apart => "a namespace of its own".into(),
            Refused::Changed => "the pid changed hands or ran another program meanwhile".into(),
        }
    }
}
