//! LW (wave 52, plan/spec/windows-raeume.md sections 2 and 4): the drive map of the Windows rooms.
//!
//! C: is the Windows room's program drive (Wine's `drive_c` in the prefix on /data), D: is Georg's data (/data
//! without BitsOS's own folders in BitsOS's own views; inside Wine D: is all of /data, see `Map`), E:, F: ... are
//! sticks and further disks, each keeping its letter by its id.
//! Letters are a view only: underneath every path stays a Linux path. Both directions are lexical (no file system
//! access, no case folding): `Bild.png` and `bild.png` are two names. A name Windows cannot carry is reported,
//! never changed. No global state: every function gets the layout, the letters and the paths it works on.

#![forbid(unsafe_code)]

mod dosdev;
mod letter;
mod letters;
mod map;
mod mounts;
mod names;
mod paste;
mod program;
mod store;

pub use dosdev::{DosError, DosReport, TargetWhy, write_dosdevices};
pub use letter::{DriveId, Letter};
pub use letters::{LineError, LineWhy, Letters, NoFreeLetter};
pub use map::{Built, Drive, Map, PathError, Skip, Skipped};
pub use mounts::{Mount, MountsError, Volume, parse_mountinfo, read_volumes, read_volumes_in, volumes, with_ids};
pub use names::{Why, check_name};
pub use paste::{Form, PATH_TEXT_MAX, paste_path};
pub use program::{WindowsKind, windows_kind};
pub use store::{StoreError, load, remember, save};

use std::path::{Path, PathBuf};

/// Where the drives of BitsOS lie: every folder is spelled once here, `Layout::bitsos` joins them.
const DATA_ROOT: &str = "/data";
/// The Wine prefix inside the data area (its `drive_c` is C:).
const PREFIX: &str = "windows";
/// BitsOS's system folder inside the data area.
const SYSTEM: &str = "system";
/// The per-user program data inside the data area; the letters file lives in it.
const APPDATA: &str = "appdata";
/// BitsOS's own folders of the data area that D: hides too (Georg 27.11.): ext4's lost+found (mkfs makes it), the
/// assistant's grants (crates/mcp ACCESS_STORE) and bitsbench's measurements (the kernel's `user_dirs`).
const OWN: [&str; 3] = ["lost+found", "bitsos-access", "leistung"];
const LETTERS_FILE: &str = "laufwerke/letters";
/// Mounts that never become a lettered drive besides the data area itself (it is D:): the root, the boot stick
/// (kernel and BITSOS2 system folders), the stick's data image and the program bind.
const NOT_DRIVES: [&str; 4] = ["/", "/boot", "/stickdata", "/apps"];

/// The map's places as data: the Wine prefix (C: is its `drive_c`), D:'s root, the folders hidden inside a
/// drive, the mount points that get no letter, and the file that remembers the sticks' letters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub prefix: PathBuf,
    pub data_root: PathBuf,
    pub hidden: Vec<PathBuf>,
    pub not_drives: Vec<PathBuf>,
    pub letters_file: PathBuf,
}

impl Layout {
    /// The layout of a BitsOS machine.
    pub fn bitsos() -> Layout {
        Layout::under(Path::new(DATA_ROOT))
    }

    /// The layout with the data area at `data` (BitsOS: /data; the launcher's host test gives a folder of its own).
    pub fn under(data: &Path) -> Layout {
        let data = data.to_path_buf();
        let prefix = data.join(PREFIX);
        let appdata = data.join(APPDATA);
        let mut not_drives: Vec<PathBuf> = NOT_DRIVES.iter().map(PathBuf::from).collect();
        not_drives.push(data.clone());
        Layout {
            // Hidden from D: as Windows hides AppData (see `Map` for where the hiding holds).
            hidden: [data.join(SYSTEM), prefix.clone(), appdata.clone()].into_iter().chain(OWN.iter().map(|o| data.join(o))).collect(),
            letters_file: appdata.join(LETTERS_FILE),
            prefix,
            data_root: data,
            not_drives,
        }
    }

    /// C:'s root: Wine's `drive_c` inside the prefix.
    pub fn drive_c(&self) -> PathBuf {
        self.prefix.join("drive_c")
    }
}

#[cfg(test)]
mod tests;
