//! Following symlinks inside a package's tree the way its view will see them: the package root is `/` there, so an
//! absolute link target counts from the root, and nothing may lead out of it. Never `canonicalize`, which would
//! follow an absolute link on BitsOS's own `/` (Discord's `usr/bin/discord -> /usr/share/discord/discord`).

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Linux gives up after 40 links in one lookup (ELOOP, linux-7.3.1 include/linux/namei.h MAXSYMLINKS).
pub const MAX_LINKS: usize = 40;

/// The links bitsrun's view makes at its root (PK-3, D8), name and target in the tree. bitsrun's plan makes them
/// from this list, and the walk below follows them, so a package's check and its view agree.
pub const VIEW_LINKS: [(&str, &str); 4] = [("bin", "usr/bin"), ("sbin", "usr/bin"), ("lib", "usr/lib"), ("lib64", "usr/lib")];
/// The multilib tree's link (Arch's lib32-*), made only when the tree's usr/lib32 is a folder (not a link).
pub const VIEW_LIB32: (&str, &str) = ("lib32", "usr/lib32");
/// The tree's top-level folders the view shows at their place besides usr and etc, read-only.
pub const VIEW_TOP_RO: [&str; 2] = ["opt", "srv"];

/// Why a path of a package's tree names nothing in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Some part of the path (or of a link's target) is not there.
    Missing,
    /// More than [`MAX_LINKS`] links: a loop, or a chain the kernel refuses too.
    Loop,
    /// A link whose target climbs above the package root; the target as written.
    Leaves(String),
    /// A part of the path could not be read (not "not there"): the error.
    Unreadable(String),
}

impl Refused {
    /// The note's words for `prog`.
    pub fn why(&self, prog: &str) -> String {
        match self {
            Refused::Missing => format!("{prog} is not in the package"),
            Refused::Loop => format!("{prog} is a link loop (more than {MAX_LINKS} links)"),
            Refused::Leaves(t) => format!("{prog} links out of the package (to {t})"),
            Refused::Unreadable(e) => format!("{prog} cannot be read in the package: {e}"),
        }
    }
}

/// `path` (absolute or relative, both from the package root) with every symlink on the way followed inside `root`.
/// The result lies under `root` and is no symlink itself.
pub fn resolve(root: &Path, path: &str) -> Result<PathBuf, Refused> {
    let mut todo: VecDeque<OsString> = parts(OsStr::new(path));
    // The names walked so far, each with whether it is a folder (`.` and `..` after a file are ENOTDIR in Linux).
    let mut done: Vec<(OsString, bool)> = Vec::new();
    let mut links = 0;
    // The last link target read: the one that climbed, when the path itself has no `..`.
    let mut last = path.to_string();
    while let Some(c) = todo.pop_front() {
        if c == "." || c == ".." {
            if done.last().is_some_and(|(_, dir)| !dir) {
                return Err(Refused::Missing);
            }
            if c == ".." && done.pop().is_none() {
                return Err(Refused::Leaves(last));
            }
            continue;
        }
        // At the view's root only its own links and the folders it shows are there.
        let target = match done.is_empty().then(|| view_link(root, &c)).transpose()?.flatten() {
            Some(t) => PathBuf::from(t),
            None => {
                let here: PathBuf = root.iter().chain(done.iter().map(|(s, _)| s.as_os_str())).chain([c.as_os_str()]).collect();
                let meta = std::fs::symlink_metadata(&here).map_err(io)?;
                if !meta.file_type().is_symlink() {
                    done.push((c, meta.is_dir()));
                    continue;
                }
                std::fs::read_link(&here).map_err(io)?
            }
        };
        links += 1;
        if links > MAX_LINKS {
            return Err(Refused::Loop);
        }
        if target.is_absolute() {
            done.clear();
        }
        last = target.to_string_lossy().into_owned();
        for p in parts(target.as_os_str()).into_iter().rev() {
            todo.push_front(p);
        }
    }
    Ok(root.iter().chain(done.iter().map(|(s, _)| s.as_os_str())).collect())
}

/// What the name `name` at the view's root is: one of the view's own links (its target in the tree), a folder of
/// the tree the view shows (None), or nothing there (`Missing`: the tree's own bin/, lib32/ or any other top-level
/// name the view leaves out).
pub(crate) fn view_link(root: &Path, name: &OsStr) -> Result<Option<&'static str>, Refused> {
    if let Some((_, t)) = VIEW_LINKS.iter().find(|(l, _)| name == *l) {
        return Ok(Some(t));
    }
    if name == VIEW_LIB32.0 {
        return match std::fs::symlink_metadata(root.join(VIEW_LIB32.1)) {
            Ok(m) if m.is_dir() => Ok(Some(VIEW_LIB32.1)),
            Ok(_) => Err(Refused::Missing),
            Err(e) => Err(io(e)),
        };
    }
    if name == "usr" || name == "etc" || VIEW_TOP_RO.iter().any(|d| name == *d) { Ok(None) } else { Err(Refused::Missing) }
}

/// Not there (also: a file where a folder should be) is `Missing`; anything else is said.
fn io(e: std::io::Error) -> Refused {
    match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => Refused::Missing,
        _ => Refused::Unreadable(e.to_string()),
    }
}

/// The path's names in order, split at `/` as Linux's walk does: `.` and `..` kept as names (they need a folder
/// before them), empty ones dropped. `Path::components` would drop an inner `.` and with it the check.
fn parts(p: &OsStr) -> VecDeque<OsString> {
    p.as_bytes().split(|b| *b == b'/').filter(|n| !n.is_empty()).map(|n| OsStr::from_bytes(n).to_os_string()).collect()
}
