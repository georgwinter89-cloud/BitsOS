//! The mount table as the map reads it: `/proc/self/mountinfo` (linux-7.3.1/fs/proc_namespace.c
//! `show_mountinfo` :135, BitsOS's port crates/vfs/src/mountinfo.rs), read on demand; the map mounts nothing.
//! Line: `id parent maj:min root point opts [tags] - fstype source superopts`, paths escaped by `mangle`
//! (`\NNN` octal for space, tab, newline, backslash, and '#' in type and source).

use crate::Layout;
use crate::letter::DriveId;
use std::ffi::OsString;
use std::fmt;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

/// File systems that live on a stick or a disk (the pseudo ones never get a letter). `fuseblk` is how Linux shows
/// ntfs-3g and exfat-fuse sticks; BitsOS has no FUSE today, the name is here so such a stick is not lost later.
const DISK_FS: [&str; 15] =
    ["ext4", "ext3", "ext2", "vfat", "msdos", "exfat", "btrfs", "xfs", "ntfs3", "ntfs", "f2fs", "iso9660", "udf", "hfsplus", "fuseblk"];

/// One line of mountinfo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    /// The file system's device (major, minor): one per super block, shared by its binds and subvolumes.
    pub dev: (u32, u32),
    /// The mounted folder inside its file system: `/` for a whole volume, a folder for a bind, `/@home` for a
    /// btrfs subvolume.
    pub root: PathBuf,
    pub point: PathBuf,
    pub fstype: String,
    pub source: OsString,
}

/// A mounted stick or disk that may get a letter. `id` is what keeps its letter and `label` the name the file
/// system gives itself (a FAT volume label), shown before the letter (Georg 27.11.); the mount table carries
/// neither, the kernel's `/sys/class/block/<dev>/{id,label}` both (`with_ids`). A volume without an id gets no
/// letter (never a guess from the device name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub mount: PathBuf,
    pub fstype: String,
    pub source: OsString,
    pub id: Option<DriveId>,
    pub label: Option<String>,
}

#[derive(Debug)]
pub enum MountsError {
    Read { path: PathBuf, err: std::io::Error },
    Line { path: PathBuf, line: usize, why: &'static str },
    /// A kernel's id file that is not blkid's form of the id.
    Id { path: PathBuf, text: String },
}

/// File systems whose id the kernel publishes as a FAT serial (blkid's vfat UUID, `1A2B-3C4D`).
const FAT_FS: [&str; 2] = ["vfat", "msdos"];

/// Every line, or the first line not understood (its number and why): a damaged table is never read in part.
pub fn parse_mountinfo(text: &[u8]) -> Result<Vec<Mount>, (usize, &'static str)> {
    let body = match text {
        [] => return Ok(Vec::new()),
        [body @ .., b'\n'] => body,
        body => body,
    };
    body.split(|b| *b == b'\n').enumerate().map(|(i, line)| parse_line(line).map_err(|why| (i + 1, why))).collect()
}

fn parse_line(line: &[u8]) -> Result<Mount, &'static str> {
    let f: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
    let sep = f.iter().position(|w| *w == b"-").ok_or("no \" - \" separator")?;
    if sep < 6 || f.len() != sep + 4 {
        return Err("wrong number of fields");
    }
    let number = |w: &[u8]| std::str::from_utf8(w).ok().and_then(|s| s.parse::<u64>().ok());
    number(f[0]).ok_or("mount id is not a number")?;
    number(f[1]).ok_or("parent id is not a number")?;
    let part = |w: &[u8]| std::str::from_utf8(w).ok().and_then(|s| s.parse::<u32>().ok());
    let dev = match f[2].split(|b| *b == b':').map(part).collect::<Option<Vec<_>>>().as_deref() {
        Some(&[major, minor]) => (major, minor),
        _ => return Err("device is not major:minor"),
    };
    let path = |w: &[u8]| -> Result<PathBuf, &'static str> {
        let p = PathBuf::from(OsString::from_vec(unescape(w)?));
        if p.is_absolute() { Ok(p) } else { Err("path is not absolute") }
    };
    let fstype = String::from_utf8(unescape(f[sep + 1])?).map_err(|_| "file system type is not text")?;
    Ok(Mount { dev, root: path(f[3])?, point: path(f[4])?, fstype, source: OsString::from_vec(unescape(f[sep + 2])?) })
}

