//! File system steps with the order a cut can survive: write, fsync, then rename into place; folders synced
//! after names change in them. Runs the same on CachyOS and on V2 (renameat2 through usys).

use crate::cut::step;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// A package file that is a symlink is refused, a FIFO never blocks the open, a tty never becomes ours.
const OPEN_SAFE: i32 = usys::beneath::O_PLAIN as i32;
const RENAME_NOREPLACE: usize = 1;
const RENAME_EXCHANGE: usize = 2;
const AT_FDCWD: isize = -100;
const CHUNK: usize = 256 << 10;

pub fn s(p: &Path) -> Result<&str, String> {
    p.to_str().ok_or_else(|| format!("{}: path is not UTF-8", p.display()))
}

pub fn err(p: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", p.display())
}

/// Copies `src` (never through a final symlink) to the new file `dst` with `mode`, hashing on the way; the copy
/// is on disk when this returns.
pub fn copy_hashed(src: &Path, dst: &Path, mode: u32) -> Result<(String, u64), String> {
    copy_from(&mut open_regular(src)?, src, dst, mode)
}

/// Copies what `i` gives (`src` names it in errors) to the new file `dst` with `mode`, hashing on the way.
pub fn copy_from(i: &mut dyn Read, src: &Path, dst: &Path, mode: u32) -> Result<(String, u64), String> {
    let mut o = OpenOptions::new().write(true).create_new(true).mode(mode).open(dst).map_err(|e| err(dst, e))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut size = 0u64;
    loop {
        let n = i.read(&mut buf).map_err(|e| err(src, e))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        let half = n / 2;
        o.write_all(&buf[..half]).map_err(|e| err(dst, e))?;
        if size == 0 {
            step("file half written");
        }
        o.write_all(&buf[half..n]).map_err(|e| err(dst, e))?;
        size += n as u64;
    }
    o.sync_all().map_err(|e| err(dst, e))?;
    // The mode given to open is cut by the umask; package files get exactly theirs.
    fs::set_permissions(dst, fs::Permissions::from_mode(mode)).map_err(|e| err(dst, e))?;
    Ok((crate::names::hex(&h.finalize()), size))
}

/// Opens `p` for reading only if it is a regular file: never through a final symlink, never blocking on a FIFO,
/// never taking a tty; the type is checked on the open file (fstat), so a swap after a check cannot slip through.
pub fn open_regular(p: &Path) -> Result<File, String> {
    let f = OpenOptions::new().read(true).custom_flags(OPEN_SAFE).open(p).map_err(|e| err(p, e))?;
    if !f.metadata().map_err(|e| err(p, e))?.is_file() {
        return Err(err(p, "not a regular file (device, pipe and socket files cannot be packaged)"));
    }
    Ok(f)
}

/// All of `r`, at most `max` bytes (`p` names it in messages): one byte more is read to tell, and then the whole
/// is refused, so a writer that keeps going never makes the reader take more.
pub fn read_bounded(r: impl Read, max: u64, p: &Path) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    r.take(max.saturating_add(1)).read_to_end(&mut v).map_err(|e| err(p, e))?;
    if v.len() as u64 > max {
        return Err(err(p, format!("größer als {max} Bytes")));
    }
    Ok(v)
}

/// SHA-256 and size of a file (never through a final symlink).
pub fn hash_file(p: &Path) -> Result<(String, u64), String> {
    let mut i = open_regular(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut size = 0u64;
    loop {
        let n = i.read(&mut buf).map_err(|e| err(p, e))?;
        if n == 0 {
            return Ok((crate::names::hex(&h.finalize()), size));
        }
        h.update(&buf[..n]);
        size += n as u64;
    }
}

/// `<p>.new` (appended, so `a.x` and `a.y` never share one temporary name; `Store::recover` removes them).
pub fn tmp_name(p: &Path) -> std::path::PathBuf {
    let mut n = p.file_name().unwrap_or_default().to_os_string();
    n.push(".new");
    p.with_file_name(n)
}

/// A failed step bitspkg goes on after, as one event line: `name`, the path and the reason.
pub fn io_event(name: &str, p: &Path, why: &dyn std::fmt::Display) {
    crate::repo::refresh::event(name, &[("path", &p.display().to_string()), ("reason", &why.to_string())]);
}

/// File bytes below `top` (itself when it is a file), never following a link and never entering another file
/// system: the first folder on one (a mount below `top`) is `Below::Mount`. A removal that counts what it frees
/// reads first, and rename(2) moves a folder with a mount somewhere below it (only a mount point itself is EBUSY,
/// linux-7.3.1/fs/namei.c:6175 vfs_rename), so the mount has to be found here.
pub fn tree_bytes(top: &Path) -> Result<u64, Below> {
    let dev = fs::symlink_metadata(top).map_err(|e| Below::Unreadable(err(top, e)))?.dev();
    let mut sum = 0u64;
    let mut stack = vec![top.to_path_buf()];
    while let Some(p) = stack.pop() {
        let md = fs::symlink_metadata(&p).map_err(|e| Below::Unreadable(err(&p, e)))?;
        if !md.is_dir() {
            sum = sum.saturating_add(md.len());
            continue;
        }
        if md.dev() != dev {
            return Err(Below::Mount(p));
        }
        for e in fs::read_dir(&p).map_err(|e| Below::Unreadable(err(&p, e)))? {
            stack.push(e.map_err(|x| Below::Unreadable(err(&p, x)))?.path());
        }
    }
    Ok(sum)
}

/// Why `tree_bytes` gave no sum.
#[derive(Debug)]
pub enum Below {
    /// A folder on another file system (mounted below the top): not entered.
    Mount(PathBuf),
    Unreadable(String),
}

impl std::fmt::Display for Below {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Below::Mount(p) => write!(f, "{}: another file system is mounted here; not entered", p.display()),
            Below::Unreadable(e) => f.write_str(e),
        }
    }
}

