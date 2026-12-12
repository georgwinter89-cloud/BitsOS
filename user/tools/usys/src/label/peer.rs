//! The other end of a Unix socket as the kernel tells it (SO_PEERCRED, SO_PEERSEC), and what `/proc` says about
//! its process: the parts the services that check their callers share (settingsd, bitseject, bitsaccess, bitspkgd,
//! init). What each service decides from them stays in its own `peer.rs`.

use super::Runs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;

/// SO_PEERCRED of a connected Unix socket: (pid, uid, gid) of the peer as the kernel recorded them at
/// connect, in the reader's namespaces (linux/net/unix/af_unix.c `init_peercred`). A later exit, exec or
/// setuid does not change them. A socket without a peer answers pid 0 and ids -1.
pub fn peer_cred(fd: usize) -> crate::SysResult<(u32, u32, u32)> {
    let mut b = [0u8; 12];
    match crate::getsockopt_bytes(fd, 1, 17, &mut b) {
        Ok(12) => {
            let at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
            Ok((at(0), at(4), at(8)))
        }
        Ok(_) => Err(crate::EINVAL),
        Err((e, _)) => Err(e),
    }
}

/// SO_PEERSEC of a connected Unix socket: the label the kernel recorded at connect for the program at the
/// other end, without its closing NUL. BitsOS names the program there (kernel: `proc::peer`). Ok(None): the
/// kernel keeps no label for this socket (ENOPROTOOPT, a Linux without a security module); every other error
/// is the caller's to refuse, never a socket without a label. The label has no fixed length: a buffer that is
/// too short is answered with the length it takes, and the call is made again with that.
pub fn peer_label(fd: usize) -> crate::SysResult<Option<Vec<u8>>> {
    let mut buf = vec![0u8; 256];
    loop {
        match crate::getsockopt_bytes(fd, 1, 31, &mut buf) {
            Ok(n) => {
                buf.truncate(n);
                if buf.last() == Some(&0) {
                    buf.pop();
                }
                return Ok(Some(buf));
            }
            // ERANGE with a longer length: once more with that much room.
            Err((crate::Errno(34), need)) if need > buf.len() => buf.resize(need, 0),
            Err((crate::ENOPROTOOPT, _)) => return Ok(None),
            Err((e, _)) => return Err(e),
        }
    }
}

/// What the kernel says about a socket's peer; tests bring their own to play a kernel that keeps the record.
pub trait Socket {
    /// `SO_PEERCRED`: (pid, uid) as recorded at connect; None when the socket has no peer.
    fn cred(&self) -> Option<(u32, u32)>;
    /// `SO_PEERSEC`: the label recorded at connect ([`super::recorded`]), as [`peer_label`] answers it: Ok(None)
    /// when the kernel keeps none, Err when it could not be asked.
    fn label(&self) -> crate::SysResult<Option<Vec<u8>>>;
}

impl Socket for UnixStream {
    fn cred(&self) -> Option<(u32, u32)> {
        let fd = usize::try_from(self.as_raw_fd()).ok()?;
        // No peer: pid 0 and ids -1 (linux/net/core/sock.c `cred_to_ucred`).
        crate::peer_cred(fd).ok().filter(|&(pid, uid, _)| pid != 0 && pid <= i32::MAX as u32 && uid != u32::MAX).map(|(pid, uid, _)| (pid, uid))
    }
    fn label(&self) -> crate::SysResult<Option<Vec<u8>>> {
        peer_label(usize::try_from(self.as_raw_fd()).map_err(|_| crate::EBADF)?)
    }
}

/// The kernel's answers about a peer, asked once and kept: a service that judges both the program id and the
/// program reads one label, not two that could differ.
pub struct Asked {
    cred: Option<(u32, u32)>,
    label: crate::SysResult<Option<Vec<u8>>>,
}

impl Asked {
    pub fn of(s: &dyn Socket) -> Asked {
        Asked { cred: s.cred(), label: s.label() }
    }

