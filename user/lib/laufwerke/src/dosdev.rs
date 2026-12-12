//! Wine's drive table written from the map: one symlink `<letter>:` per drive in `<prefix>/dosdevices`, Wine's
//! own drive links of other letters and its device links `<letter>::` removed, nothing else touched (`com1`,
//! `lpt1`, ... stay). The prefix is opened folder by folder from `/` without following a link, `dosdevices`
//! likewise, and every step goes through that open folder (`/proc/self/fd/<n>/<name>`), so a link swapped in
//! anywhere on the way can never lead a write out of the prefix. A link's target is never read through or followed.
//!
//! What the table is and is not (Wine 11.22): Wine makes `c:` and `z:` (the whole Linux root) only when it
//! creates `dosdevices` itself, so after this writer ran neither comes back; its mount manager reads the drive
//! list when the prefix's wineserver starts, so the table is written before Wine starts (or after
//! `wineserver -k`), and any `DosError` stops the start. Wine's `x::` links are its guesses of a drive's raw
//! device (`d::` -> /dev/sr0); a drive of the map is a folder, never a device, so they all go. The table is no
//! sandbox: Wine still reaches every Linux path through its `\\?\unix\` names, and `d:` shows all of /data (see
//! `Map`); only the room's own sandbox can narrow that.
//!
//! Every drive's folder is checked before the first change: an existing folder reached from `/` through no link,
//! never `/` itself (Wine's `z:`) and never the system's own folders (/proc, /sys, /dev, /run but its `media/`,
//! /boot). A, B and Z cannot be in a map (`Letter::for_volumes`), and every map has C: and D: (`Map::build`).

use crate::letter::Letter;
use crate::map::{Drive, Map};
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, symlink};
use std::path::{Component, Path, PathBuf};

// linux-7.3.1/include/uapi/asm-generic/fcntl.h (x86_64 uses the generic values).
const O_DIRECTORY: i32 = 1 << 16;
const O_NOFOLLOW: i32 = 1 << 17;
const DOSDEVICES: &str = "dosdevices";
/// The system's own folders: never a drive, nor anything below them ...
const SYSTEM: [&str; 5] = ["/proc", "/sys", "/dev", "/run", "/boot"];
/// ... except the sticks' mount points below this one.
const MEDIA: &str = "/run/media";

/// What one run changed, by dosdevices name. `left` are names that look like a drive (`x:`) or a device (`x::`)
/// but are no symlink: not the map's, never touched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DosReport {
    pub made: Vec<String>,
    pub replaced: Vec<String>,
    pub removed: Vec<String>,
    pub unchanged: Vec<String>,
    pub left: Vec<OsString>,
}

#[derive(Debug)]
pub enum DosError {
    /// Relative, with a `..` step, or a symlink on the way.
    Prefix(PathBuf),
    DosdevicesIsLink(PathBuf),
    DosdevicesNotFolder(PathBuf),
    /// The map's drive name is taken by a file or folder; it is never removed.
    NotALink(String),
    /// A drive's folder that is never written as a letter.
    Target { letter: Letter, root: PathBuf, why: TargetWhy },
    Io { what: PathBuf, err: std::io::Error },
}

#[derive(Debug)]
pub enum TargetWhy {
    /// `/`: the whole Linux tree (Wine's own `z:`).
    WholeTree,
    /// One of the system's own folders or below it.
    System,
    /// Relative, or with a `..` step.
    NotPlain,
    /// A symlink on the way.
    Link,
    /// Missing, no folder, or not readable.
    Io(std::io::Error),
}

/// Why a path could not be opened as a real folder.
enum Open {
    NotPlain,
    Link,
    Io(std::io::Error),
}

enum Step {
    Make(String, PathBuf),
    Replace(String, PathBuf),
    /// A drive link of a letter the map does not have, or a device link `x::`: removed and reported.
    Remove(String),
    /// This writer's own temp link `x:.new` left by a cut run: removed, not reported.
    RemoveTemp(String),
}