/// Undoes `mangle`: `\NNN` with three octal digits; any other backslash is a damaged line.
fn unescape(w: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::with_capacity(w.len());
    let mut i = 0;
    while i < w.len() {
        if w[i] != b'\\' {
            out.push(w[i]);
            i += 1;
            continue;
        }
        let d = w.get(i + 1..i + 4).filter(|d| d.iter().all(|c| (b'0'..=b'7').contains(c))).ok_or("bad escape")?;
        let v = d.iter().fold(0u32, |a, c| a * 8 + u32::from(c - b'0'));
        out.push(u8::try_from(v).map_err(|_| "bad escape")?);
        i += 4;
    }
    Ok(out)
}

/// The volumes that may get letters, in mount order: one per mount point (a later mount over an earlier one is
/// the one seen), one per file system (its first visible mount; a later mount of the same device is a bind or a
/// second mount of a volume that already has its place), disk file systems only, the layout's `not_drives` left
/// out. The device decides, not the root field: a btrfs subvolume's root is `/@x`, a bind's may be `/`. A file
/// system whose first mount is one of `not_drives` (the system disk, /data) gets no letter through a later bind
/// either. Ids and labels are not known here (None).
pub fn volumes(mounts: &[Mount], layout: &Layout) -> Vec<Volume> {
    let mut seen: Vec<&Mount> = Vec::new();
    for m in mounts {
        seen.retain(|s| s.point != m.point);
        seen.push(m);
    }
    let mut devs = Vec::new();
    seen.retain(|m| {
        let first = !devs.contains(&m.dev);
        devs.push(m.dev);
        first
    });
    seen.into_iter()
        .filter(|m| DISK_FS.contains(&m.fstype.as_str()))
        .filter(|m| !layout.not_drives.contains(&m.point))
        .map(|m| Volume { mount: m.point.clone(), fstype: m.fstype.clone(), source: m.source.clone(), id: None, label: None })
        .collect()
}

/// One fact file of a device below `<sys>/class/block`: None when the kernel shows none (no such file, or an
/// empty line: the file system has no label or id).
fn fact(path: &Path) -> Result<Option<String>, MountsError> {
    match std::fs::read(path) {
        Ok(b) => {
            let t = String::from_utf8_lossy(&b).into_owned();
            let t = t.strip_suffix('\n').unwrap_or(&t);
            Ok((!t.is_empty()).then(|| t.to_string()))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(MountsError::Read { path: path.into(), err }),
    }
}

/// Each FAT volume's id and label from the kernel (`<sys>/class/block/<dev>/{id,label}` for a volume mounted
/// from `/dev/<dev>`, BitsOS's crates/syscall/src/procfs/sys_class_block.rs). Other file systems keep None.
pub fn with_ids(mut volumes: Vec<Volume>, sys: &Path) -> Result<Vec<Volume>, MountsError> {
    for v in volumes.iter_mut().filter(|v| FAT_FS.contains(&v.fstype.as_str())) {
        let Some(dev) = v.source.to_str().and_then(|s| s.strip_prefix("/dev/")).filter(|d| !d.is_empty() && !d.contains('/') && *d != "." && *d != "..") else {
            continue;
        };
        let at = sys.join("class/block").join(dev);
        if let Some(text) = fact(&at.join("id"))? {
            let id = DriveId::parse("fat", &text).ok_or_else(|| MountsError::Id { path: at.join("id"), text: text.clone() })?;
            v.id = Some(id);
            v.label = fact(&at.join("label"))?;
        }
    }
    Ok(volumes)
}

/// `volumes` of the mountinfo file at `path` (the caller passes `/proc/self/mountinfo`), with the kernel's ids and
/// labels from `/sys`.
pub fn read_volumes(path: &Path, layout: &Layout) -> Result<Vec<Volume>, MountsError> {
    read_volumes_in(path, Path::new("/sys"), layout)
}

/// `read_volumes` with the ids from the sysfs at `sys` (`laufwerke --sys`).
pub fn read_volumes_in(path: &Path, sys: &Path, layout: &Layout) -> Result<Vec<Volume>, MountsError> {
    let text = std::fs::read(path).map_err(|err| MountsError::Read { path: path.into(), err })?;
    let mounts = parse_mountinfo(&text).map_err(|(line, why)| MountsError::Line { path: path.into(), line, why })?;
    with_ids(volumes(&mounts, layout), sys)
}

impl fmt::Display for MountsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MountsError::Read { path, err } => write!(f, "{} ist nicht lesbar: {err}", path.display()),
            MountsError::Line { path, line, why } => write!(f, "{} Zeile {line} ist nicht lesbar ({why})", path.display()),
            MountsError::Id { path, text } => write!(f, "{} ist keine Kennung eines FAT-Sticks: {text:?}", path.display()),
        }
    }
}
