//! What the file system a folder lies on can do, told from the mount table (never from a name): whether it folds
//! case (two names that meet there), which names it refuses, whether it keeps links and modes, and whether the
//! kernel keeps a Papierkorb on it.
//!
//! Case: V2's FAT compares names by ASCII upper case with trailing dots stripped (crates/fs-fat/src/name.rs
//! `fold`); Linux's vfat folds through its NLS table (linux-7.3.1/fs/fat/namei_vfat.c `vfat_hashi`,
//! `vfat_cmpi`): with codepage 437 and iocharset ascii, as V2 shows its FAT mounts, that is ASCII too, so `Ä` and
//! `ä` stay two names on both. exFAT and NTFS fold by their volume's Unicode upcase table (V2 has neither driver);
//! the engine folds them by Unicode's simple upper case, which those tables hold for the letters that have one.
//! ext4's per-folder casefold (FS_CASEFOLD_FL) does not exist on V2, so ext4 never folds here.

use crate::error::{Error, Kind, Result};
use laufwerke::Mount;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const MOUNTINFO: &str = "/proc/self/mountinfo";

/// The mount table, read once per job or listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mounts {
    list: Vec<Mount>,
}

/// The file system a path lies on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fs {
    pub fstype: String,
    /// Its mount point (the top of the file system as this process sees it).
    pub point: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    None,
    Ascii,
    Unicode,
}

impl Mounts {
    pub fn read() -> Result<Mounts> {
        let text = std::fs::read(MOUNTINFO).map_err(|e| Error::io(&e, Path::new(MOUNTINFO)))?;
        Mounts::parse(&text).map_err(|line| Error::new(Kind::Unreadable(format!("Die Liste der Laufwerke ist in Zeile {line} nicht lesbar.")), Path::new(MOUNTINFO)))
    }

    /// The table from mountinfo's text (`/proc/self/mountinfo`); Err: the number of the first line not understood.
    pub fn parse(text: &[u8]) -> std::result::Result<Mounts, usize> {
        laufwerke::parse_mountinfo(text).map(|list| Mounts { list }).map_err(|(line, _)| line)
    }

    /// The file system of `path` (it must exist; links are resolved first): the mount with the longest point
    /// above it, the later one where two are mounted on the same point (it covers the earlier).
    pub fn fs_of(&self, path: &Path) -> Result<Fs> {
        let real = std::fs::canonicalize(path).map_err(|e| Error::io(&e, path))?;
        self.list
            .iter()
            .enumerate()
            .filter(|(_, m)| real.starts_with(&m.point))
            .max_by_key(|(i, m)| (m.point.components().count(), *i))
            .map(|(_, m)| Fs { fstype: m.fstype.clone(), point: m.point.clone() })
            .ok_or_else(|| Error::new(Kind::NotFound, path))
    }
}

impl Fs {
    pub fn fold(&self) -> Fold {
        if self.is_fat() {
            Fold::Ascii
        } else if matches!(self.fstype.as_str(), "exfat" | "ntfs" | "ntfs3") {
            Fold::Unicode
        } else {
            Fold::None
        }
    }

    /// FAT and its kin keep no links and no Unix modes.
    pub fn keeps_links(&self) -> bool {
        self.fold() == Fold::None
    }

    /// Whether the kernel moves a removal on this file system into its Papierkorb: the persistent file systems of
    /// crates/vfs/src/trash/mod.rs `persistent` (ext4, vfat). Elsewhere (tmpfs, ...) a removal destroys.
    pub fn has_trash(&self) -> bool {
        matches!(self.fstype.as_str(), "ext4" | "vfat")
    }

    /// Why this file system refuses `name`, if it does: FAT's rules (linux-7.3.1/fs/fat/namei_vfat.c:201
    /// `vfat_bad_char`, `vfat_is_used_badchars`, `xlate_to_uni`; V2's kernel keeps the same in
    /// crates/fs-fat/src/name.rs, a no_std crate a program cannot use). Linux strips trailing dots silently; here a
    /// name with them is refused, so a file never gets another name than the one asked for. Elsewhere only what
    /// every Linux file system refuses.
    pub fn refuses(&self, name: &OsStr) -> Option<String> {
        let b = name.as_encoded_bytes();
        if b.is_empty() || b == b"." || b == b".." {
            return Some("„.“, „..“ und ein leerer Name sind keine Namen".into());
        }
        if b.contains(&b'/') || b.contains(&0) {
            return Some("„/“ trennt Ordner und kann nicht in einem Namen stehen".into());
        }
        if !self.is_fat() {
            return None;
        }
        let Some(s) = name.to_str() else { return Some(format!("{} speichert nur Namen aus gültigem Text", self.shown())) };
        if let Some(c) = s.chars().find(|c| (*c as u32) < 0x20 || "*?<>|\":\\".contains(*c)) {
            return Some(if (c as u32) < 0x20 { format!("{} erlaubt keine Steuerzeichen", self.shown()) } else { format!("{} erlaubt das Zeichen „{c}“ nicht", self.shown()) });
        }
        if s.ends_with(' ') {
            return Some(format!("{} erlaubt kein Leerzeichen am Ende", self.shown()));
        }
        if s.ends_with('.') {
            return Some(format!("{} würde den Punkt am Ende weglassen", self.shown()));
        }
        let units = s.encode_utf16().count();
        if units > 255 {
            return Some(format!("{} erlaubt höchstens 255 Zeichen ({units})", self.shown()));
        }
        None
    }

    fn shown(&self) -> &'static str {
        if self.is_fat() { "Ein FAT-Laufwerk" } else { "Dieses Laufwerk" }
    }

    fn is_fat(&self) -> bool {
        matches!(self.fstype.as_str(), "vfat" | "msdos")
    }
}

/// The key two names compare by on a file system that folds as `fold` (the bytes themselves where it does not).
pub fn fold_key(name: &OsStr, fold: Fold) -> Vec<u8> {
    let b = name.as_encoded_bytes();
    match fold {
        Fold::None => b.to_vec(),
        Fold::Ascii => {
            let mut n = b.to_vec();
            while n.last() == Some(&b'.') {
                n.pop();
            }
            n.make_ascii_uppercase();
            n
        }
        Fold::Unicode => match name.to_str() {
            Some(s) => s.trim_end_matches('.').chars().flat_map(char::to_uppercase).collect::<String>().into_bytes(),
            None => b.to_vec(),
        },
    }
}

/// `path` as rename(2) and unlink(2) take it: its folder resolved, its own name kept (a link is the link, not
/// what it leads to). It must exist.
pub(crate) fn resolved(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| Error::new(Kind::MountPoint, path))?;
    std::fs::symlink_metadata(path).map_err(|e| Error::io(&e, path))?;
    let parent = path.parent().unwrap_or(Path::new("/"));
    Ok(std::fs::canonicalize(parent).map_err(|e| Error::io(&e, parent))?.join(name))
}

impl Mounts {
    /// Whether a file system is mounted exactly at `path`.
    pub fn is_point(&self, path: &Path) -> bool {
        self.list.iter().any(|m| m.point == path)
    }
}
