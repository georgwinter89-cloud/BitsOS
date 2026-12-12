//! Way A of cleanup-survey.md 39 (Georg 25.11.2026): a folder the restore put in place but could not make safe
//! (its new names not synced to the disk, or a parent it made without the snapshot's owner and mode) does not
//! stop the restore, which runs to its end so nothing is left half done; the answer says "finished with problems"
//! and names each such folder instead of success.

use usys::Errno;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lack {
    /// The folder's fsync failed: its new names may not survive a power cut.
    NotSynced,
    /// A parent the restore made: its owner and mode are not the snapshot's (it may stay root's, 0700).
    OwnerMode,
}

impl Lack {
    /// The answer's key (MCP, the desktop's socket).
    pub fn code(self) -> &'static str {
        match self {
            Lack::NotSynced => "not_synced",
            Lack::OwnerMode => "owner_mode",
        }
    }

    fn words(self) -> &'static str {
        match self {
            Lack::NotSynced => "not written safely (fsync failed)",
            Lack::OwnerMode => "owner and mode not set as in the snapshot",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The folder's place once restored.
    pub path: String,
    pub lack: Lack,
    /// The error, as the system gave it.
    pub why: String,
}

impl Problem {
    pub fn errno(path: &std::path::Path, lack: Lack, e: Errno) -> Problem {
        Problem { path: path.display().to_string(), lack, why: format!("errno {}", e.0) }
    }

    pub fn line(&self) -> String {
        format!("{}: {} ({})", self.path, self.lack.words(), self.why)
    }
}

/// The head line of a restore that finished with problems.
pub fn head(p: &[Problem]) -> String {
    format!("finished with problems: {} folder(s) not safe", p.len())
}

/// The answer's lines for `p` (none when there is none): a head line, then one per folder.
pub fn lines(p: &[Problem]) -> Vec<String> {
    if p.is_empty() {
        return Vec::new();
    }
    let mut v = vec![head(p)];
    v.extend(p.iter().map(|x| format!("  {}", x.line())));
    v
}

/// `p` in one line (none when there is none): the head, then every folder.
pub fn summary(p: &[Problem]) -> Option<String> {
    (!p.is_empty()).then(|| format!("{}: {}", head(p), p.iter().map(Problem::line).collect::<Vec<_>>().join(", ")))
}

/// The CLI's exit status after a restore that ran to its end: a script must not read "finished with problems"
/// as success.
pub fn exit_code(p: &[Problem]) -> i32 {
    if p.is_empty() { 0 } else { 1 }
}

/// The folder steps whose failure leaves a restored folder unsafe but the restore whole: the system's calls in
/// every restore ([`SYSTEM`]); the tests hand in failing ones, as a disk or a file system can fail them.
#[derive(Clone, Copy)]
pub(crate) struct DirOps {
    pub sync: fn(usize) -> usys::SysResult,
    pub owner: fn(usize, u32, u32) -> usys::SysResult,
    pub mode: fn(usize, usize) -> usys::SysResult,
}

pub(crate) const SYSTEM: DirOps = DirOps { sync: usys::fsync, owner: usys::fchown, mode: usys::fchmod };
