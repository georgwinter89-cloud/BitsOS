//! The operations a job runs: new folder, rename, copy, move, delete (into the Papierkorb), delete for good after
//! the person's yes where no Papierkorb is (forever.rs) and a folder's size.

use crate::copy::{self, Run};
use crate::moving;
use crate::error::{Error, Kind, Result};
use crate::fsinfo::{Fold, Mounts, fold_key};
use crate::job::{Ctl, Halt, Report, Size};
use crate::room::RoomKind;
use crate::trash;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    NewFolder { dir: PathBuf, name: OsString },
    Rename { path: PathBuf, name: OsString },
    /// `room`: what a copy into the sources' own folder does (crate::RoomKind).
    Copy { sources: Vec<PathBuf>, to: PathBuf, room: RoomKind },
    Move { sources: Vec<PathBuf>, to: PathBuf },
    Delete { paths: Vec<PathBuf> },
    /// Only after the person answered "Endgültig löschen?" for these (`Report::forever` of a delete).
    DeleteForever { paths: Vec<PathBuf> },
    Size { path: PathBuf },
}

const AT_FDCWD: isize = -100;
/// linux-7.3.1/include/uapi/linux/fs.h.
const RENAME_NOREPLACE: usize = 1;

pub(crate) fn run(op: Op, mounts: &Mounts, ctl: &mut Ctl, report: &mut Report) -> std::result::Result<(), Halt> {
    match op {
        Op::NewFolder { dir, name } => one(ctl, || new_folder(&dir, &name, mounts).map(|p| report.made.push(p))),
        Op::Rename { path, name } => one(ctl, || rename(&path, &name, mounts).map(|p| report.made.push(p))),
        Op::Copy { sources, to, room } => copy::copy(&sources, &to, room, &mut Run { mounts, ctl, report }),
        Op::Move { sources, to } => moving::mv(&sources, &to, &mut Run { mounts, ctl, report }),
        Op::Delete { paths } => delete(&paths, mounts, ctl, report),
        Op::DeleteForever { paths } => crate::forever::delete(&paths, mounts, ctl, report),
        Op::Size { path } => size(&path, ctl, report),
    }
}

/// A job of one step.
fn one(ctl: &mut Ctl, f: impl FnOnce() -> Result<()>) -> std::result::Result<(), Halt> {
    ctl.update(|p| p.items_total = 1);
    ctl.go()?;
    f()?;
    ctl.update(|p| p.items_done = 1);
    Ok(())
}

/// The name a new folder in `dir` gets as Windows gives it: `base`, else `base (2)`, `base (3)`, ...
pub fn free_name(dir: &Path, base: &str, mounts: &Mounts) -> Result<OsString> {
    let fold = mounts.fs_of(dir)?.fold();
    let taken: Vec<Vec<u8>> = std::fs::read_dir(dir).map_err(|e| Error::io(&e, dir))?.map(|e| e.map(|e| fold_key(&e.file_name(), fold)).map_err(|e| Error::io(&e, dir))).collect::<Result<_>>()?;
    let free = |n: &str| !taken.contains(&fold_key(OsStr::new(n), fold));
    let found = std::iter::once(base.to_string()).chain((2..).map(|i| format!("{base} ({i})"))).find(|n| free(n));
    found.map(OsString::from).ok_or_else(|| Error::new(Kind::NameTaken, dir))
}

fn new_folder(dir: &Path, name: &OsStr, mounts: &Mounts) -> Result<PathBuf> {
    let fs = mounts.fs_of(dir)?;
    let path = dir.join(name);
    if let Some(why) = fs.refuses(name) {
        return Err(Error::new(Kind::NameInvalid(why), &path));
    }
    std::fs::create_dir(&path).map_err(|e| Error::io(&e, &path))?;
    Ok(path)
}