/// Writes the map's drives into `prefix`'s dosdevices (made when missing); drive links of letters the map does
/// not have (Wine's `z:` to the whole Linux root among them) are removed first, so a write cut by an error never
/// leaves `z:` beside the new links. Every check is made before the first change: a refusal changes nothing.
pub fn write_dosdevices(map: &Map, prefix: &Path) -> Result<DosReport, DosError> {
    let top = open_prefix(prefix)?;
    let dd_at = fd_path(&top).join(DOSDEVICES);
    let shown = prefix.join(DOSDEVICES);
    match fs::symlink_metadata(&dd_at) {
        Ok(m) if m.file_type().is_symlink() => return Err(DosError::DosdevicesIsLink(shown)),
        Ok(m) if !m.is_dir() => return Err(DosError::DosdevicesNotFolder(shown)),
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => fs::create_dir(&dd_at).map_err(io(&shown))?,
        Err(e) => return Err(io(&shown)(e)),
    }
    let dd = open_dir(&dd_at).map_err(io(&shown))?;
    let at = fd_path(&dd);
    let mut report = DosReport::default();
    for step in plan(map, prefix, &at, &shown, &mut report)? {
        apply(&at, &shown, step, &mut report)?;
    }
    dd.sync_all().map_err(io(&shown))?;
    Ok(report)
}

/// `prefix` opened one folder at a time from `/`, none of them a link: absolute, without `..`.
fn open_prefix(prefix: &Path) -> Result<File, DosError> {
    open_real(prefix).map_err(|e| match e {
        Open::NotPlain | Open::Link => DosError::Prefix(prefix.into()),
        Open::Io(err) => DosError::Io { what: prefix.into(), err },
    })
}

/// `path` opened one folder at a time from `/` without following a link.
fn open_real(path: &Path) -> Result<File, Open> {
    if !path.is_absolute() {
        return Err(Open::NotPlain);
    }
    let mut dir = open_dir(Path::new("/")).map_err(Open::Io)?;
    for c in path.components() {
        let name = match c {
            Component::RootDir => continue,
            Component::Normal(name) => name,
            Component::CurDir | Component::ParentDir | Component::Prefix(_) => return Err(Open::NotPlain),
        };
        let at = fd_path(&dir).join(name);
        dir = match open_dir(&at) {
            Ok(f) => f,
            // The open refused; the look afterwards only names why (a link, or a missing or not a folder).
            Err(e) => match fs::symlink_metadata(&at) {
                Ok(m) if m.file_type().is_symlink() => return Err(Open::Link),
                _ => return Err(Open::Io(e)),
            },
        };
    }
    Ok(dir)
}

/// Err for a drive whose folder is never a letter (module doc).
fn check_target(d: &Drive) -> Result<(), DosError> {
    let refuse = |why| Err(DosError::Target { letter: d.letter, root: d.root.clone(), why });
    let root = d.root.as_path();
    if root == Path::new("/") {
        return refuse(TargetWhy::WholeTree);
    }
    if SYSTEM.iter().any(|s| root.starts_with(s)) && !(root.starts_with(MEDIA) && root != Path::new(MEDIA)) {
        return refuse(TargetWhy::System);
    }
    match open_real(root) {
        Ok(_) => Ok(()),
        Err(Open::NotPlain) => refuse(TargetWhy::NotPlain),
        Err(Open::Link) => refuse(TargetWhy::Link),
        Err(Open::Io(e)) => refuse(TargetWhy::Io(e)),
    }
}

/// The steps, the removals first.
fn plan(map: &Map, prefix: &Path, at: &Path, shown: &Path, report: &mut DosReport) -> Result<Vec<Step>, DosError> {
    let (mut clear, mut write) = (Vec::new(), Vec::new());
    for d in map.drives() {
        check_target(d)?;
    }
    for d in map.drives() {
        let name = d.letter.dos_name();
        let want = if d.letter == Letter::C && d.root == prefix.join("drive_c") { PathBuf::from("../drive_c") } else { d.root.clone() };
        // A temp link left by a cut run is ours; anything else under that name is refused.
        let temp = temp_name(&name);
        match fs::symlink_metadata(at.join(&temp)) {
            Ok(m) if !m.file_type().is_symlink() => return Err(DosError::NotALink(temp)),
            Ok(_) => clear.push(Step::RemoveTemp(temp)),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(io(&shown.join(&temp))(e)),
        }
        match fs::symlink_metadata(at.join(&name)) {
            Ok(m) if !m.file_type().is_symlink() => return Err(DosError::NotALink(name)),
            Ok(_) => match fs::read_link(at.join(&name)) {
                Ok(old) if old == want => report.unchanged.push(name),
                Ok(_) => write.push(Step::Replace(name, want)),
                Err(e) => return Err(io(&shown.join(&name))(e)),
            },
            Err(e) if e.kind() == ErrorKind::NotFound => write.push(Step::Make(name, want)),
            Err(e) => return Err(io(&shown.join(&name))(e)),
        }
    }
    for entry in fs::read_dir(at).map_err(io(shown))? {
        let entry = entry.map_err(io(shown))?;
        let os = entry.file_name();
        let Some(name) = os.to_str().filter(|n| is_drive_name(n) || is_device_name(n)) else { continue };
        let ours = is_drive_name(name) && name.chars().next().and_then(Letter::new).is_some_and(|l| map.root(l).is_some());
        if ours {
            continue;
        }
        if entry.file_type().map_err(io(&shown.join(name)))?.is_symlink() {
            clear.push(Step::Remove(name.into()));
        } else {
            report.left.push(os);
        }
    }
    clear.append(&mut write);
    Ok(clear)
}

