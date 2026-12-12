//! Who may change (plan 1.10): root (its own `bitspkg` command line could do the same) and bitscomp as uid 1000
//! while it holds fb0's compositor grant, as the kernel names it (`/proc/bitsos/compositor`): MC-9a's check of
//! install.sock's confirmer, `bitsinstall::judge_peer`, reused. Everyone else reads. Claude's changing tools come
//! through the kernel's installer gate instead (`mcp`), never through this socket: a process MCP's `run` started
//! (root too) only reads.
//!
//! Who the peer is comes from the kernel's record of `connect` (A5, A11), read once when the client's thread
//! starts: SO_PEERCRED's pid and uid, and BitsOS's label with the program id (`usys::label::mcp_run`) and the
//! program, checked against the file at its path (settingsd's two steps, `settingsd::peer`). A process that
//! sends its request and exits, or execs another program, or leaves its pid to another, changes none of it. A
//! label this bitspkgd cannot read only reads. A kernel without the record (Linux, the host tests) is asked
//! through `/proc/<pid>/exe`, and has no MCP `run`. Whether bitscomp holds the grant is asked per changing
//! request: the grant may go while the connection stays.

use settingsd::peer::{Procs, Socket};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub enum Right {
    /// May change; who it is (for the report and the events).
    Change(String),
    /// Reads only; why it may not change (German, for the refusal).
    Read(String),
}

impl Right {
    pub fn may_change(&self) -> bool {
        matches!(self, Right::Change(_))
    }
    pub fn who(&self) -> &str {
        match self {
            Right::Change(w) | Right::Read(w) => w,
        }
    }
}

/// The peer of a connection as the kernel recorded it at `connect`.
#[derive(Clone, Debug, PartialEq)]
pub struct Caller {
    /// For the words only: by the time anyone reads it the number may be someone else's.
    pub pid: u32,
    /// None: the socket names no peer.
    pub uid: Option<u32>,
    /// The program, when it is the very file at its path (None: not told).
    pub exe: Option<String>,
    /// Whether MCP's `run` started it (`usys::label::mcp_run`; None: a label that cannot be read).
    pub mcp_run: Option<bool>,
}

/// The peer of `s`: the label and credentials of the moment of connect, asked once; `procs` only for a kernel
/// without the label, `at` the file at a path (`usys::label::on_disk`: may wait for a disk, so on the client's
/// thread).
pub fn of(s: &dyn Socket, procs: &dyn Procs, at: impl FnOnce(&str) -> Option<(u64, u64)>) -> Caller {
    let asked = usys::label::peer::Asked::of(s);
    let p = settingsd::peer::seen_by(&asked, procs).settle_by(at);
    Caller { pid: p.pid, uid: p.uid, exe: p.exe, mcp_run: asked.mcp_run() }
}

/// The decision for a peer and the kernel's holder file (None: this kernel has none).
pub fn judge(c: &Caller, holder: Option<&str>) -> Right {
    let pid = c.pid;
    let Some(uid) = c.uid else {
        return Right::Read(String::from("kein Gegenüber (SO_PEERCRED); nur lesen"));
    };
    match c.mcp_run {
        Some(false) => {}
        Some(true) => return Right::Read(format!("pid {pid} (uid {uid}) wurde über MCP gestartet; Änderungen nur über den Installer mit Bestätigung am Gerät")),
        None => return Right::Read(format!("pid {pid} (uid {uid}): die Kennung des Programms ist nicht lesbar; nur lesen")),
    }
    if uid == 0 {
        return Right::Change(format!("root (pid {pid})"));
    }
    if !bitsinstall::CONFIRMER_UIDS.contains(&uid) {
        return Right::Read(format!("pid {pid} (uid {uid}) darf nur lesen"));
    }
    let Some(exe) = c.exe.as_deref() else {
        return Right::Read(format!("pid {pid} (uid {uid}): Programm nicht feststellbar; nur lesen"));
    };
    match bitsinstall::judge_peer(&bitsinstall::CONFIRMERS, pid, uid, Path::new(exe), holder) {
        Ok(who) => Right::Change(who),
        Err(why) => Right::Read(format!("nur der Compositor mit der Bildschirm-Freigabe darf Programme ändern ({why})")),
    }
}

