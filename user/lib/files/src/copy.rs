//! Copy as Linux file managers do it: a copy keeps a link a link (KIO), writes each file under a temporary name in
//! the target folder and renames it at the end (never a half file under the final name), and keeps the files'
//! modification times. Modes are what cp gives without -p: the source's permission bits less the umask, where the
//! target keeps modes; set-user-ID, set-group-ID and sticky bits are not taken along, as a copy is the person's own
//! file. Folders that meet a folder of the same name are merged (Explorer does so); a file that meets a name asks.
//! A copy into the folder its source lies in is refused in a BitsOS room, as cp refuses a file onto itself; a
//! Windows room makes `Name - Kopie` there as Explorer does (kopie.rs, Georg 27.11.). Moving is moving.rs.

use crate::entry::Kind as EntryKind;
use crate::error::{Error, Kind, Result};
use crate::fsinfo::{Fold, Fs, Mounts, fold_key};
use crate::job::{Choice, Conflict, Ctl, Halt, Meeting, Phase, Report, Side, Why};
use crate::name::Name;
use crate::room::RoomKind;
use crate::ops::{rename_noreplace, temp_in};
use crate::trash;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const CHUNK: usize = 1 << 20;
/// The permission bits a copy takes along (no set-id, no sticky bit).
const PERM: u32 = 0o777;
const SET_ID_STICKY: u32 = 0o7000;

pub(crate) type Step = std::result::Result<(), Halt>;

/// What every step of one copy or move takes along: the mount table, the job's control and its report.
pub(crate) struct Run<'a> {
    pub mounts: &'a Mounts,
    pub ctl: &'a mut Ctl,
    pub report: &'a mut Report,
}

/// One thing to copy: a source below one of the sources, its path relative to the target folder.
struct Item {
    src: PathBuf,
    rel: PathBuf,
    kind: EntryKind,
    size: u64,
    mode: u32,
    modified: SystemTime,
}

/// What a copy did, for a move to remove its sources afterwards.
pub(crate) struct Copied {
    items: Vec<Item>,
    done: Vec<bool>,
    /// What stayed behind (skipped, left out), relative to the target folder.
    left: Vec<PathBuf>,
}

/// The names in the target folders, by the key the target's file system compares them by; read once per folder.
pub(crate) struct Names {
    fold: Fold,
    dirs: HashMap<PathBuf, HashMap<Vec<u8>, OsString>>,
}

impl Names {
    pub(crate) fn new(fold: Fold) -> Names {
        Names { fold, dirs: HashMap::new() }
    }

