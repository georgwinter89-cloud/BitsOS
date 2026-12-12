//! A file or folder of /data back from a snapshot (VS-3's simplest restore, done in VS-2): the state now is
//! saved first as a snapshot "before-restore" (so the restore itself can be undone), the snapshot is mounted
//! read-only, the file or folder is copied next to its place under a hidden name and then swapped in with one
//! rename (RENAME_EXCHANGE), so a reader sees either the old or the restored one, never half of it; the old one
//! is removed afterwards (it is in the "before-restore" snapshot).
//!
//! Links: this runs as root on paths a uid-1000 program can shape. In the snapshot (read-only, so a check
//! holds) every parent of the path must be a real folder. In /data the parents are opened one by one with
//! O_NOFOLLOW (a symlinked parent is refused, never followed), the working directory is pinned to the parent
//! (fchdir) and every later step names one entry relative to it; the copy is built in a fresh root-only folder
//! (0700) and gets its owners and modes only at the end, deepest first, so nobody can plant a link inside it
//! meanwhile. Linux programs get the same from openat2 RESOLVE_BENEATH|RESOLVE_NO_SYMLINKS
//! (linux-7.3.1/include/uapi/linux/openat2.h, fs/namei.c).
//!
//! Kept: contents, owners, modes (setuid/setgid too: owner before mode, as chown clears them,
//! linux-7.3.1/fs/attr.c:63 setattr_should_drop_suidgid), times, symlinks, hard links inside the copied tree, holes
//! of sparse files. Not copied but named in the report (`not_restored`): sockets, FIFOs and device nodes, on
//! purpose (desk C1): a socket node is dead after a restore, a FIFO holds no data (whoever uses it makes it
//! again), and a restore running as root must not make device nodes from a volume uid-1000 programs shape.
//! Extended attributes: V2 has no xattr calls yet, so no program can have set any.
//!
//! A restore cut off (crash, kill, Reload) leaves its hidden copy; `/data/.bitssnap-restoring` lists the copies
//! in progress with their process, and the next restore (and `serve` at its start) removes those whose process
//! is gone.

use crate::dev::Dev;
use problems::{DirOps, Lack, Problem, SYSTEM};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, UNIX_EPOCH};
use usys::Errno;

pub const DATA: &str = "/data";
pub const BEFORE_LABEL: &str = "before-restore";
/// What a volume rollback keeps the state before it as (crates/bitsvol `BEFORE_ROLLBACK`).
pub const BEFORE_ROLLBACK: &str = "before-rollback";
/// The restores in progress, in /data: `pid hex(path below /data)` per line, root only.
pub const PENDING: &str = ".bitssnap-restoring";
const TMP_PREFIX: &str = ".bitssnap-restore-";
const RENAME_NOREPLACE: usize = 1;
const RENAME_EXCHANGE: usize = 2;
const AT_FDCWD: isize = -100;
const AT_SYMLINK_NOFOLLOW: usize = 0x100;
const O_RDWR: usize = 2;
const O_CREAT: usize = 0o100;
const O_DIRECTORY: usize = 0o200000;
const O_NOFOLLOW: usize = 0o400000;
const O_CLOEXEC: usize = 0o2000000;
const ESRCH: i32 = 3;
/// A run of zero bytes this long becomes a hole in the copy of a sparse file.
const HOLE: usize = 4096;

/// The working directory is the copy's anchor and belongs to the whole process: one restore at a time.
static ONE: Mutex<()> = Mutex::new(());

fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub from: u64,
    pub before: u64,
    pub path: String,
    pub files: u64,
    pub dirs: u64,
    pub links: u64,
    /// Extra names of a file already copied (hard links kept as such).
    pub hardlinks: u64,
    /// Sockets, FIFOs and device nodes: not copied, on purpose (module doc); `special` names them, the answer
    /// lists them as not_restored.
    pub skipped: u64,
    pub special: Vec<String>,
    pub bytes: u64,
    /// Whether something was at the place before (and was swapped out).
    pub replaced: bool,
    /// Folders restored but not made safe: the restore finished with problems (empty: it went well).
    pub problems: Vec<Problem>,
}

