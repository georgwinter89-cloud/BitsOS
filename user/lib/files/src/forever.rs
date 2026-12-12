//! Deleting for good where no Papierkorb is (Georg 27.11.): a delete (`Op::Delete`) never destroys; the names on
//! a file system that keeps no Papierkorb (tmpfs: /tmp) come back in its report (`Report::forever`), the view asks
//! "Endgültig löschen?" as Explorer asks for a drive without a recycle bin, and only its yes starts this
//! operation. It refuses what has a Papierkorb (that goes there), what lies in one and a mount point, as the
//! delete does, also a file system mounted deep inside a folder (before anything goes), and removes as
//! `rm -r --one-file-system` does: a link is removed, never what it leads to; a folder from the deepest name up,
//! with pause and cancel between two names. Unlike rm, which skips a folder on another file system and goes on, a
//! file system found anywhere below refuses the whole delete before anything goes.

use crate::copy::{Step, children};
use crate::error::{Error, Kind, Result};
use crate::fsinfo::Mounts;
use crate::job::{Ctl, Phase, Report};
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The name as it is removed, or why it is not removed for good.
fn check(path: &Path, mounts: &Mounts) -> Result<PathBuf> {
    let (real, fs) = crate::trash::locate(path, mounts)?;
    if fs.has_trash() {
        return Err(Error::new(Kind::HasTrash, &real));
    }
    Ok(real)
}

pub(crate) fn delete(paths: &[PathBuf], mounts: &Mounts, ctl: &mut Ctl, report: &mut Report) -> Step {
    // Every name is checked before the first goes, down to the last folder: a refusal deletes nothing.
    let mut real = Vec::with_capacity(paths.len());
    for p in paths {
        let r = check(p, mounts)?;
        let dev = std::fs::symlink_metadata(&r).map_err(|e| Error::io(&e, &r))?.dev();
        real.push((r, dev));
    }
    for (path, dev) in &real {
        walk(path, *dev, mounts, ctl, false)?;
    }
    ctl.update(|p| {
        p.items_total = real.len() as u64;
        p.phase = Phase::Working;
    });
    for (path, dev) in real {
        ctl.update(|p| p.current = Some(path.clone()));
        walk(&path, dev, mounts, ctl, true)?;
        report.destroyed.push(path);
        ctl.update(|p| p.items_done += 1);
    }
    Ok(())
}

/// Goes through `path` without following a link, a folder from the deepest name up, and removes each name when
/// `remove`. A folder on another file system than the name's (`dev`) or where one is mounted stops it: `rm -r`
/// would empty that file system, which only its `--one-file-system` prevents. The first walk removes nothing, so
/// such a folder deep inside stops the delete before the first name goes; the second still holds the rule for a
/// file system mounted in between.
fn walk(path: &Path, dev: u64, mounts: &Mounts, ctl: &mut Ctl, remove: bool) -> Step {
    ctl.go()?;
    let m = std::fs::symlink_metadata(path).map_err(|e| Error::io(&e, path))?;
    if !m.is_dir() {
        return if remove { std::fs::remove_file(path).map_err(|e| Error::io(&e, path).into()) } else { Ok(()) };
    }
    own(path, &m, dev, mounts)?;
    for c in children(path)? {
        walk(&path.join(c), dev, mounts, ctl, remove)?;
    }
    if remove { std::fs::remove_dir(path).map_err(|e| Error::io(&e, path).into()) } else { Ok(()) }
}

/// Whether the folder `path` belongs to the file system `dev` of the name being deleted.
fn own(path: &Path, m: &Metadata, dev: u64, mounts: &Mounts) -> Result<()> {
    if m.dev() != dev || mounts.is_point(path) {
        return Err(Error::new(Kind::MountPoint, path));
    }
    Ok(())
}