    fn of(&mut self, dir: &Path) -> Result<&mut HashMap<Vec<u8>, OsString>> {
        if !self.dirs.contains_key(dir) {
            let mut m = HashMap::new();
            match std::fs::read_dir(dir) {
                Ok(rd) => {
                    for e in rd {
                        let n = e.map_err(|e| Error::io(&e, dir))?.file_name();
                        m.insert(fold_key(&n, self.fold), n);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(Error::io(&e, dir)),
            }
            self.dirs.insert(dir.to_path_buf(), m);
        }
        Ok(self.dirs.get_mut(dir).expect("inserted just above"))
    }

    /// The name already in `dir` that `name` meets there (itself, or one differing only in case).
    pub(crate) fn find(&mut self, dir: &Path, name: &OsStr) -> Result<Option<OsString>> {
        let key = fold_key(name, self.fold);
        Ok(self.of(dir)?.get(&key).cloned())
    }

    pub(crate) fn set(&mut self, dir: &Path, name: &OsStr, present: bool) -> Result<()> {
        let key = fold_key(name, self.fold);
        let m = self.of(dir)?;
        if present {
            m.insert(key, name.to_os_string());
        } else {
            m.remove(&key);
        }
        Ok(())
    }
}

/// A folder's names, sorted by their bytes (a job walks in the same order every time).
pub(crate) fn children(dir: &Path) -> Result<Vec<OsString>> {
    let mut v: Vec<OsString> = std::fs::read_dir(dir).map_err(|e| Error::io(&e, dir))?.map(|e| e.map(|e| e.file_name()).map_err(|e| Error::io(&e, dir))).collect::<Result<_>>()?;
    v.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    Ok(v)
}

fn side(path: &Path) -> Result<Side> {
    let m = std::fs::symlink_metadata(path).map_err(|e| Error::io(&e, path))?;
    Ok(Side {
        name: Name::new(path.file_name().unwrap_or(path.as_os_str())),
        path: path.to_path_buf(),
        kind: EntryKind::of(m.file_type()),
        size: m.len(),
        modified: m.modified().map_err(|e| Error::io(&e, path))?,
    })
}

pub(crate) fn real(p: &Path) -> Result<PathBuf> {
    std::fs::canonicalize(p).map_err(|e| Error::io(&e, p))
}

/// A folder into itself (or below itself) is refused before anything is written.
pub(crate) fn into_itself(src: &Path, to_real: &Path) -> Result<()> {
    let m = std::fs::symlink_metadata(src).map_err(|e| Error::io(&e, src))?;
    if m.is_dir() && to_real.starts_with(real(src)?) {
        return Err(Error::new(Kind::IntoItself, src));
    }
    Ok(())
}

/// Whether `src` lies in the folder `to_real` (resolved) already.
pub(crate) fn lies_in(src: &Path, to_real: &Path) -> Result<bool> {
    Ok(src.parent().map(real).transpose()?.as_deref() == Some(to_real))
}

/// What `conflict` decides: None for skip (said in the report), else the old name to replace.
pub(crate) fn decide(run: &mut Run, c: Conflict) -> std::result::Result<Option<PathBuf>, Halt> {
    let old = c.target.path.clone();
    let replace = c.replace.clone();
    let src = c.source.path.clone();
    match run.ctl.ask(c)? {
        Choice::Skip => {
            run.report.skipped.push(src);
            Ok(None)
        }
        // Without a Papierkorb the old one would be destroyed: the job stops here instead.
        Choice::Replace => replace.map(|()| Some(old)).map_err(Halt::Fail),
        Choice::Cancel => Err(Halt::Cancel),
    }
}

/// The conflict of `src` with `old`, the name `actual` that `name` meets in the target folder.
pub(crate) fn conflict(src: &Path, old: &Path, name: &OsStr, actual: &OsStr, fs: &Fs, mounts: &Mounts) -> Result<Conflict> {
    Ok(Conflict {
        source: side(src)?,
        target: side(old)?,
        why: if actual == name { Why::Exists } else { Why::Meets { fstype: fs.fstype.clone() } },
        replace: trash::check(old, mounts).map(|_| ()),
    })
}

pub(crate) fn copy(sources: &[PathBuf], to: &Path, room: RoomKind, run: &mut Run) -> Step {
    copy_items(sources, to, room, run).map(drop)
}

/// Copies `sources` into `to`; what it did, for a move.
pub(crate) fn copy_items(sources: &[PathBuf], to: &Path, room: RoomKind, run: &mut Run) -> std::result::Result<Copied, Halt> {
    let fs = run.mounts.fs_of(to)?;
    let to_real = real(to)?;
    let mut roots: Vec<OsString> = Vec::new();
    let mut taken: Option<Vec<Vec<u8>>> = None;
    for s in sources {
        into_itself(s, &to_real)?;
        let name = s.file_name().ok_or_else(|| Error::new(Kind::MountPoint, s))?;
        if !lies_in(s, &to_real)? {
            roots.push(name.to_os_string());
            continue;
        }
        // It would meet itself: cp refuses ("are the same file"), before anything is written; Explorer names a copy.
        if room == RoomKind::BitsOs {
            return Err(Halt::Fail(Error::new(Kind::SameFolder, s)));
        }
        let taken = match &mut taken {
            Some(t) => t,
            None => taken.insert(children(to)?.iter().map(|n| fold_key(n, fs.fold())).collect()),
        };
        let folder = std::fs::symlink_metadata(s).map_err(|e| Error::io(&e, s))?.is_dir();
        let copy = crate::kopie::free(name, folder, fs.fold(), taken);
        taken.push(fold_key(&copy, fs.fold()));
        roots.push(copy);
    }
    run.ctl.update(|p| p.phase = Phase::Counting);
    let mut left = Vec::new();
    let mut items = Vec::new();
    for (s, name) in sources.iter().zip(roots) {
        scan(s, PathBuf::from(name), &fs, run, &mut items, &mut left)?;
    }
    let found = meetings(&items, to, &fs)?;
    run.ctl.update(|p| {
        p.meetings.extend(found);
        p.phase = Phase::Working;
    });
    let mut names = Names::new(fs.fold());
    let mut skipped: Vec<PathBuf> = Vec::new();
    let mut done = vec![false; items.len()];
    // The mode each folder this job made gets at the end (a merged folder keeps its own).
    let mut made: Vec<Option<u32>> = vec![None; items.len()];
    for (i, it) in items.iter().enumerate() {
        run.ctl.go()?;
        if skipped.iter().any(|d| it.rel.starts_with(d)) {
            passed(run.ctl, it);
            continue;
        }
        let target = to.join(&it.rel);
        let (dir, name) = (to.join(it.rel.parent().unwrap_or(Path::new(""))), it.rel.file_name().ok_or_else(|| Error::new(Kind::MountPoint, &it.src))?);
        let dir = dir.as_path();
        run.ctl.update(|p| p.current = Some(it.src.clone()));
        let mut old = None;
        if let Some(actual) = names.find(dir, name)? {
            let at = dir.join(&actual);
            let is_dir = std::fs::symlink_metadata(&at).map_err(|e| Error::io(&e, &at))?.is_dir();
            if it.kind == EntryKind::Folder && is_dir {
                done[i] = true;
                passed(run.ctl, it);
                continue;
            }
            match decide(run, conflict(&it.src, &at, name, &actual, &fs, run.mounts)?)? {
                Some(o) => old = Some((o, actual)),
                None => {
                    if it.kind == EntryKind::Folder {
                        skipped.push(it.rel.clone());
                    }
                    passed(run.ctl, it);
                    continue;
                }
            }
        }
        let replaced = place(it, dir, name, old.as_ref().map(|(o, _)| o.as_path()), run)?;
        if let Some((_, actual)) = &old
            && replaced
        {
            names.set(dir, actual, false)?;
        }
        names.set(dir, name, true)?;
        if it.rel.components().count() == 1 {
            run.report.made.push(target.clone());
        }
        done[i] = true;
        if it.kind == EntryKind::Folder && fs.keeps_links() {
            // The kernel made it with the umask (and any set-group-ID its parent hands down); its own bits are
            // those of the source within that.
            let got = std::fs::symlink_metadata(&target).map_err(|e| Error::io(&e, &target))?.mode();
            made[i] = Some((got & SET_ID_STICKY) | (got & it.mode & PERM));
        }
        run.ctl.update(|p| p.items_done += 1);
    }
    // Folders were made writable for their contents; now they get their own mode, the deepest first.
    for (it, mode) in items.iter().zip(&made).rev().filter_map(|(it, m)| m.map(|m| (it, m))) {
        let target = to.join(&it.rel);
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode)).map_err(|e| Error::io(&e, &target))?;
    }
    left.extend(items.iter().zip(&done).filter(|(_, d)| !**d).map(|(it, _)| it.rel.clone()));
    Ok(Copied { items, done, left })
}