/// `p` below /data, normalised: absolute, no `.`/`..`/empty parts, not /data itself. Returns the part after
/// "/data/".
pub fn below_data(p: &str) -> Result<String, String> {
    let rest = p.strip_prefix("/data/").ok_or_else(|| format!("{p}: not a path below /data"))?;
    let parts: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return Err("the whole /data volume is a rollback (VS-3), not a file restore".into());
    }
    if parts.iter().any(|s| *s == "." || *s == "..") {
        return Err(format!("{p}: . and .. are not allowed"));
    }
    Ok(parts.join("/"))
}

fn err(p: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", p.display())
}

fn sys(what: &str, e: Errno) -> String {
    format!("{what}: errno {}", e.0)
}

/// An fd closed when dropped.
struct Fd(usize);

impl Drop for Fd {
    fn drop(&mut self) {
        if let Err(e) = usys::close(self.0) {
            crate::log_warn(&format!("restore: close of a folder failed (errno {})", e.0));
        }
    }
}

/// A folder below `dirfd`, never through a symlink.
fn open_dir(dirfd: isize, name: &str) -> Result<Fd, Errno> {
    usys::openat(dirfd, name, O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC, 0).map(Fd)
}

fn times(m: &fs::Metadata) -> fs::FileTimes {
    let at = |s: i64, ns: i64| if s >= 0 { UNIX_EPOCH + Duration::new(s as u64, ns as u32) } else { UNIX_EPOCH };
    fs::FileTimes::new().set_accessed(at(m.atime(), m.atime_nsec())).set_modified(at(m.mtime(), m.mtime_nsec()))
}

fn copy_file(src: &Path, dst: &Path, m: &fs::Metadata, r: &mut Report) -> Result<(), String> {
    let mut i = fs::File::open(src).map_err(|e| err(src, e))?;
    // create_new: O_EXCL, so an existing name (a link included) is never written through.
    let mut o = fs::OpenOptions::new().write(true).create_new(true).open(dst).map_err(|e| err(dst, e))?;
    // As cp --sparse=auto: only a file with holes gets holes again.
    let sparse = (m.blocks() as u64).saturating_mul(512) < m.size();
    let mut buf = vec![0u8; 1 << 20];
    let mut len = 0u64;
    loop {
        let n = i.read(&mut buf).map_err(|e| err(src, e))?;
        if n == 0 {
            break;
        }
        if sparse {
            for c in buf[..n].chunks(HOLE) {
                if c.iter().all(|&b| b == 0) {
                    o.seek(SeekFrom::Current(c.len() as i64)).map_err(|e| err(dst, e))?;
                } else {
                    o.write_all(c).map_err(|e| err(dst, e))?;
                }
            }
        } else {
            o.write_all(&buf[..n]).map_err(|e| err(dst, e))?;
        }
        len += n as u64;
    }
    if sparse {
        o.set_len(len).map_err(|e| err(dst, e))?;
    }
    r.bytes += len;
    // Owner before mode: a chown clears setuid/setgid.
    std::os::unix::fs::fchown(&o, Some(m.uid()), Some(m.gid())).map_err(|e| err(dst, e))?;
    o.set_permissions(fs::Permissions::from_mode(m.mode() & 0o7777)).map_err(|e| err(dst, e))?;
    o.set_times(times(m)).map_err(|e| err(dst, e))?;
    o.sync_all().map_err(|e| err(dst, e))?;
    r.files += 1;
    Ok(())
}

/// One copy: the folders get owner, mode and times only in `finish` (deepest first), so every folder of the
/// copy stays root-only and writable while it is filled.
struct Copy<'a> {
    r: &'a mut Report,
    ops: DirOps,
    /// Where the copy's names will be once in place (the report names its folders there).
    at: PathBuf,
    /// Source (dev, inode) of a file with more names -> its first copy and that copy's inode.
    seen: HashMap<(u64, u64), (PathBuf, u64)>,
    dirs: Vec<(PathBuf, fs::Metadata)>,
}

