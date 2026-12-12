//! "Dieser PC" as the approved draft shows it (plan/spec/dateiansicht/project/Main.dc.html): the pinned folders that
//! exist and the drives of the drive map with their name, letter and free and total bytes. C: and D: lie on the
//! same volume, so statfs gives both the same numbers (the draft's note says so).

use crate::error::{Error, Kind, Result};
use laufwerke::{Built, Layout, Letter, Map};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Space {
    pub free: u64,
    pub total: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub letter: Letter,
    pub root: PathBuf,
    /// The drive's name before its letter: "Windows (C:)", "Daten (D:)", a stick's own label or "USB-Stick (E:)"
    /// (`drive_name`).
    pub name: String,
    pub space: Result<Space>,
}

/// A pinned folder of the navigation pane and the tiles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pinned {
    pub name: &'static str,
    pub path: PathBuf,
}

/// The pinned folders in the draft's order: the person's six in the home (Georg 27.11.: `/data/home/1000/<name>`,
/// beside Brave's Downloads; the kernel makes them, crates/fs-ext4 `user_dirs`). Only folders that exist are shown.
pub fn pinned(home: &Path) -> Vec<Pinned> {
    PINNED.into_iter().map(|name| Pinned { name, path: home.join(name) }).filter(|p| p.path.is_dir()).collect()
}

const PINNED: [&str; 6] = ["Desktop", "Downloads", "Dokumente", "Bilder", "Musik", "Videos"];

/// The label mkfs.fat writes when it is given none; blkid's vfat probe reads it as no label.
const NO_NAME: &str = "NO NAME";

/// A drive's name as Explorer shows it before the letter: C: is "Windows", D: "Daten", a volume its own label
/// (without the blanks FAT pads it with at the end, as blkid and fatlabel strip them), else "USB-Stick".
pub fn drive_name(letter: Letter, label: Option<&str>) -> String {
    match (letter, label.map(str::trim_end).filter(|l| !l.is_empty() && *l != NO_NAME)) {
        (Letter::C, _) => "Windows".into(),
        (Letter::D, _) => "Daten".into(),
        (_, Some(l)) => l.into(),
        (_, None) => "USB-Stick".into(),
    }
}

/// The drive map of this machine as the Windows room shows it: C:, D: and every stick with a remembered letter
/// (laufwerke's letters file, the mount table), and the volumes without one, each to be said in one line.
pub fn room_map(layout: &Layout) -> Result<Built> {
    let letters = laufwerke::load(&layout.letters_file).map_err(|e| Error::new(Kind::Unreadable(e.to_string()), &layout.letters_file))?;
    let mountinfo = Path::new("/proc/self/mountinfo");
    let volumes = laufwerke::read_volumes(mountinfo, layout).map_err(|e| Error::new(Kind::Unreadable(e.to_string()), mountinfo))?;
    Ok(Map::build(layout, &letters, &volumes))
}

pub fn drives(map: &Map) -> Vec<DriveInfo> {
    map.drives()
        .iter()
        .map(|d| DriveInfo {
            letter: d.letter,
            root: d.root.clone(),
            name: drive_name(d.letter, d.label.as_deref()),
            space: space(&d.root),
        })
        .collect()
}

/// Free (for the person, as df's "available") and total bytes of the volume `path` lies on (statfs).
pub fn space(path: &Path) -> Result<Space> {
    let (unit, blocks, _free, avail) = usys::statfs_blocks(path.as_os_str()).map_err(|e| Error::io(&std::io::Error::from_raw_os_error(e.0), path))?;
    Ok(Space { free: unit.saturating_mul(avail), total: unit.saturating_mul(blocks) })
}