/// An item that needs no writing (merged, skipped, inside a skipped folder) counts as done.
fn passed(ctl: &Ctl, it: &Item) {
    ctl.update(|p| {
        p.items_done += 1;
        p.bytes_done += it.size;
    });
}

/// Walks one source (links not followed), in name order, adding to the totals; what cannot be taken along is
/// reported in `left_out` with its subtree, its relative path in `left`.
fn scan(path: &Path, rel: PathBuf, fs: &Fs, run: &mut Run, items: &mut Vec<Item>, left: &mut Vec<PathBuf>) -> Step {
    run.ctl.go()?;
    let m = std::fs::symlink_metadata(path).map_err(|e| Error::io(&e, path))?;
    let kind = EntryKind::of(m.file_type());
    let name = rel.file_name().unwrap_or(rel.as_os_str());
    let refused = match kind {
        EntryKind::Other => Some(Kind::Special),
        EntryKind::Link if !fs.keeps_links() => Some(Kind::NoLinks),
        _ => fs.refuses(name).map(Kind::NameInvalid),
    };
    if let Some(k) = refused {
        run.report.left_out.push(Error::new(k, path));
        left.push(rel);
        return Ok(());
    }
    let size = if kind == EntryKind::File { m.len() } else { 0 };
    items.push(Item { src: path.to_path_buf(), rel: rel.clone(), kind, size, mode: m.mode(), modified: m.modified().map_err(|e| Error::io(&e, path))? });
    run.ctl.update(|p| {
        p.items_total += 1;
        p.bytes_total += size;
    });
    if kind == EntryKind::Folder {
        for c in children(path)? {
            scan(&path.join(&c), rel.join(&c), fs, run, items, left)?;
        }
    }
    Ok(())
}