impl<'a> Copy<'a> {
    fn new(r: &'a mut Report, ops: DirOps, at: &Path) -> Copy<'a> {
        Copy { r, ops, at: at.to_path_buf(), seen: HashMap::new(), dirs: Vec::new() }
    }

    fn entry(&mut self, src: &Path, dst: &Path) -> Result<(), String> {
        let m = fs::symlink_metadata(src).map_err(|e| err(src, e))?;
        let ft = m.file_type();
        if ft.is_symlink() {
            let t = fs::read_link(src).map_err(|e| err(src, e))?;
            std::os::unix::fs::symlink(&t, dst).map_err(|e| err(dst, e))?;
            std::os::unix::fs::lchown(dst, Some(m.uid()), Some(m.gid())).map_err(|e| err(dst, e))?;
            // The link's own times, as cp -a does (lutimes: utimensat with AT_SYMLINK_NOFOLLOW).
            let p = dst.to_str().ok_or_else(|| format!("{}: not a UTF-8 name", dst.display()))?;
            let ts = [(m.atime(), m.atime_nsec()), (m.mtime(), m.mtime_nsec())];
            usys::utimensat(AT_FDCWD, Some(p), Some(ts), AT_SYMLINK_NOFOLLOW).map_err(|e| sys(p, e))?;
            self.r.links += 1;
        } else if ft.is_file() {
            let key = (m.dev(), m.ino());
            if m.nlink() > 1
                && let Some((first, ino)) = self.seen.get(&key)
            {
                fs::hard_link(first, dst).map_err(|e| err(dst, e))?;
                if fs::symlink_metadata(dst).map(|d| d.ino()).ok() == Some(*ino) {
                    self.r.hardlinks += 1;
                    return Ok(());
                }
                // Not the copy it should be: a file of its own instead.
                fs::remove_file(dst).map_err(|e| err(dst, e))?;
            }
            copy_file(src, dst, &m, self.r)?;
            if m.nlink() > 1 {
                let ino = fs::symlink_metadata(dst).map_err(|e| err(dst, e))?.ino();
                self.seen.insert(key, (dst.to_path_buf(), ino));
            }
        } else if ft.is_dir() {
            fs::create_dir(dst).map_err(|e| err(dst, e))?;
            self.dirs.push((dst.to_path_buf(), m));
            self.children(src, dst)?;
        } else {
            self.r.skipped += 1;
            self.r.special.push(src.display().to_string());
        }
        Ok(())
    }

    fn children(&mut self, src: &Path, dst: &Path) -> Result<(), String> {
        let mut names: Vec<_> = fs::read_dir(src).map_err(|e| err(src, e))?.map(|e| e.map(|e| e.file_name())).collect::<Result<_, _>>().map_err(|e| err(src, e))?;
        names.sort();
        for n in names {
            self.entry(&src.join(&n), &dst.join(&n))?;
        }
        Ok(())
    }

    /// Owners, modes and times of the folders, deepest first (each one's parents are still root-only then).
    fn finish(&mut self) -> Result<(), String> {
        while let Some((d, m)) = self.dirs.pop() {
            std::os::unix::fs::lchown(&d, Some(m.uid()), Some(m.gid())).map_err(|e| err(&d, e))?;
            fs::set_permissions(&d, fs::Permissions::from_mode(m.mode() & 0o7777)).map_err(|e| err(&d, e))?;
            let f = fs::File::open(&d).map_err(|e| err(&d, e))?;
            f.set_times(times(&m)).map_err(|e| err(&d, e))?;
            if let Err(e) = (self.ops.sync)(f.as_raw_fd() as usize) {
                self.r.problems.push(Problem::errno(&self.at.join(&d), Lack::NotSynced, e));
            }
            self.r.dirs += 1;
        }
        Ok(())
    }
}

/// Copies `src` (file, folder or symlink) to the new name `dst` (tests and the rescue side; the restore itself
/// goes through `in_place`).
pub fn copy_tree(src: &Path, dst: &Path, r: &mut Report) -> Result<(), String> {
    // Copied where it stays: each folder is named by its own path.
    let mut c = Copy::new(r, SYSTEM, Path::new(""));
    let res = c.entry(src, dst);
    res.and_then(|_| c.finish())
}

fn remove_any(p: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(p) {
        // remove_dir_all never follows a link (it opens each level with O_NOFOLLOW).
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// `rel` in the snapshot: every parent a real folder, the last part present (a symlink there is copied as one).
pub fn in_snapshot(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let parts: Vec<&str> = rel.split('/').collect();
    let mut cur = root.to_path_buf();
    for p in &parts[..parts.len() - 1] {
        cur.push(p);
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_dir() => {}
            Ok(_) => return Err(format!("{p} is a symlink or a file there, not a folder (never followed)")),
            Err(e) => return Err(format!("not there ({e})")),
        }
    }
    cur.push(parts[parts.len() - 1]);
    fs::symlink_metadata(&cur).map_err(|e| format!("not there ({e})"))?;
    Ok(cur)
}

/// What [`live_parent`] needs to make a missing parent: the snapshot (its owner and mode come from there), the
/// folder steps, and where it notes a parent whose owner and mode it could not set.
struct Make<'a> {
    snap_root: &'a Path,
    ops: DirOps,
    problems: &'a mut Vec<Problem>,
}

impl Make<'_> {
    /// The new parent `f` (live at `shown`, `rel` below the snapshot's root) gets the snapshot's owner and mode,
    /// owner first (a chown clears setuid/setgid), or root 0755 when the snapshot has none; a parent left root's
    /// 0700 is said.
    fn own(&mut self, f: &Fd, rel: &[&str], shown: &Path) {
        let in_snap = rel.iter().fold(self.snap_root.to_path_buf(), |p, s| p.join(s));
        let set = match fs::symlink_metadata(&in_snap) {
            Ok(m) => (self.ops.owner)(f.0, m.uid(), m.gid()).and((self.ops.mode)(f.0, (m.mode() & 0o7777) as usize)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (self.ops.mode)(f.0, 0o755),
            Err(e) => {
                let why = format!("the snapshot's folder cannot be looked at: {e}");
                self.problems.push(Problem { path: shown.display().to_string(), lack: Lack::OwnerMode, why });
                return;
            }
        };
        if let Err(e) = set {
            self.problems.push(Problem::errno(shown, Lack::OwnerMode, e));
        }
    }
}

/// The live parent folder of `rel` below `base`, opened step by step without following links; missing parents
/// are made (with `make`) with the snapshot's owner and mode, else (none in the snapshot) root 0755.
fn live_parent(base: &str, parents: &[&str], mut make: Option<Make>) -> Result<Fd, String> {
    let mut fd = open_dir(AT_FDCWD, base).map_err(|e| sys(base, e))?;
    let mut shown = PathBuf::from(base);
    for (i, p) in parents.iter().enumerate() {
        shown.push(p);
        let refuse = |e: Errno| format!("{}: not a real folder (errno {}); a symlinked parent is never followed", shown.display(), e.0);
        let next = match (open_dir(fd.0 as isize, p), make.as_mut()) {
            (Ok(f), _) => f,
            (Err(e), Some(mk)) if e == usys::ENOENT => {
                match usys::mkdirat(fd.0 as isize, p, 0o700) {
                    Ok(_) => {}
                    Err(e) if e == usys::EEXIST => {}
                    Err(e) => return Err(sys(&shown.display().to_string(), e)),
                }
                let f = open_dir(fd.0 as isize, p).map_err(refuse)?;
                mk.own(&f, &parents[..=i], &shown);
                f
            }
            (Err(e), _) => return Err(refuse(e)),
        };
        fd = next;
    }
    Ok(fd)
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// The hidden copy's name: the same for the same target (a leftover is found again), short whatever the
/// target's length (NAME_MAX 255).
pub fn tmp_name(name: &str) -> String {
    format!("{TMP_PREFIX}{:016x}", fnv(name))
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<String> {
    let b = s.as_bytes();
    if b.len() % 2 != 0 {
        return None;
    }
    let v: Option<Vec<u8>> = b.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect();
    String::from_utf8(v?).ok()
}

/// The pending list (opened without following a link).
struct Pending(Fd);

impl Pending {
    fn open(data: &Fd) -> Result<Pending, String> {
        usys::openat(data.0 as isize, PENDING, O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0o600).map(|f| Pending(Fd(f))).map_err(|e| sys(PENDING, e))
    }

    fn load(&self) -> Vec<(u32, String)> {
        let mut all = Vec::new();
        let mut buf = vec![0u8; 4096];
        while let Ok(n) = usys::pread64(self.0.0, &mut buf, all.len() as i64) {
            if n == 0 {
                break;
            }
            all.extend_from_slice(&buf[..n]);
        }
        String::from_utf8_lossy(&all)
            .lines()
            .filter_map(|l| {
                let (pid, p) = l.split_once(' ')?;
                Some((pid.parse().ok()?, unhex(p)?))
            })
            .collect()
    }

    fn store(&self, v: &[(u32, String)]) -> Result<(), String> {
        let text: String = v.iter().map(|(pid, p)| format!("{pid} {}\n", hex(p))).collect();
        usys::ftruncate(self.0.0, 0).map_err(|e| sys(PENDING, e))?;
        let mut off = 0;
        while off < text.len() {
            off += usys::pwrite64(self.0.0, &text.as_bytes()[off..], off as i64).map_err(|e| sys(PENDING, e))?;
        }
        usys::fsync(self.0.0).map_err(|e| sys(PENDING, e))?;
        Ok(())
    }
}

/// Another process that still runs (this process's own entries are left over: one restore at a time here).
fn alive(pid: u32) -> bool {
    pid != std::process::id() && usys::kill(pid as isize, 0).map_or_else(|e| e.0 != ESRCH, |_| true)
}

/// Removes the hidden copies of restores whose process is gone (call with `one()` held).
fn sweep_locked(base: &str) -> Result<Vec<String>, String> {
    let data = open_dir(AT_FDCWD, base).map_err(|e| sys(base, e))?;
    let pend = Pending::open(&data)?;
    let all = pend.load();
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let (mut keep, mut gone) = (Vec::new(), Vec::new());
    for (pid, rel) in all {
        if alive(pid) {
            keep.push((pid, rel));
            continue;
        }
        let parts: Vec<&str> = rel.split('/').collect();
        let name = parts[parts.len() - 1];
        if !name.starts_with(TMP_PREFIX) {
            continue;
        }
        let parents = &parts[..parts.len() - 1];
        // The parent went (or turned into a link): nothing of ours is left there.
        let Ok(p) = live_parent(base, parents, None) else { continue };
        let removed = usys::fchdir(p.0).map_err(|e| sys("fchdir", e)).and_then(|_| remove_any(Path::new(name)).map_err(|e| format!("{rel}: {e}")));
        back_to_root();
        match removed {
            Ok(()) => gone.push(format!("{base}/{rel}")),
            Err(e) => {
                crate::log(&format!("a left-over restore copy stays: {e}"));
                keep.push((pid, rel));
            }
        }
    }
    pend.store(&keep)?;
    Ok(gone)
}

/// Removes what restores cut off (crash, kill, Reload) left behind in /data; `serve` calls it at its start.
pub fn sweep() -> Result<Vec<String>, String> {
    let _one = one();
    sweep_locked(DATA)
}

/// The copy of `src` swapped in at `rel` below `base` (the restore without its snapshot steps). A folder it
/// cannot make safe is in `rep.problems`; the restore goes on to its end.
fn in_place(base: &str, src: &Path, rel: &str, snap_root: &Path, ops: DirOps, rep: &mut Report) -> Result<(), String> {
    match sweep_locked(base) {
        Ok(g) if !g.is_empty() => crate::log(&format!("removed left-over restore copies: {}", g.join(", "))),
        Ok(_) => {}
        Err(e) => crate::log_warn(&format!("left-over restore copies not looked for: {e}")),
    }
    let parts: Vec<&str> = rel.split('/').collect();
    let (parents, name) = (&parts[..parts.len() - 1], parts[parts.len() - 1]);
    let pfd = live_parent(base, parents, Some(Make { snap_root, ops, problems: &mut rep.problems }))?;
    let mut parent = PathBuf::from(base);
    parent.extend(parents);
    let tmp = tmp_name(name);
    let tmp_rel = parents.iter().copied().chain([tmp.as_str()]).collect::<Vec<_>>().join("/");
    let data = open_dir(AT_FDCWD, base).map_err(|e| sys(base, e))?;
    let pend = Pending::open(&data)?;
    let mut list = pend.load();
    if list.iter().any(|(pid, p)| *p == tmp_rel && alive(*pid)) {
        return Err(format!("{base}/{rel}: another restore of it is running"));
    }
    list.retain(|(_, p)| *p != tmp_rel);
    list.push((std::process::id(), tmp_rel.clone()));
    pend.store(&list)?;
    // umask only swaps the mask: it has no error path on Linux or BitsOS.
    let old_mask = usys::umask(0o077).expect("umask cannot fail");
    let r = usys::fchdir(pfd.0).map_err(|e| sys("fchdir", e)).and_then(|_| copy_and_swap(src, name, &tmp, &pfd, &parent, ops, rep));
    usys::umask(old_mask).expect("umask cannot fail");
    back_to_root();
    let mut list = pend.load();
    list.retain(|(pid, p)| !(*p == tmp_rel && *pid == std::process::id()));
    // A list that keeps this entry names a copy that is gone already: the next sweep finds nothing there.
    if let Err(e) = pend.store(&list) {
        crate::log_warn(&format!("restore: the list of copies in progress not updated: {e}"));
    }
    if let (Ok(_), Some(s)) = (&r, problems::summary(&rep.problems)) {
        crate::log_warn(&format!("restore of {} {s}", parent.join(name).display()));
    }
    r
}

/// In the pinned parent (the working directory, live at `parent`): the copy under `tmp`, then the swap.
fn copy_and_swap(src: &Path, name: &str, tmp: &str, pfd: &Fd, parent: &Path, ops: DirOps, rep: &mut Report) -> Result<(), String> {
    let tp = Path::new(tmp);
    remove_any(tp).map_err(|e| err(tp, e))?;
    if let Err(e) = copy_top(src, tmp, pfd, &parent.join(name), ops, rep) {
        if let Err(c) = usys::fchdir(pfd.0) {
            crate::log_warn(&format!("restore: back into the parent failed (errno {})", c.0));
        }
        drop_copy(tp);
        return Err(e);
    }
    let mut done = None;
    // A name appearing or going between the look and the rename: look again.
    for _ in 0..3 {
        let replaced = usys::newfstatat(AT_FDCWD, name, AT_SYMLINK_NOFOLLOW).is_ok();
        let flags = if replaced { RENAME_EXCHANGE } else { RENAME_NOREPLACE };
        match usys::renameat2(AT_FDCWD, tmp, AT_FDCWD, name, flags) {
            Ok(_) => {
                done = Some(replaced);
                break;
            }
            Err(e) if (replaced && e == usys::ENOENT) || (!replaced && e == usys::EEXIST) => continue,
            Err(e) => {
                drop_copy(tp);
                return Err(format!("{name}: the swap failed (errno {}); nothing changed", e.0));
            }
        }
    }
    let Some(replaced) = done else {
        drop_copy(tp);
        return Err(format!("{name}: it kept appearing and going; nothing changed"));
    };
    rep.replaced = replaced;
    // The old one (now under the hidden name) is in the before-restore snapshot.
    if replaced {
        remove_any(tp).map_err(|e| err(tp, e))?;
    }
    if let Err(e) = (ops.sync)(pfd.0) {
        rep.problems.push(Problem::errno(parent, Lack::NotSynced, e));
    }
    Ok(())
}

/// The hidden copy after a failed restore (the failure is the answer); one that cannot go stays for the sweep.
fn drop_copy(tp: &Path) {
    if let Err(e) = remove_any(tp) {
        crate::log_warn(&format!("restore: the hidden copy stays until the next sweep: {}", err(tp, e)));
    }
}

/// chdir("/") after the pinned parent: "/" is always there to enter.
fn back_to_root() {
    usys::chdir("/").expect("chdir to / cannot fail");
}

/// The copy of `src` under `tmp`; `target` is where it is swapped in (its folders are named there).
fn copy_top(src: &Path, tmp: &str, pfd: &Fd, target: &Path, ops: DirOps, rep: &mut Report) -> Result<(), String> {
    let m = fs::symlink_metadata(src).map_err(|e| err(src, e))?;
    if !m.file_type().is_dir() {
        return copy_tree(src, Path::new(tmp), rep);
    }
    // The top folder is a name in a folder others may write: work inside it through its fd only.
    fs::create_dir(tmp).map_err(|e| err(Path::new(tmp), e))?;
    let t = open_dir(AT_FDCWD, tmp).map_err(|e| sys(tmp, e))?;
    let st = usys::fstat(t.0).map_err(|e| sys(tmp, e))?;
    let me = usys::geteuid().map_err(|e| sys("geteuid", e))? as u32;
    if st.mode & 0o170000 != 0o040000 || st.uid != me || st.mode & 0o777 != 0o700 {
        return Err(format!("{tmp}: swapped for something else while being made; nothing changed"));
    }
    usys::fchdir(t.0).map_err(|e| sys("fchdir", e))?;
    let mut c = Copy::new(rep, ops, target);
    let r = c.children(src, Path::new("")).and_then(|_| c.finish());
    usys::fchdir(pfd.0).map_err(|e| sys("fchdir", e))?;
    r?;
    usys::fchown(t.0, m.uid(), m.gid()).map_err(|e| sys(tmp, e))?;
    usys::fchmod(t.0, (m.mode() & 0o7777) as usize).map_err(|e| sys(tmp, e))?;
    let ts = [(m.atime(), m.atime_nsec()), (m.mtime(), m.mtime_nsec())];
    usys::utimensat(t.0 as isize, None, Some(ts), 0).map_err(|e| sys(tmp, e))?;
    if let Err(e) = (ops.sync)(t.0) {
        rep.problems.push(Problem::errno(target, Lack::NotSynced, e));
    }
    rep.dirs += 1;
    Ok(())
}

/// Mounts snapshot `id` of /data read-only and runs `f` with its root, one restore at a time; unmounts it on
/// every way out.
pub(crate) fn with_snapshot<T>(dev: &mut Dev, id: u64, f: impl FnOnce(&mut Dev, &Path) -> Result<T, String>) -> Result<T, String> {
    let snaps = dev.list(false).map_err(|e| e.to_string())?;
    if !snaps.iter().any(|s| s.id == id) {
        return Err(format!("no snapshot {id} of /data (bitssnap list)"));
    }
    let _one = one();
    let at = dev.mount(id).map_err(|e| e.to_string())?;
    let r = f(dev, Path::new(&at));
    let un = dev.umount(id);
    let r = r?;
    un.map_err(|e| format!("restored, but the snapshot stays mounted: {e}"))?;
    Ok(r)
}

/// Restores `path` (below /data) from snapshot `id`.
pub fn restore(dev: &mut Dev, id: u64, path: &str) -> Result<Report, String> {
    let rel = below_data(path)?;
    with_snapshot(dev, id, |dev, snap_root| {
        let src = in_snapshot(snap_root, &rel).map_err(|e| format!("{path}: not in snapshot {id} ({e})"))?;
        // Only now that there is something to restore: the state before, for the undo.
        let before = dev.take(BEFORE_LABEL, false, false).map_err(|e| format!("saving the state before: {e}"))?;
        let mut rep = Report { from: id, before: before.id, path: format!("{DATA}/{rel}"), ..Report::default() };
        in_place(DATA, &src, &rel, snap_root, SYSTEM, &mut rep)?;
        Ok(rep)
    })
}

/// Seconds since 1970 now.
pub fn now_s() -> u64 {
    bitspkg::unix_now().as_secs()
}

pub mod problems;
pub mod program;
pub mod volume;

#[cfg(test)]
mod tests;
