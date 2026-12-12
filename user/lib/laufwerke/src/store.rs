//! The letters file on /data: read strictly (only a missing file means "no letters yet"; anything else not
//! understood stops with an error naming the file and the line, and nothing is written after it), written
//! atomically (a temp file in the same folder, synced, renamed over, the folder synced). Every write holds the
//! lock file beside it (flock) from the read to the rename, so two starts at once never give one letter twice or
//! lose one; readers need no lock, the rename shows them the old file or the new one. The folder is opened without
//! following a link and every write goes through that open folder (as dosdevices does): a link put in the
//! folder's place is refused, never written through.

use crate::dosdev::{fd_path, open_dir};
use crate::letters::{LineWhy, Letters, MAX_TEXT, NoFreeLetter};
use crate::map::{Built, Map};
use crate::mounts::Volume;
use crate::Layout;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum StoreError {
    Read { path: PathBuf, err: std::io::Error },
    NotText { path: PathBuf },
    /// Longer than a letters file can be: damaged, and not read on.
    TooLarge { path: PathBuf },
    Damaged { path: PathBuf, line: usize, why: LineWhy },
    /// A write step failed; `also` is the failed removal of the temp file after it.
    Write { path: PathBuf, err: std::io::Error, also: Option<std::io::Error> },
    Full { path: PathBuf },
    /// The letters file's folder is a symlink.
    FolderIsLink { path: PathBuf },
}

// linux-7.3.1/include/uapi/asm-generic/fcntl.h.
const O_NOFOLLOW: i32 = 1 << 17;

/// The letters file's folder, open, and its lock, held until dropped.
struct Held {
    dir: File,
    _lock: File,
}

impl Held {
    /// `name` in the open folder, whatever the folder's path points at now.
    fn at(&self, name: &OsStr) -> PathBuf {
        fd_path(&self.dir).join(name)
    }
}

pub fn load(path: &Path) -> Result<Letters, StoreError> {
    read_at(path, path)
}

/// The letters file opened at `at`, named `path` in errors.
fn read_at(at: &Path, path: &Path) -> Result<Letters, StoreError> {
    let rerr = |err| StoreError::Read { path: path.into(), err };
    let file = match File::open(at) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Letters::default()),
        Err(err) => return Err(rerr(err)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_TEXT as u64 + 1).read_to_end(&mut bytes).map_err(rerr)?;
    if bytes.len() > MAX_TEXT {
        return Err(StoreError::TooLarge { path: path.into() });
    }
    let text = String::from_utf8(bytes).map_err(|_| StoreError::NotText { path: path.into() })?;
    Letters::parse(&text).map_err(|e| StoreError::Damaged { path: path.into(), line: e.line, why: e.why })
}

/// Writes `letters` to `path`, its folder made when missing. A crash leaves the old file or the new one, never a
/// part.
pub fn save(path: &Path, letters: &Letters) -> Result<(), StoreError> {
    let held = lock(path)?;
    write_locked(&held, path, letters)
}

/// The map of `volumes`: the letters file read, a letter given to every volume with an id that has none yet,
/// the file written only when a letter was given. A damaged file or no free letter stops before any write.
pub fn remember(layout: &Layout, volumes: &[Volume]) -> Result<Built, StoreError> {
    let path = &layout.letters_file;
    let held = lock(path)?;
    let mut letters = read_at(&held.at(file_name(path)?), path)?;
    let mut given = false;
    for id in volumes.iter().filter_map(|v| v.id.as_ref()) {
        let (_, new) = letters.assign(id).map_err(|NoFreeLetter| StoreError::Full { path: path.clone() })?;
        given |= new;
    }
    if given {
        write_locked(&held, path, &letters)?;
    }
    Ok(Map::build(layout, &letters, volumes))
}