/// Removes the leftover `p` of a step that died (a `.new`); one that is not there is no work. One that cannot go
/// is the error (the create after it would fail on it anyway).
pub fn remove_stale(p: &Path) -> Result<(), String> {
    match fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(p, e)),
        _ => Ok(()),
    }
}

/// Removes a file a step is done with (a temporary, a refused download): not there is no work; one that cannot
/// go is an event (`what`), and the step's own answer stands.
pub fn drop_file(p: &Path, what: &str) {
    if let Err(e) = fs::remove_file(p)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        io_event(what, p, &e);
    }
}

/// `drop_file` for a folder tree (`remove_tree`, which already takes "not there" as done).
pub fn drop_tree(p: &Path, what: &str) {
    if let Err(e) = remove_tree(p) {
        io_event(what, p, &e);
    }
}

/// The entries of a listing; one the kernel could not give (the listing breaks off there) is an event (`what`)
/// and is skipped, as `flatten` skipped it before.
pub fn entries<'a>(rd: fs::ReadDir, dir: &'a Path, what: &'a str) -> impl Iterator<Item = fs::DirEntry> + 'a {
    rd.filter_map(move |e| e.map_err(|e| io_event(what, dir, &e)).ok())
}

/// A small state file bitspkg itself keeps (at most `max` bytes read): not there is `None` (nothing recorded yet);
/// another failed read is an event (`what`) and counts as nothing recorded too.
pub fn state_text(p: &Path, max: usize, what: &str) -> Option<String> {
    match fs::read(p) {
        Ok(b) => Some(String::from_utf8_lossy(&b[..b.len().min(max)]).into_owned()),
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                io_event(what, p, &e);
            }
            None
        }
    }
}

/// `symlink_metadata` where only "not there" (NotFound) is `None`; every other failure is the error.
pub fn try_look(p: &Path) -> std::io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// [`try_look`] for a look whose failure changes nothing that is decided: NotFound is `None` without a word;
/// another failure is an event (`what`) and counts as not there too.
pub fn look(p: &Path, what: &str) -> Option<fs::Metadata> {
    try_look(p).unwrap_or_else(|e| {
        io_event(what, p, &e);
        None
    })
}

/// Writes a small file atomically: `<p>.new`, fsync, rename over `p`, sync the folder.
pub fn write_atomic(p: &Path, data: &[u8], mode: u32) -> Result<(), String> {
    let tmp = tmp_name(p);
    remove_stale(&tmp)?;
    let mut f = OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp).map_err(|e| err(&tmp, e))?;
    f.write_all(data).map_err(|e| err(&tmp, e))?;
    f.sync_all().map_err(|e| err(&tmp, e))?;
    drop(f);
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)).map_err(|e| err(&tmp, e))?;
    step("rename file into place");
    fs::rename(&tmp, p).map_err(|e| err(p, e))?;
    sync_parent(p)
}

/// Points the symlink `at` to `target` atomically: a new link `<at>.new`, renamed over `at`.
pub fn set_link(at: &Path, target: &str) -> Result<(), String> {
    let tmp = tmp_name(at);
    remove_stale(&tmp)?;
    std::os::unix::fs::symlink(target, &tmp).map_err(|e| err(&tmp, e))?;
    step("switch link");
    fs::rename(&tmp, at).map_err(|e| err(at, e))?;
    sync_parent(at)
}

/// The target of the link `at`; `None` when there is none (not there, not a link: EINVAL) or it is no text. A
/// link that cannot be read otherwise is the error.
pub fn link_target(at: &Path) -> std::io::Result<Option<String>> {
    match fs::read_link(at) {
        Ok(t) => Ok(t.to_str().map(str::to_string)),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidInput) => Ok(None),
        Err(e) => Err(e),
    }
}

/// [`link_target`] where a link that cannot be read is an event and counts as none.
pub fn read_link(at: &Path) -> Option<String> {
    link_target(at).unwrap_or_else(|e| {
        io_event("link.unreadable", at, &e);
        None
    })
}

/// Swaps two names in one step (renameat2 RENAME_EXCHANGE, Linux 3.15; tmpfs and ext4 on V2, FS-1).
pub fn exchange(a: &Path, b: &Path) -> Result<(), String> {
    step("exchange links");
    usys::renameat2(AT_FDCWD, s(a)?, AT_FDCWD, s(b)?, RENAME_EXCHANGE).map(|_| ()).map_err(|e| err(a, e))?;
    sync_parent(a)
}

