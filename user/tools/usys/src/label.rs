//! The kernel's record of the program at the other end of a Unix socket (SO_PEERSEC, [`crate::peer_label`]):
//! BitsOS's label `bitsos:program:2:<program id>:<init|own>:<st_dev>:<st_ino>:<path>` (the kernel's `proc::peer`
//! writes it; the path is last and may hold any byte), read alike by every service that checks its callers.

use std::os::unix::fs::MetadataExt;

pub mod peer;

/// The desktop's program: bitscomp on the stick, beside the Mesa tree it runs with. The services that serve only
/// the desktop (init's power socket, atspid, ctxd, bitseject) name it here; bitsinstall (its own sandboxed build
/// without this crate) and the kernel (console's boot screen, proc's tree) keep their own copies.
pub const DESKTOP_EXE: &str = "/boot/BITSOS2/bin/bitscomp";

/// The assistant's program (`assist`; the kernel's local tools door keeps its own copy in `mcp::local::door`).
pub const ASSIST_EXE: &str = "/bin/assist";

/// The program id of what MCP's `run` started, and of what descends from it (kernel: `proc::MCP_PROGRAM`).
pub const MCP_PROGRAM: u32 = uapi::mc::MCP_PROGRAM;

/// What every label of BitsOS's kernel starts with (kernel: `proc::peer::LABEL` without its version).
const LABEL: &str = "bitsos:program:";
/// The one version of the label this reader reads.
const VERSION: &[u8] = b"2";

/// The file a process runs: the path the kernel names and the file behind it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runs {
    pub path: String,
    pub dev: u64,
    pub ino: u64,
}

impl Runs {
    /// The path, when it names, here, the very file the process runs. `/proc/<pid>/exe` leads to that file
    /// itself, so a program started in a mount namespace or root of its own (bwrap, chroot) that has some
    /// other file under the owner's path is not taken for the owner; neither is a removed file. `at` is the
    /// file system's answer for a path (device, inode) and may wait for a disk.
    pub fn told(self, at: impl FnOnce(&str) -> Option<(u64, u64)>) -> Option<String> {
        (at(&self.path)? == (self.dev, self.ino)).then_some(self.path)
    }
}

/// The fields of a label of this version: the program id, whether it lives where the system's programs live
/// (`init`), the file and its path (empty where the boot's view has no name for it: a file of another view).
pub struct Fields<'a> {
    pub program: u32,
    pub native: bool,
    pub dev: u64,
    pub ino: u64,
    pub path: &'a str,
}

impl Fields<'_> {
    /// The file of a program of the system's own view, by its path there; None for any other.
    pub fn runs(&self) -> Option<Runs> {
        (self.native && self.path.starts_with('/')).then(|| Runs { path: self.path.to_string(), dev: self.dev, ino: self.ino })
    }
}

/// `None`: not BitsOS's label. `Some(None)`: BitsOS's, but not one this reader reads (another version, a field
/// that is no number, a path that is not text).
pub fn fields(label: &[u8]) -> Option<Option<Fields<'_>>> {
    let rest = label.strip_prefix(LABEL.as_bytes())?;
    let read = || {
        let mut f = rest.splitn(6, |&b| b == b':');
        let (version, program, ns, dev, ino, path) = (f.next()?, f.next()?, f.next()?, f.next()?, f.next()?, f.next()?);
        if version != VERSION {
            return None;
        }
        let num = |b: &[u8]| std::str::from_utf8(b).ok()?.parse::<u64>().ok();
        let native = match ns {
            b"init" => true,
            b"own" => false,
            _ => return None,
        };
        let program = u32::try_from(num(program)?).ok()?;
        Some(Fields { program, native, dev: num(dev)?, ino: num(ino)?, path: std::str::from_utf8(path).ok()? })
    };
    Some(read())
}

/// The kernel's record in `label`. `None`: not such a label, the kernel has no record to give (the caller asks
/// `/proc`). `Some(None)`: the kernel answered, and names nobody the caller can tell: a program in a user or
/// mount namespace of its own, one without a file or whose file has no name in the boot's view, or a label of a
/// version this reader does not read. `/proc` is not asked then.
pub fn recorded(label: &[u8]) -> Option<Option<Runs>> {
    fields(label).map(|f| f.and_then(|f| f.runs()))
}

/// The program id the kernel recorded at connect (`proc::Process::program`), in a namespace of its own too.
/// `None` and `Some(None)` as [`recorded`] answers them: no label of BitsOS, or one this reader cannot read.
fn program(label: &[u8]) -> Option<Option<u32>> {
    fields(label).map(|f| f.map(|f| f.program))
}

/// Whether the peer was started by MCP's `run` or descends from such a process (A5): the id of the moment of
/// connect, which no later exit, exec or pid given out again changes. `Some(false)` also for a socket without
/// BitsOS's label (a kernel that keeps no record has no MCP `run`, as Linux); `None`: BitsOS's label, but one this
/// reader cannot read, which the caller refuses as it would a process of MCP's `run`.
pub fn mcp_run(label: Option<&[u8]>) -> Option<bool> {
    match label.and_then(program) {
        None => Some(false),
        Some(id) => id.map(|id| id == MCP_PROGRAM),
    }
}

/// The program `label` names, when that is the very file at its path (`at`, [`Runs::told`]); `None` and
/// `Some(None)` as [`recorded`] answers them.
pub fn labelled(label: &[u8], at: impl FnOnce(&str) -> Option<(u64, u64)>) -> Option<Option<String>> {
    recorded(label).map(|r| r.and_then(|r| r.told(at)))
}

