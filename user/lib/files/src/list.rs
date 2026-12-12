//! A folder's listing: every entry with its name exactly as stored, hidden ones counted and left out unless the
//! person chose "show hidden", sorted as the view asks.

use crate::entry::Entry;
use crate::error::{Error, Result};
use crate::name::Name;
use crate::room::Room;
use crate::sort::{Order, sort};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    /// Hidden entries left out (0 when they are shown).
    pub hidden: usize,
    /// Entries that could not be looked at (gone between the read and the look are not among them).
    pub unreadable: Vec<(Name, Error)>,
}

pub fn list(dir: &Path, room: &Room, show_hidden: bool, order: Order) -> Result<Listing> {
    let rd = std::fs::read_dir(dir).map_err(|e| Error::io(&e, dir))?;
    let (mut entries, mut unreadable, mut hidden) = (Vec::new(), Vec::new(), 0);
    for item in rd {
        let item = item.map_err(|e| Error::io(&e, dir))?;
        let name = item.file_name();
        match Entry::read(dir, &name, room) {
            Ok(e) if e.hidden && !show_hidden => hidden += 1,
            Ok(e) => entries.push(e),
            // Removed between the folder's read and the look: not there any more.
            Err(e) if e.kind == crate::Kind::NotFound => {}
            Err(e) => unreadable.push((Name::new(&name), e)),
        }
    }
    sort(&mut entries, order, room.kind());
    Ok(Listing { dir: dir.to_path_buf(), entries, hidden, unreadable })
}