/// Renames `path` within its folder; a name taken is refused, never replaced. On a file system that ignores case
/// a change of case alone goes through a temporary name (one rename to a name the file system takes for the same
/// one changes nothing there).
fn rename(path: &Path, name: &OsStr, mounts: &Mounts) -> Result<PathBuf> {
    let dir = path.parent().ok_or_else(|| Error::new(Kind::MountPoint, path))?;
    let to = dir.join(name);
    let fs = mounts.fs_of(dir)?;
    if let Some(why) = fs.refuses(name) {
        return Err(Error::new(Kind::NameInvalid(why), &to));
    }
    let old = path.file_name().ok_or_else(|| Error::new(Kind::MountPoint, path))?;
    if old == name {
        return Ok(to);
    }
    if fs.fold() != Fold::None && fold_key(old, fs.fold()) == fold_key(name, fs.fold()) {
        let tmp = temp_in(dir);
        rename_noreplace(path, &tmp)?;
        return rename_noreplace(&tmp, &to).map(|()| to);
    }
    rename_noreplace(path, &to).map(|()| to)
}

/// rename(2) that never replaces: EEXIST when `to` is taken (renameat2 RENAME_NOREPLACE).
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> Result<()> {
    usys::renameat2(AT_FDCWD, from.as_os_str(), AT_FDCWD, to.as_os_str(), RENAME_NOREPLACE)
        .map(|_| ())
        .map_err(|e| Error::io(&std::io::Error::from_raw_os_error(e.0), to))
}

static TEMP: AtomicU64 = AtomicU64::new(0);

/// A temporary name in `dir` that only this job uses: hidden (a dot first), FAT-valid, the pid and a counter, as
/// KIO's `.part` files are. A cancelled or failed job removes exactly this one.
pub(crate) fn temp_in(dir: &Path) -> PathBuf {
    dir.join(format!(".bitsfiles-{}-{}.part", std::process::id(), TEMP.fetch_add(1, Ordering::Relaxed)))
}

/// Into the Papierkorb. Every name is checked first: one that cannot go there stops the job before anything is
/// removed, except the names on a file system without a Papierkorb, which stay for the person's question
/// (`Report::forever`) while the others go; the job then ends with the first one's reason.
fn delete(paths: &[PathBuf], mounts: &Mounts, ctl: &mut Ctl, report: &mut Report) -> std::result::Result<(), Halt> {
    let mut first: Option<Error> = None;
    let mut go = Vec::new();
    for path in paths {
        let (real, fs) = trash::locate(path, mounts)?;
        match trash::keeps(&real, &fs) {
            Ok(()) => go.push(path),
            Err(e) if !fs.has_trash() => {
                report.forever.push(path.clone());
                first.get_or_insert(e);
            }
            Err(e) => return Err(Halt::Fail(e)),
        }
    }
    ctl.update(|p| {
        p.items_total = go.len() as u64;
        p.phase = crate::job::Phase::Working;
    });
    for path in go {
        ctl.go()?;
        ctl.update(|p| p.current = Some(path.clone()));
        report.trashed.push(trash::put(path, mounts)?);
        ctl.update(|p| p.items_done += 1);
    }
    first.map_or(Ok(()), |e| Err(Halt::Fail(e)))
}

/// A folder's size: every file below it, links not followed (a link counts its own bytes).
fn size(path: &Path, ctl: &mut Ctl, report: &mut Report) -> std::result::Result<(), Halt> {
    let mut s = Size::default();
    let mut todo = vec![path.to_path_buf()];
    ctl.update(|p| p.phase = crate::job::Phase::Working);
    while let Some(dir) = todo.pop() {
        ctl.go()?;
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                s.unreadable.push(Error::io(&e, &dir));
                continue;
            }
        };
        s.folders += u64::from(dir != path);
        for item in rd {
            let item = item.map_err(|e| Error::io(&e, &dir))?;
            let p = item.path();
            let m = match std::fs::symlink_metadata(&p) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    s.unreadable.push(Error::io(&e, &p));
                    continue;
                }
            };
            if m.is_dir() {
                todo.push(p);
            } else {
                s.files += 1;
                s.bytes += m.len();
            }
        }
        ctl.update(|p| {
            p.items_done = s.files + s.folders;
            p.bytes_done = s.bytes;
        });
    }
    report.size = Some(s);
    Ok(())
}
