//! Delete goes to the Papierkorb exactly as BitsOS's trash works (PLAN K6, plan/spec/assistent-eins/eins-c.md §2):
//! the kernel moves a removal by a process of a tree into `<fs>/.papierkorb/<id>/`, on the file systems that keep
//! their files (ext4, vfat). The file view runs outside any tree, so the name is removed by a child that enters a
//! fresh tree of its own (the papierkorb crate, the remover the assistant's `loeschen` runs as well), and `bits
//! papierkorb` lists and restores the entry. Where the kernel keeps no Papierkorb (tmpfs, a kernel without the
//! node) nothing is removed: the job stops with a plain line. Where the kernel should have kept an entry and none
//! is there, the job stops too and says so, before a replace puts the new file under the old name. That stop comes
//! after the removal, so the old name is gone then: no call asks the kernel beforehand, and a probe removal would
//! leave an entry of its own in the person's Papierkorb. `check` holds the kernel's rule instead (crates/vfs/src/
//! trash `applies`: ext4 or vfat where the name's folder lies, the node there).

use crate::error::{Error, Kind, Result};
use crate::fsinfo::{Fs, Mounts, resolved};
use papierkorb::{FOLDER, Refused};
use std::path::{Path, PathBuf};

/// What the Papierkorb's list names the file view's removals by instead of `rm` (Georg 27.11.).
pub const ORIGIN: &str = "Dateiansicht";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trashed {
    pub original: PathBuf,
    /// The entry's folder; None when the kernel removed the name without an entry (a further name of a file
    /// whose data stays under its other names).
    pub entry: Option<PathBuf>,
}

/// The path as it is removed (its folder resolved, its own name kept: a link is removed, not its target) and its
/// file system (its folder's, where the name is), or why nothing removes it, into the Papierkorb or for good: it
/// lies in a Papierkorb, or a file system is mounted there.
pub(crate) fn locate(path: &Path, mounts: &Mounts) -> Result<(PathBuf, Fs)> {
    let real = resolved(path)?;
    let fs = mounts.fs_of(real.parent().unwrap_or(Path::new("/")))?;
    if real.components().any(|c| c.as_os_str() == FOLDER) {
        return Err(Error::new(Kind::InTrash, &real));
    }
    if real == fs.point || mounts.is_point(&real) {
        return Err(Error::new(Kind::MountPoint, &real));
    }
    Ok((real, fs))
}

/// Why the Papierkorb cannot take `real` on `fs`: the file system keeps none (the delete may then ask for good,
/// `forever`), or the kernel has no Papierkorb (nothing is offered).
pub(crate) fn keeps(real: &Path, fs: &Fs) -> Result<()> {
    if !fs.has_trash() {
        let why = format!("Auf diesem Laufwerk ({}) gibt es keinen Papierkorb; nichts wurde gelöscht oder ersetzt.", fs.fstype);
        return Err(Error::new(Kind::NoTrash(why), real));
    }
    if !papierkorb::kernel_keeps() {
        let why = "Dieses System hat keinen Papierkorb von BitsOS; nichts wurde gelöscht oder ersetzt.".to_string();
        return Err(Error::new(Kind::NoTrash(why), real));
    }
    Ok(())
}

/// The path as it is removed and its file system, or why it cannot go to the Papierkorb.
pub fn check(path: &Path, mounts: &Mounts) -> Result<(PathBuf, Fs)> {
    let (real, fs) = locate(path, mounts)?;
    keeps(&real, &fs)?;
    Ok((real, fs))
}

/// Moves `path` (a file, a link or a whole folder) into the Papierkorb of its file system.
pub fn put(path: &Path, mounts: &Mounts) -> Result<Trashed> {
    let (real, fs) = check(path, mounts)?;
    let kept = papierkorb::kept(&std::fs::symlink_metadata(&real).map_err(|e| Error::io(&e, &real))?);
    let pid = papierkorb::remove_as(&real, ORIGIN).map_err(|r| match r {
        Refused::Tree => Error::new(Kind::Remove("der Papierkorb ließ sich nicht öffnen; nichts wurde gelöscht".into()), &real),
        Refused::Spawn(e) => Error::io(&e, &real),
        Refused::Rm(said) => Error::new(Kind::Remove(said), &real),
    })?;
    match std::fs::symlink_metadata(&real) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => return Err(Error::new(Kind::Remove("es ist noch da".into()), &real)),
        Err(e) => return Err(Error::io(&e, &real)),
    }
    let found = papierkorb::entry_of(&fs.point, pid, &real);
    match (found.entry, found.unreadable.first()) {
        (Some(e), _) => Ok(Trashed { entry: Some(e.dir), original: real }),
        (None, Some((at, _))) => Err(Error::new(Kind::Unreadable("Ein Eintrag des Papierkorbs ist nicht lesbar.".into()), at)),
        // The kernel should have kept it: the removal was not undoable, said instead of reported as done.
        (None, None) if kept => Err(Error::new(Kind::Remove("es ist weg, aber nicht im Papierkorb gelandet".into()), &real)),
        (None, None) => Ok(Trashed { entry: None, original: real }),
    }
}