/// The file at `path` in the caller's own view. Walks the path: a disk may be asked, and may hang.
pub fn on_disk(path: &str) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.dev(), m.ino()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The label as BitsOS's kernel writes it (crates/proc/src/peer.rs; its ktest `mc.local.user_record`
    /// holds the same text for a real /bin/assist started as MCP's `run` starts it).
    #[test]
    fn the_kernels_label_is_read() {
        let runs = |path: &str, dev, ino| Some(Some(Runs { path: path.into(), dev, ino }));
        assert_eq!(recorded(b"bitsos:program:2:1:init:2049:77:/bin/assist"), runs("/bin/assist", 2049, 77));
        assert_eq!(recorded(b"bitsos:program:2:0:init:2049:77:/bin/assist"), runs("/bin/assist", 2049, 77));
        // The path is last and may hold anything.
        assert_eq!(recorded(b"bitsos:program:2:0:init:5:6:/data/a:b c/x"), runs("/data/a:b c/x", 5, 6));
        // The kernel's answer, and nobody: a namespace of its own, no file, no name in the boot's view,
        // a path that is not text, numbers that are none, a version from the past or the future.
        for nobody in [
            &b"bitsos:program:2:0:own:2049:77:/bin/assist"[..],
            b"bitsos:program:2:0:init:0:0:",
            b"bitsos:program:2:0:init:2049:77:",
            b"bitsos:program:2:0:init:2049:77:bin/assist",
            b"bitsos:program:2:0:init:2049:77:/bin/\xff",
            b"bitsos:program:2:0:init:x:77:/bin/assist",
            b"bitsos:program:2:0:init:2049:-1:/bin/assist",
            b"bitsos:program:2:0:INIT:2049:77:/bin/assist",
            b"bitsos:program:2:x:init:2049:77:/bin/assist",
            b"bitsos:program:2:4294967296:init:2049:77:/bin/assist",
            b"bitsos:program:2:0:init:2049",
            b"bitsos:program:1:init:2049:77:/bin/assist",
            b"bitsos:program:3:0:init:2049:77:/bin/assist",
            b"bitsos:program:",
        ] {
            assert_eq!(recorded(nobody), Some(None), "{}", String::from_utf8_lossy(nobody));
        }
        // Not this kernel's label (another system's security label, nothing): the caller asks /proc.
        for other in [&b"unconfined"[..], b"system_u:system_r:init_t:s0", b"", b"bitsos:program", b"/bin/assist"] {
            assert_eq!(recorded(other), None, "{}", String::from_utf8_lossy(other));
            assert_eq!(program(other), None, "{}", String::from_utf8_lossy(other));
        }
    }

    #[test]
    fn a_label_names_the_file_only_when_it_is_that_file() {
        let at = |p: &str| (p == "/boot/BITSOS2/bin/bitscomp").then_some((3, 42));
        assert_eq!(labelled(b"bitsos:program:2:0:init:3:42:/boot/BITSOS2/bin/bitscomp", at), Some(Some("/boot/BITSOS2/bin/bitscomp".into())));
        assert_eq!(labelled(b"bitsos:program:2:0:init:3:43:/boot/BITSOS2/bin/bitscomp", at), Some(None), "another file under the path");
        assert_eq!(labelled(b"bitsos:program:2:0:own:3:42:/boot/BITSOS2/bin/bitscomp", at), Some(None), "a namespace of its own");
        assert_eq!(labelled(b"unconfined", at), None, "not BitsOS's: ask /proc");
    }

    /// A5: the program id of the moment of connect, in a namespace of its own and without a file too; a label
    /// that cannot be read is no answer, which the services refuse.
    #[test]
    fn the_program_id_tells_mcps_run() {
        assert_eq!(MCP_PROGRAM, 1, "the kernel's proc::MCP_PROGRAM (its ktests nw.sock.peer_label, mc.local.user_record)");
        assert_eq!(program(b"bitsos:program:2:1:init:2049:77:/bin/busybox"), Some(Some(1)));
        assert_eq!(program(b"bitsos:program:2:1:own:0:0:"), Some(Some(1)), "a namespace of its own keeps its id");
        assert_eq!(program(b"bitsos:program:2:4294967295:init:0:0:"), Some(Some(u32::MAX)));
        assert_eq!(mcp_run(Some(b"bitsos:program:2:1:init:2049:77:/bin/busybox")), Some(true));
        assert_eq!(mcp_run(Some(b"bitsos:program:2:1:own:0:0:")), Some(true));
        assert_eq!(mcp_run(Some(b"bitsos:program:2:0:init:2049:77:/bin/busybox")), Some(false));
        assert_eq!(mcp_run(Some(b"bitsos:program:2:2:init:2049:77:/bin/busybox")), Some(false), "the console's commands");
        assert_eq!(mcp_run(None), Some(false), "no record (Linux): no MCP run there");
        assert_eq!(mcp_run(Some(b"unconfined")), Some(false));
        for unread in [&b"bitsos:program:1:init:2049:77:/bin/busybox"[..], b"bitsos:program:2:x:init:0:0:", b"bitsos:program:2:1:", b"bitsos:program:"] {
            assert_eq!(mcp_run(Some(unread)), None, "{}", String::from_utf8_lossy(unread));
        }
    }
}
