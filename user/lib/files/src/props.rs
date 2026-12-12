//! "Eigenschaften": name, type, location (the Windows form in a Windows room), size, and the times it was created,
//! changed and last read. A folder's size is counted by a job (`Op::Size`), not here.

use crate::entry::{Entry, Kind};
use crate::error::{Error, Result};
use crate::room::{Location, Room};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Properties {
    pub entry: Entry,
    /// The folder it lies in.
    pub location: Location,
    /// Where a link points (as stored in the link).
    pub link_to: Option<PathBuf>,
    /// statx's birth time; None where the file system keeps none.
    pub created: Option<SystemTime>,
    pub modified: SystemTime,
    pub accessed: SystemTime,
}

pub fn properties(path: &Path, room: &Room) -> Result<Properties> {
    let dir = path.parent().unwrap_or(Path::new("/"));
    let name = path.file_name().unwrap_or(path.as_os_str());
    let entry = Entry::read(dir, name, room)?;
    let m = std::fs::symlink_metadata(path).map_err(|e| Error::io(&e, path))?;
    // Rust's std reads the birth time only on glibc; usys asks statx itself (also for a static musl program).
    let born = usys::statx::birth_time(path.as_os_str()).map_err(|e| Error::io(&std::io::Error::from_raw_os_error(e.0), path))?;
    let created = born.map(|s| if s >= 0 { UNIX_EPOCH + Duration::from_secs(s.unsigned_abs()) } else { UNIX_EPOCH - Duration::from_secs(s.unsigned_abs()) });
    let link_to = if entry.kind == Kind::Link { Some(std::fs::read_link(path).map_err(|e| Error::io(&e, path))?) } else { None };
    Ok(Properties {
        location: room.location(dir),
        link_to,
        created,
        modified: entry.modified,
        accessed: m.accessed().map_err(|e| Error::io(&e, path))?,
        entry,
    })
}