fn apply(at: &Path, shown: &Path, step: Step, report: &mut DosReport) -> Result<(), DosError> {
    match step {
        Step::Make(name, want) => {
            symlink(&want, at.join(&name)).map_err(io(&shown.join(&name)))?;
            report.made.push(name);
        }
        Step::Replace(name, want) => {
            let temp = temp_name(&name);
            symlink(&want, at.join(&temp)).map_err(io(&shown.join(&temp)))?;
            fs::rename(at.join(&temp), at.join(&name)).map_err(io(&shown.join(&name)))?;
            report.replaced.push(name);
        }
        Step::Remove(name) => {
            fs::remove_file(at.join(&name)).map_err(io(&shown.join(&name)))?;
            report.removed.push(name);
        }
        Step::RemoveTemp(name) => fs::remove_file(at.join(&name)).map_err(io(&shown.join(&name)))?,
    }
    Ok(())
}

/// `x:` with x in a-z: the only names this writer ever makes (with its own temp `x:.new`).
fn is_drive_name(n: &str) -> bool {
    let b = n.as_bytes();
    b.len() == 2 && b[0].is_ascii_lowercase() && b[1] == b':'
}

/// `x::`: Wine's link to a drive's raw device; removed, never made.
fn is_device_name(n: &str) -> bool {
    n.len() == 3 && n.ends_with(':') && is_drive_name(&n[..2])
}

fn temp_name(name: &str) -> String {
    format!("{name}.new")
}

pub(crate) fn open_dir(p: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).custom_flags(O_DIRECTORY | O_NOFOLLOW).open(p)
}

/// The open folder by its fd: names below it resolve in that very folder, whatever its path now points at.
pub(crate) fn fd_path(f: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", f.as_raw_fd()))
}

fn io(what: &Path) -> impl FnOnce(std::io::Error) -> DosError + '_ {
    move |err| DosError::Io { what: what.into(), err }
}

impl fmt::Display for DosError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DosError::Prefix(p) => write!(f, "Der Wine-Ordner {} ist kein echter Ordner mit vollständigem Pfad", p.display()),
            DosError::DosdevicesIsLink(p) => write!(f, "{} ist eine Verknüpfung statt eines Ordners; die Laufwerke werden nicht geschrieben", p.display()),
            DosError::DosdevicesNotFolder(p) => write!(f, "{} ist kein Ordner; die Laufwerke werden nicht geschrieben", p.display()),
            DosError::NotALink(n) => write!(f, "In dosdevices liegt unter „{n}“ eine Datei oder ein Ordner; die Laufwerke werden nicht geschrieben"),
            DosError::Target { letter, root, why } => {
                let at = root.display();
                match why {
                    TargetWhy::WholeTree => write!(f, "{letter} wäre das ganze Linux-System ({at}); das wird nie ein Laufwerk"),
                    TargetWhy::System => write!(f, "{letter} wäre der Systemordner {at}; der wird nie ein Laufwerk"),
                    TargetWhy::NotPlain => write!(f, "{letter}: {at} ist kein vollständiger Pfad ohne „..“"),
                    TargetWhy::Link => write!(f, "{letter}: {at} wird über eine Verknüpfung erreicht; die Laufwerke werden nicht geschrieben"),
                    TargetWhy::Io(e) => write!(f, "{letter}: der Ordner {at} lässt sich nicht öffnen ({e})"),
                }
            }
            DosError::Io { what, err } => write!(f, "{}: {err}", what.display()),
        }
    }
}