/// Names that meet in a target folder of a file system that ignores case: among the sources and against what the
/// folder holds already, found before the first byte is written.
fn meetings(items: &[Item], to: &Path, fs: &Fs) -> Result<Vec<Meeting>> {
    if fs.fold() == Fold::None {
        return Ok(Vec::new());
    }
    let mut groups: Vec<(PathBuf, Vec<u8>, Vec<Name>)> = Vec::new();
    let mut add = |dir: &Path, n: &OsStr| {
        let key = fold_key(n, fs.fold());
        match groups.iter_mut().find(|(d, k, _)| d == dir && *k == key) {
            Some((_, _, names)) if !names.iter().any(|x| x.raw == n) => names.push(Name::new(n)),
            Some(_) => {}
            None => groups.push((dir.to_path_buf(), key, vec![Name::new(n)])),
        }
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    for it in items {
        let target = to.join(&it.rel);
        let dir = target.parent().unwrap_or(to).to_path_buf();
        if !dirs.contains(&dir) {
            dirs.push(dir.clone());
        }
        add(&dir, target.file_name().unwrap_or(it.rel.as_os_str()));
    }
    for dir in &dirs {
        match std::fs::read_dir(dir) {
            Ok(rd) => {
                for e in rd {
                    add(dir, &e.map_err(|e| Error::io(&e, dir))?.file_name());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(&e, dir)),
        }
    }
    Ok(groups.into_iter().filter(|(_, _, n)| n.len() > 1).map(|(dir, _, names)| Meeting { dir, names, fstype: fs.fstype.clone() }).collect())
}

/// Puts one item at `dir/name`; `old`, the name it replaces, goes to the Papierkorb only once the new one is
/// complete under its temporary name. Whether `old` was replaced.
fn place(it: &Item, dir: &Path, name: &OsStr, old: Option<&Path>, run: &mut Run) -> std::result::Result<bool, Halt> {
    let target = dir.join(name);
    if it.kind == EntryKind::Folder {
        if let Some(o) = old {
            run.report.trashed.push(trash::put(o, run.mounts)?);
        }
        // Writable for its contents while they go in; its own bits at the end of the copy.
        std::fs::DirBuilder::new().mode((it.mode & PERM) | 0o700).create(&target).map_err(|e| Error::io(&e, &target))?;
        return Ok(old.is_some());
    }
    let tmp = temp_in(dir);
    let r = temp_copy(it, &tmp, run.ctl).and_then(|()| {
        if let Some(o) = old {
            run.report.trashed.push(trash::put(o, run.mounts)?);
        }
        rename_noreplace(&tmp, &target).map_err(Halt::Fail)
    });
    if r.is_err() {
        match std::fs::remove_file(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => run.report.leftover.push((tmp.clone(), Error::io(&e, &tmp))),
        }
    }
    r.map(|()| old.is_some())
}

/// The item under the temporary name: a file in chunks (pause and cancel between two), synced, with its time. The
/// file is made with its mode, so the umask applies as for cp (a file system without modes ignores it).
fn temp_copy(it: &Item, tmp: &Path, ctl: &mut Ctl) -> Step {
    if it.kind == EntryKind::Link {
        let to = std::fs::read_link(&it.src).map_err(|e| Error::io(&e, &it.src))?;
        return std::os::unix::fs::symlink(&to, tmp).map_err(|e| Halt::Fail(Error::io(&e, tmp)));
    }
    let mut src = std::fs::File::open(&it.src).map_err(|e| Error::io(&e, &it.src))?;
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(it.mode & PERM).open(tmp).map_err(|e| Error::io(&e, tmp))?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        ctl.go()?;
        let n = src.read(&mut buf).map_err(|e| Error::io(&e, &it.src))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| Error::io(&e, tmp))?;
        ctl.update(|p| p.bytes_done += n as u64);
    }
    out.sync_all().map_err(|e| Error::io(&e, tmp))?;
    out.set_modified(it.modified).map_err(|e| Halt::Fail(Error::io(&e, tmp)))
}

impl Copied {
    /// After a whole copy across file systems: every source that was copied goes, the deepest first; a folder
    /// that keeps something not copied (skipped, left out) stays with it.
    pub(crate) fn remove_sources(&self, ctl: &mut Ctl) -> Step {
        for (it, _) in self.items.iter().zip(&self.done).rev().filter(|(_, d)| **d) {
            ctl.go()?;
            let r = if it.kind == EntryKind::Folder {
                if self.left.iter().any(|l| l.starts_with(&it.rel)) {
                    continue;
                }
                std::fs::remove_dir(&it.src)
            } else {
                std::fs::remove_file(&it.src)
            };
            r.map_err(|e| Error::io(&e, &it.src))?;
        }
        Ok(())
    }
}