    /// Whether MCP's `run` started the peer ([`super::mcp_run`]); None also when the label could not be asked,
    /// which the caller refuses as it would such a process.
    pub fn mcp_run(&self) -> Option<bool> {
        match &self.label {
            Ok(l) => super::mcp_run(l.as_deref()),
            Err(_) => None,
        }
    }
}

impl Socket for Asked {
    fn cred(&self) -> Option<(u32, u32)> {
        self.cred
    }
    fn label(&self) -> crate::SysResult<Option<Vec<u8>>> {
        self.label.clone()
    }
}

/// Field 22 of `/proc/<pid>/stat`: when the process started, in clock ticks since boot. A pid is only the same
/// process while this stays (a number given out again after an exit starts later).
pub fn start(pid: u32) -> Option<u64> {
    let t = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name (field 2) may hold spaces and brackets; the fields after its last `)` cannot.
    t.rsplit_once(')')?.1.split_ascii_whitespace().nth(19)?.parse().ok()
}

/// `/proc/<pid>/exe`: the path and the file behind it. `stat` through the magic link reaches the file the process
/// holds open, without a walk over its path.
pub fn runs(pid: u32) -> Option<Runs> {
    let link = format!("/proc/{pid}/exe");
    let file = std::fs::metadata(&link).ok()?;
    let path = std::fs::read_link(&link).ok()?.into_os_string().into_string().ok()?;
    Some(Runs { path, dev: file.dev(), ino: file.ino() })
}

/// Whether `pid` lives in the caller's own namespaces of every kind in `kinds` (`"user"`, `"mnt"`):
/// `/proc/<pid>/ns/<kind>` names a namespace as `kind:[number]`, the same text is the same namespace. False also
/// when the kernel does not say (the process is gone, or its links are not the caller's to read).
pub fn same_namespaces(pid: u32, kinds: &[&str]) -> bool {
    let named = |who: &str, kind: &str| std::fs::read_link(format!("/proc/{who}/ns/{kind}")).ok();
    kinds.iter().all(|kind| {
        let theirs = named(&pid.to_string(), kind);
        theirs.is_some() && theirs == named("self", kind)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared /proc reads tell this process's program, start and namespaces, and a pid that is gone gives nothing.
    #[test]
    fn this_process_as_proc_tells_it() {
        let me = std::process::id();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(runs(me).map(|r| r.path).as_deref(), exe.to_str());
        assert!(start(me).is_some_and(|t| t > 0) && start(me) == start(me));
        assert!(same_namespaces(me, &["user", "mnt"]));
        assert_eq!((start(u32::MAX), runs(u32::MAX), same_namespaces(u32::MAX, &["mnt"])), (None, None, false));
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(a.cred(), Some((me, crate::geteuid().unwrap() as u32)));
        let asked = Asked::of(&a);
        assert_eq!((asked.cred(), asked.label()), (a.cred(), a.label()), "kept as the kernel answered");
    }

    /// A label the kernel could not give (an error other than ENOPROTOOPT) is no answer about MCP's `run`, which
    /// the services refuse; a kernel that keeps no label has no MCP `run` (Linux).
    #[test]
    fn a_label_that_could_not_be_asked_tells_nothing() {
        struct Failing(crate::SysResult<Option<Vec<u8>>>);
        impl Socket for Failing {
            fn cred(&self) -> Option<(u32, u32)> {
                Some((40, 0))
            }
            fn label(&self) -> crate::SysResult<Option<Vec<u8>>> {
                self.0.clone()
            }
        }
        assert_eq!(Asked::of(&Failing(Err(crate::EINVAL))).mcp_run(), None);
        assert_eq!(Asked::of(&Failing(Ok(None))).mcp_run(), Some(false));
        assert_eq!(Asked::of(&Failing(Ok(Some(b"bitsos:program:2:1:own:0:0:".to_vec())))).mcp_run(), Some(true));
    }
}