/// The lock file of the letters file at `path`: `<name>.lock` in the same folder.
pub(crate) fn lock_path(path: &Path) -> Option<PathBuf> {
    let mut name = OsString::from(path.file_name()?);
    name.push(".lock");
    Some(path.with_file_name(name))
}

/// The letters file's folder (made when missing, never a link) and its lock.
fn lock(path: &Path) -> Result<Held, StoreError> {
    let dir = folder(path)?;
    fs::create_dir_all(dir).map_err(werr(dir))?;
    let open = open_dir(dir).map_err(|e| match fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_symlink() => StoreError::FolderIsLink { path: dir.into() },
        _ => werr(dir)(e),
    })?;
    let name = lock_path(path).ok_or_else(|| werr(path)(ErrorKind::InvalidInput.into()))?;
    let shown = name.as_path();
    let at = fd_path(&open).join(file_name(shown)?);
    let f = OpenOptions::new().write(true).create(true).truncate(false).mode(0o644).custom_flags(O_NOFOLLOW).open(&at).map_err(werr(shown))?;
    f.lock().map_err(werr(shown))?;
    Ok(Held { dir: open, _lock: f })
}

fn folder(path: &Path) -> Result<&Path, StoreError> {
    path.parent().filter(|d| !d.as_os_str().is_empty()).ok_or_else(|| werr(path)(ErrorKind::InvalidInput.into()))
}

fn file_name(path: &Path) -> Result<&OsStr, StoreError> {
    path.file_name().ok_or_else(|| werr(path)(ErrorKind::InvalidInput.into()))
}

/// The write itself, through the held folder; the lock makes the temp name this writer's alone.
fn write_locked(held: &Held, path: &Path, letters: &Letters) -> Result<(), StoreError> {
    let dir = folder(path)?;
    let mut name = file_name(path)?.to_os_string();
    name.push(".new");
    let shown_tmp = dir.join(&name);
    let (tmp, target) = (held.at(&name), held.at(file_name(path)?));
    // A temp file left by a crash is ours; create_new below then refuses anything that is not gone.
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(werr(&shown_tmp)(e)),
        _ => {}
    }
    let write = || -> std::io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp)?;
        f.write_all(letters.render().as_bytes())?;
        f.sync_all()
    };
    if let Err(err) = write().and_then(|_| fs::rename(&tmp, &target)) {
        let also = match fs::remove_file(&tmp) {
            Err(e) if e.kind() != ErrorKind::NotFound => Some(e),
            _ => None,
        };
        return Err(StoreError::Write { path: path.into(), err, also });
    }
    held.dir.sync_all().map_err(werr(dir))
}

fn werr(p: &Path) -> impl FnOnce(std::io::Error) -> StoreError + '_ {
    move |err| StoreError::Write { path: p.into(), err, also: None }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Read { path, err } => write!(f, "Die Laufwerksliste {} ist nicht lesbar: {err}", path.display()),
            StoreError::NotText { path } => write!(f, "Die Laufwerksliste {} ist beschädigt: kein Text", path.display()),
            StoreError::TooLarge { path } => write!(f, "Die Laufwerksliste {} ist beschädigt: zu groß für eine Laufwerksliste", path.display()),
            StoreError::Damaged { path, line, why } => write!(f, "Die Laufwerksliste {} ist beschädigt, Zeile {line}: {why}", path.display()),
            StoreError::Write { path, err, also } => {
                write!(f, "{} konnte nicht geschrieben werden: {err}", path.display())?;
                match also {
                    Some(e) => write!(f, " (die Zwischendatei bleibt liegen: {e})"),
                    None => Ok(()),
                }
            }
            StoreError::FolderIsLink { path } => write!(f, "Der Ordner der Laufwerksliste {} ist eine Verknüpfung; die Liste wird nicht geschrieben", path.display()),
            StoreError::Full { path } => write!(f, "Alle Laufwerksbuchstaben E: bis Y: sind vergeben ({})", path.display()),
        }
    }
}
