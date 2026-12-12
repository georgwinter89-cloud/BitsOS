//! The room the file view shows a folder in: a BitsOS room (Linux paths) or a Windows room (drive letters, the
//! drive map's hidden folders). The kind is the workspace's (bitscomp's `RoomKind`); the map is laufwerke's.

use laufwerke::{Map, PathError};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Room {
    BitsOs,
    Windows(Map),
}

/// What the room's kind decides in the engine (Georg 27.11.): a copy into its own folder (Explorer's "Name -
/// Kopie" in a Windows room, refused as cp refuses it in a BitsOS room) and where the folders go when names are
/// sorted descending (last as in Explorer, first as in Dolphin). The caller says it; a job carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomKind {
    BitsOs,
    Windows,
}

/// Where something lies, both ways: the Linux path always, the Windows form in a Windows room (or why it has
/// none: a name Windows cannot carry, a folder on no drive). The view decides how to show a path without a
/// Windows form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub linux: PathBuf,
    pub windows: Option<Result<String, PathError>>,
}

impl Room {
    pub fn kind(&self) -> RoomKind {
        match self {
            Room::BitsOs => RoomKind::BitsOs,
            Room::Windows(_) => RoomKind::Windows,
        }
    }

    /// Hidden in a listing: a name starting with a dot, and in a Windows room what the drive map keeps out of
    /// BitsOS's own views (laufwerke's rules, the one list of them).
    pub fn hides(&self, path: &Path) -> bool {
        let dot = path.file_name().is_some_and(|n| n.as_encoded_bytes().starts_with(b"."));
        dot || matches!(self, Room::Windows(map) if map.is_hidden(path))
    }

    pub fn location(&self, path: &Path) -> Location {
        Location {
            linux: path.to_path_buf(),
            windows: match self {
                Room::BitsOs => None,
                Room::Windows(map) => Some(map.to_windows(path)),
            },
        }
    }

    /// The address line's text as a folder: in a Windows room either form (`D:\Bilder` or `/data/Bilder`), in a
    /// BitsOS room a Linux path. A relative text is no place.
    pub fn address(&self, text: &str) -> Result<PathBuf, PathError> {
        let t = text.trim();
        if t.starts_with('/') {
            return Ok(PathBuf::from(t));
        }
        match self {
            Room::Windows(map) => map.to_linux(t),
            Room::BitsOs => Err(PathError::NotAbsolute(PathBuf::from(t))),
        }
    }
}
