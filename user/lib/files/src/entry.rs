//! One entry of a folder as a listing shows it: its name as stored, its kind, size, modification time, type label
//! and whether it is hidden.

use crate::error::{Error, Result};
use crate::label;
use crate::name::Name;
use crate::room::Room;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
    Link,
    /// A pipe, a socket or a device.
    Other,
}

impl Kind {
    /// The kind of a file type as `symlink_metadata` gives it (a link not followed).
    pub(crate) fn of(t: std::fs::FileType) -> Kind {
        if t.is_dir() {
            Kind::Folder
        } else if t.is_file() {
            Kind::File
        } else if t.is_symlink() {
            Kind::Link
        } else {
            Kind::Other
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: Name,
    pub path: PathBuf,
    pub kind: Kind,
    /// A link whose target is a folder: it is sorted with the folders and labelled as one (Explorer shows a
    /// folder link as a folder); its kind stays `Link`.
    pub to_folder: bool,
    /// The file's bytes (a link's own size, 0 for a folder: a folder's size is counted by a job).
    pub size: u64,
    pub modified: SystemTime,
    pub hidden: bool,
    pub label: String,
}

impl Entry {
    /// The entry `name` of `dir`, not following a link (only to tell whether it leads to a folder).
    pub fn read(dir: &Path, name: &OsStr, room: &Room) -> Result<Entry> {
        let path = dir.join(name);
        let m = std::fs::symlink_metadata(&path).map_err(|e| Error::io(&e, &path))?;
        let kind = Kind::of(m.file_type());
        // A link whose target cannot be looked at (gone, or not ours to see) leads to no folder: it is listed as
        // the link it is, like any other broken link.
        let to_folder = kind == Kind::Link && std::fs::metadata(&path).is_ok_and(|t| t.is_dir());
        let modified = m.modified().map_err(|e| Error::io(&e, &path))?;
        let folder_like = kind == Kind::Folder || to_folder;
        Ok(Entry {
            label: if folder_like { label::FOLDER.to_string() } else { label::of_file(name) },
            hidden: room.hides(&path),
            size: if kind == Kind::Folder { 0 } else { m.len() },
            name: Name::new(name),
            path,
            kind,
            to_folder,
            modified,
        })
    }

    pub fn folder_like(&self) -> bool {
        self.kind == Kind::Folder || self.to_folder
    }
}
