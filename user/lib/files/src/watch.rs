//! The watch of the open folder (inotify, real on V2 since FS-14): the listing follows changes made elsewhere. The
//! view polls `fd` in its event loop and calls `changes` when it is readable; each change names the entry, which
//! the view reads again with `Entry::read` (or drops). A queue overflow asks for a whole new listing; the folder
//! itself gone or moved away ends the watch. The kernel's Papierkorb sends IN_DELETE for a name it keeps, as
//! Linux would for the removal.

use crate::error::{Error, Result};
use inotify::{EventMask, Inotify, WatchMask};
use std::ffi::OsString;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// A new name (made, or moved in).
    Added(OsString),
    /// A name that went (removed, or moved out).
    Removed(OsString),
    /// An entry's contents or attributes changed.
    Changed(OsString),
    /// Events were lost: read the whole folder again.
    Relist,
    /// The folder itself was removed or moved away.
    Gone,
}

pub struct Watch {
    dir: PathBuf,
    ino: Inotify,
    buf: Vec<u8>,
}

fn mask() -> WatchMask {
    WatchMask::CREATE
        | WatchMask::DELETE
        | WatchMask::MOVED_FROM
        | WatchMask::MOVED_TO
        | WatchMask::CLOSE_WRITE
        | WatchMask::ATTRIB
        | WatchMask::DELETE_SELF
        | WatchMask::MOVE_SELF
        | WatchMask::ONLYDIR
}

impl Watch {
    pub fn open(dir: &Path) -> Result<Watch> {
        let ino = Inotify::init().map_err(|e| Error::io(&e, dir))?;
        ino.watches().add(dir, mask()).map_err(|e| Error::io(&e, dir))?;
        Ok(Watch { dir: dir.to_path_buf(), ino, buf: vec![0; 64 * 1024] })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// What has changed since the last call (empty when nothing has: the descriptor never blocks).
    pub fn changes(&mut self) -> Result<Vec<Change>> {
        let mut out = Vec::new();
        loop {
            let events = match self.ino.read_events(&mut self.buf) {
                Ok(ev) => ev,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(out),
                Err(e) => return Err(Error::io(&e, &self.dir)),
            };
            for ev in events {
                let name = ev.name.map(|n| n.to_os_string());
                let m = ev.mask;
                let c = if m.contains(EventMask::Q_OVERFLOW) {
                    Some(Change::Relist)
                } else if m.intersects(EventMask::DELETE_SELF | EventMask::MOVE_SELF | EventMask::IGNORED) {
                    Some(Change::Gone)
                } else if let Some(n) = name {
                    if m.intersects(EventMask::CREATE | EventMask::MOVED_TO) {
                        Some(Change::Added(n))
                    } else if m.intersects(EventMask::DELETE | EventMask::MOVED_FROM) {
                        Some(Change::Removed(n))
                    } else {
                        Some(Change::Changed(n))
                    }
                } else {
                    // The folder's own attributes: nothing in the listing changes.
                    None
                };
                out.extend(c);
            }
        }
    }
}

impl AsFd for Watch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.ino.as_fd()
    }
}