/// The right of `c` now: the holder file read for this request.
pub fn right(c: &Caller) -> Right {
    match std::fs::read_to_string(bitsinstall::COMPOSITOR_HOLDER) {
        Ok(t) => judge(c, Some(&t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => judge(c, None),
        Err(e) => Right::Read(format!("{}: {e}; nur lesen", bitsinstall::COMPOSITOR_HOLDER)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMP: &str = "/boot/BITSOS2/bin/bitscomp";

    fn caller(pid: u32, uid: u32, exe: Option<&str>, mcp_run: Option<bool>) -> Caller {
        Caller { pid, uid: Some(uid), exe: exe.map(String::from), mcp_run }
    }

    #[test]
    fn root_and_the_grant_holder_change_others_read() {
        assert!(judge(&caller(7, 0, None, Some(false)), None).may_change());
        assert!(judge(&caller(412, 1000, Some(COMP), Some(false)), Some("holder=412\n")).may_change());
        assert!(judge(&caller(412, 1000, Some(COMP), Some(false)), None).may_change(), "a kernel without the file: uid and program decide");
        for (pid, uid, exe, holder) in [
            (413, 1000, Some(COMP), Some("holder=412\n")),
            (412, 1000, Some(COMP), Some("holder=none\n")),
            (412, 1000, Some("/bin/bitspkgd"), Some("holder=412\n")),
            (412, 1000, None, Some("holder=412\n")),
            (412, 1001, Some(COMP), Some("holder=412\n")),
            (412, 1000, Some(COMP), Some("holder=x\n")),
        ] {
            let r = judge(&caller(pid, uid, exe, Some(false)), holder);
            assert!(!r.may_change(), "{pid} {uid} {exe:?} {holder:?}: {r:?}");
        }
        assert!(!judge(&Caller { pid: 0, uid: None, exe: None, mcp_run: Some(false) }, None).may_change(), "no peer");
    }

    /// The kernel as a test plays it: SO_PEERCRED and SO_PEERSEC of the moment of connect (Err: SO_PEERSEC failed).
    struct Sock(Option<(u32, u32)>, Result<Option<&'static [u8]>, usys::Errno>);

    impl Socket for Sock {
        fn cred(&self) -> Option<(u32, u32)> {
            self.0
        }
        fn label(&self) -> usys::SysResult<Option<Vec<u8>>> {
            self.1.map(|l| l.map(<[u8]>::to_vec))
        }
    }

    /// `/proc` of a pid that is gone by the time anyone looks (it sent its request and exited).
    struct Gone;

    impl Procs for Gone {
        fn start(&self, _: u32) -> Option<u64> {
            None
        }
        fn runs(&self, _: u32) -> Option<settingsd::peer::Runs> {
            None
        }
        fn native(&self, _: u32) -> bool {
            false
        }
    }

    fn at(path: &str) -> Option<(u64, u64)> {
        (path == COMP || path == "/bin/busybox").then_some((3, 42))
    }

    /// A5 with the real rights: a process of MCP's `run` only reads, root too, and whatever its pid does after
    /// connect (here: gone, `/proc` knows nothing of it); the label's id of the moment of connect decides. A label
    /// that cannot be read only reads. BitsOS's own root and the desktop holding the grant still change.
    #[test]
    fn a_process_of_mcps_run_only_reads_root_too() {
        let mcp_root = of(&Sock(Some((7, 0)), Ok(Some(b"bitsos:program:2:1:init:3:42:/bin/busybox"))), &Gone, at);
        assert_eq!(mcp_root.mcp_run, Some(true));
        let r = judge(&mcp_root, None);
        assert!(!r.may_change() && r.who().contains("MCP"), "{r:?}");
        let mcp_desktop = of(&Sock(Some((412, 1000)), Ok(Some(b"bitsos:program:2:1:init:3:42:/boot/BITSOS2/bin/bitscomp"))), &Gone, at);
        assert!(!judge(&mcp_desktop, Some("holder=412\n")).may_change(), "even the holder's pid");
        let unread = of(&Sock(Some((7, 0)), Ok(Some(b"bitsos:program:1:init:3:42:/bin/busybox"))), &Gone, at);
        assert!(!judge(&unread, None).may_change(), "a label of another version");
        let root = of(&Sock(Some((8, 0)), Ok(Some(b"bitsos:program:2:0:init:3:42:/bin/busybox"))), &Gone, at);
        assert!(judge(&root, None).may_change(), "root not started by MCP still changes");
        let desktop = of(&Sock(Some((412, 1000)), Ok(Some(b"bitsos:program:2:0:init:3:42:/boot/BITSOS2/bin/bitscomp"))), &Gone, at);
        assert_eq!(desktop.exe.as_deref(), Some(COMP), "the program from the record, not from /proc");
        assert!(judge(&desktop, Some("holder=412\n")).may_change());
        let boxed = of(&Sock(Some((412, 1000)), Ok(Some(b"bitsos:program:2:0:own:3:42:/boot/BITSOS2/bin/bitscomp"))), &Gone, at);
        assert!(!judge(&boxed, Some("holder=412\n")).may_change(), "the desktop's file in a namespace of its own");
        let linux = of(&Sock(Some((9, 0)), Ok(None)), &Gone, at);
        assert!(linux.mcp_run == Some(false) && judge(&linux, None).may_change(), "Linux: no label, no MCP run");
        // SO_PEERSEC failed (not ENOPROTOOPT): root only reads, never judged by `/proc` in the label's place.
        let unasked = of(&Sock(Some((10, 0)), Err(usys::EINVAL)), &Gone, at);
        let r = judge(&unasked, None);
        assert!(unasked.mcp_run.is_none() && !r.may_change() && r.who().contains("nicht lesbar"), "{r:?}");
    }
}