/// Moves a sealed version folder elsewhere: moving a folder to another parent needs write access to the folder
/// itself (its `..` changes; linux-7.3.1/fs/namei.c:6119 vfs_rename), so it is opened up first.
pub fn move_dir(a: &Path, b: &Path) -> Result<(), String> {
    fs::set_permissions(a, fs::Permissions::from_mode(0o755)).map_err(|e| err(a, e))?;
    rename(a, b)
}

pub fn rename(a: &Path, b: &Path) -> Result<(), String> {
    step("rename");
    fs::rename(a, b).map_err(|e| err(b, e))?;
    sync_parent(b)
}

/// Moves `a` to `b` unless a `b` is there (renameat2 RENAME_NOREPLACE, Linux 3.15): a name made meanwhile is kept.
pub fn rename_noreplace(a: &Path, b: &Path) -> Result<(), String> {
    step("rename");
    usys::renameat2(AT_FDCWD, s(a)?, AT_FDCWD, s(b)?, RENAME_NOREPLACE).map(|_| ()).map_err(|e| err(b, e))?;
    sync_parent(b)
}

/// fsync of a folder makes its new names durable (ext4). A file system that cannot sync a folder (EINVAL,
/// ENOSYS, EOPNOTSUPP: linux-7.3.1/fs/sync.c:178 vfs_fsync_range without ->fsync) loses nothing by it; that is logged
/// once per run instead of failing work that is already done.
pub fn sync_dir(p: &Path) -> Result<(), String> {
    match File::open(p).and_then(|f| f.sync_all()) {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.raw_os_error(), Some(22 | 38 | 95)) => {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| eprintln!("bitspkg: event=fallback.no_dir_sync path={} reason=\"{e}\"", p.display()));
            Ok(())
        }
        Err(e) => Err(err(p, e)),
    }
}

pub fn sync_parent(p: &Path) -> Result<(), String> {
    match p.parent() {
        Some(d) => sync_dir(d),
        None => Ok(()),
    }
}

/// A new folder (its name made durable in the parent); an existing folder is fine.
pub fn mkdir(p: &Path, mode: u32) -> Result<(), String> {
    match fs::create_dir(p) {
        Ok(()) => {
            fs::set_permissions(p, fs::Permissions::from_mode(mode)).map_err(|e| err(p, e))?;
            sync_parent(p)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && p.is_dir() => Ok(()),
        Err(e) => Err(err(p, e)),
    }
}

/// Deletes a tree whose folders may be read-only (installed versions are 0555), never following a symlink and
/// never entering another file system (`rm --one-file-system`): a folder mounted below `p` stops the removal
/// there, so a mount that came along with a renamed folder loses nothing.
pub fn remove_tree(p: &Path) -> Result<(), String> {
    match fs::symlink_metadata(p) {
        Ok(m) => remove_below(p, &m, m.dev()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(p, e)),
    }
}

fn remove_below(p: &Path, md: &fs::Metadata, dev: u64) -> Result<(), String> {
    if md.is_dir() {
        if md.dev() != dev {
            return Err(format!("{}: another file system is mounted here; not entered, nothing of it removed", p.display()));
        }
        // Only a sealed folder needs opening; chmod is the owner's (or CAP_FOWNER's, linux-7.3.1/fs/attr.c:205
        // setattr_prepare): a folder the program made is left as it is, and a refusal shows up below.
        if md.mode() & 0o700 != 0o700 {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o700));
        }
        for e in fs::read_dir(p).map_err(|e| gone_err(p, e))? {
            let c = e.map_err(|e| err(p, e))?.path();
            match fs::symlink_metadata(&c) {
                Ok(m) => remove_below(&c, &m, dev)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(err(&c, e)),
            }
        }
        step("remove folder");
        fs::remove_dir(p).map_err(|e| gone_err(p, e))
    } else {
        step("remove file");
        fs::remove_file(p).map_err(|e| gone_err(p, e))
    }
}

/// A removal that failed, said plainly: a mount point or a running program (EBUSY), or not ours (EPERM/EACCES).
fn gone_err(p: &Path, e: std::io::Error) -> String {
    let why = match e.raw_os_error() {
        Some(16) => " (still in use: a mount point or a running program)",
        Some(1 | 13) => " (not bitspkg's to remove: another user's file, or a folder closed to this user)",
        _ => "",
    };
    format!("{}{why}", err(p, e))
}

/// Folders read-only from the leaves up (`chmod -R a-w` for folders; files already have their mode).
pub fn seal_dirs(p: &Path) -> Result<(), String> {
    for e in fs::read_dir(p).map_err(|e| err(p, e))? {
        let e = e.map_err(|e| err(p, e))?;
        if e.file_type().map_err(|x| err(&e.path(), x))?.is_dir() {
            seal_dirs(&e.path())?;
        }
    }
    fs::set_permissions(p, fs::Permissions::from_mode(0o555)).map_err(|e| err(p, e))?;
    sync_dir(p)
}
