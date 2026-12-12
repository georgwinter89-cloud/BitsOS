//! Move as Linux file managers do it: inside one file system rename(2) (a folder meeting a folder is merged name by
//! name), across file systems a copy (copy.rs) and then the removal of the sources only after the whole copy
//! succeeded. A source is taken as rename(2) takes it: a link is moved, not what it leads to.

use crate::copy::{Names, Run, Step, children, conflict, copy_items, decide, into_itself, lies_in, real};
use crate::error::{Error, Kind, errno};
use crate::fsinfo::{Fs, resolved};
use crate::job::{Halt, Phase};
use crate::ops::rename_noreplace;
use crate::room::RoomKind;
use crate::trash;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Moves `sources` into `to`.
pub(crate) fn mv(sources: &[PathBuf], to: &Path, run: &mut Run) -> Step {
    let fs = run.mounts.fs_of(to)?;
    let to_real = real(to)?;
    let to_dev = std::fs::metadata(&to_real).map_err(|e| Error::io(&e, to))?.dev();
    for s in sources {
        into_itself(s, &to_real)?;
        if run.mounts.is_point(&resolved(s)?) {
            return Err(Halt::Fail(Error::new(Kind::MountPoint, s)));
        }
    }
    run.ctl.update(|p| {
        p.items_total += sources.len() as u64;
        p.phase = Phase::Working;
    });
    let mut names = Names::new(fs.fold());
    let mut across: Vec<(PathBuf, PathBuf)> = Vec::new();
    for s in sources {
        run.ctl.go()?;
        run.ctl.update(|p| p.current = Some(s.clone()));
        let dev = std::fs::symlink_metadata(s).map_err(|e| Error::io(&e, s))?.dev();
        let placed = if dev == to_dev { move_one(s, to, &fs, &mut names, &mut across, run)? } else { Placed::Across };
        match placed {
            // The copy across counts it among its own items.
            Placed::Across => {
                across.push((s.clone(), to.to_path_buf()));
                run.ctl.update(|p| p.items_total -= 1);
            }
            Placed::Made(made) => {
                run.report.made.push(made);
                run.ctl.update(|p| p.items_done += 1);
            }
            Placed::Skipped => run.ctl.update(|p| p.items_done += 1),
        }
    }
    let mut targets: Vec<PathBuf> = across.iter().map(|(_, t)| t.clone()).collect();
    targets.sort();
    targets.dedup();
    for t in targets {
        let group: Vec<PathBuf> = across.iter().filter(|(_, d)| *d == t).map(|(s, _)| s.clone()).collect();
        // No source of the copy across lies in its target folder (`move_one` keeps such a one where it is).
        copy_items(&group, &t, RoomKind::BitsOs, run)?.remove_sources(run.ctl)?;
    }
    Ok(())
}

/// Where a move put one source.
enum Placed {
    Made(PathBuf),
    /// Skipped by the person, or left out with its reason in the report.
    Skipped,
    /// On another file system (or another mount of it): for the copy across.
    Across,
}

/// One rename into `to_dir`. A part of a merged folder that has to go across is added to `across` itself.
fn move_one(src: &Path, to_dir: &Path, fs: &Fs, names: &mut Names, across: &mut Vec<(PathBuf, PathBuf)>, run: &mut Run) -> std::result::Result<Placed, Halt> {
    let name = src.file_name().ok_or_else(|| Error::new(Kind::MountPoint, src))?;
    if lies_in(src, &real(to_dir)?)? {
        return Ok(Placed::Made(src.to_path_buf()));
    }
    if let Some(why) = fs.refuses(name) {
        run.report.left_out.push(Error::new(Kind::NameInvalid(why), src));
        return Ok(Placed::Skipped);
    }
    let target = to_dir.join(name);
    if let Some(actual) = names.find(to_dir, name)? {
        let at = to_dir.join(&actual);
        let both_dirs = std::fs::symlink_metadata(src).map_err(|e| Error::io(&e, src))?.is_dir() && std::fs::symlink_metadata(&at).map_err(|e| Error::io(&e, &at))?.is_dir();
        if both_dirs {
            for c in children(src)? {
                run.ctl.go()?;
                let child = src.join(&c);
                if let Placed::Across = move_one(&child, &at, fs, names, across, run)? {
                    across.push((child, at.clone()));
                }
            }
            return match std::fs::remove_dir(src) {
                Ok(()) => Ok(Placed::Made(at)),
                // Something stayed (skipped, or left for the copy across): the folder stays with it.
                Err(e) if e.raw_os_error() == Some(errno::ENOTEMPTY) => Ok(Placed::Made(at)),
                Err(e) => Err(Halt::Fail(Error::io(&e, src))),
            };
        }
        let Some(old) = decide(run, conflict(src, &at, name, &actual, fs, run.mounts)?)? else { return Ok(Placed::Skipped) };
        run.report.trashed.push(trash::put(&old, run.mounts)?);
        names.set(to_dir, &actual, false)?;
    }
    match rename_noreplace(src, &target) {
        Ok(()) => {
            names.set(to_dir, name, true)?;
            Ok(Placed::Made(target))
        }
        Err(e) if e.kind == Kind::Other(errno::EXDEV) => Ok(Placed::Across),
        Err(e) => Err(Halt::Fail(e)),
    }
}
