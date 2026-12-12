//! The drive map: which letter has which Linux folder, and paths both ways. Lexical only: the disk is never
//! touched, names keep their case exactly; only the drive letter is read in either case (`d:\` is `D:\`).
//! Two names that differ only in case (`Bild.png`, `bild.png`) are two files here and both pass `check_name`;
//! inside Wine, which looks names up without case, a program asking for one may get the other. Showing such
//! pairs is the folder listing's task (waves 54 and 55), not the map's.

use crate::letter::{DriveId, Letter};
use crate::letters::Letters;
use crate::mounts::Volume;
use crate::names::{Why, check_name};
use crate::Layout;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    pub letter: Letter,
    pub root: PathBuf,
    /// A volume's own label (None for C: and D:, and for a volume whose label is not known).
    pub label: Option<String>,
}

/// The drives in letter order and the folders hidden inside them. The hiding holds in BitsOS's own views (the
/// paths both ways below); Wine does not ask the map: its `d:` is a plain link to D:'s root, so inside Wine
/// `D:\system`, `D:\appdata`, `D:\lost+found`, `D:\bitsos-access` and `D:\leistung` are shown (Wine leaves only
/// its own prefix, `D:\windows`, out of its listings). A
/// link cannot hide a folder below it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Map {
    drives: Vec<Drive>,
    hidden: Vec<PathBuf>,
}

/// A mounted volume that got no drive, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipped {
    pub mount: PathBuf,
    pub why: Skip,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    /// BitsOS cannot read the volume's id, so no letter could be kept for it.
    NoId,
    /// The letters do not name this id (the caller did not assign it).
    NoLetter(DriveId),
    /// Another mount of the same volume already has the letter.
    SameId { letter: Letter, first: PathBuf },
    /// Mounted on C:'s or D:'s own folder.
    OnFixedDrive(Letter),
}

/// The map and the volumes that are not in it (each to be reported in one plain line).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Built {
    pub map: Map,
    pub skipped: Vec<Skipped>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    NotAbsolute(PathBuf),
    /// A `.` or `..` step: the map is lexical and does not resolve steps.
    Steps(PathBuf),
    /// Under no drive.
    Outside(PathBuf),
    /// Inside a folder the drive hides (BitsOS's own data).
    Hidden { path: PathBuf, folder: PathBuf },
    Name { component: OsString, why: Why },
    /// Not of the form `X:\...`.
    NotDrivePath(String),
    /// `\\server\share` or `\\?\...`: not a drive.
    Unc(String),
    /// `D:` or `D:foo`: relative to a current folder the map does not have.
    DriveRelative(String),
    UnknownDrive(Letter),
}

impl Map {
    /// C: and D: from the layout, and a letter for every volume whose id the letters name.
    pub fn build(layout: &Layout, letters: &Letters, volumes: &[Volume]) -> Built {
        let mut drives = vec![Drive { letter: Letter::C, root: layout.drive_c(), label: None }, Drive { letter: Letter::D, root: layout.data_root.clone(), label: None }];
        let mut skipped = Vec::new();
        for v in volumes {
            let skip = |why| Skipped { mount: v.mount.clone(), why };
            if let Some(fixed) = drives[..2].iter().find(|d| d.root == v.mount) {
                skipped.push(skip(Skip::OnFixedDrive(fixed.letter)));
                continue;
            }
            let Some(id) = v.id else {
                skipped.push(skip(Skip::NoId));
                continue;
            };
            let Some(letter) = letters.letter_of(&id) else {
                skipped.push(skip(Skip::NoLetter(id)));
                continue;
            };
            if let Some(first) = drives.iter().find(|d| d.letter == letter) {
                skipped.push(skip(Skip::SameId { letter, first: first.root.clone() }));
                continue;
            }
            drives.push(Drive { letter, root: v.mount.clone(), label: v.label.clone() });
        }
        drives.sort_by_key(|d| d.letter);
        Built { map: Map { drives, hidden: layout.hidden.clone() }, skipped }
    }

    pub fn drives(&self) -> &[Drive] {
        &self.drives
    }

    pub fn root(&self, letter: Letter) -> Option<&Path> {
        self.drives.iter().find(|d| d.letter == letter).map(|d| d.root.as_path())
    }

    /// The drive holding `path` and the rest below its root: the drive with the longest folder holding it wins, so
    /// C: inside D:'s hidden /data/windows is C:.
    fn drive_of<'a>(&self, path: &'a Path) -> Option<(&Drive, &'a Path)> {
        self.drives.iter().filter_map(|d| Some((d, path.strip_prefix(&d.root).ok()?))).max_by_key(|(d, _)| d.root.components().count())
    }

    /// Whether `path` lies in a folder its drive hides from BitsOS's own views (the file view leaves it out of a
    /// listing). A path on no drive is hidden by no drive.
    pub fn is_hidden(&self, path: &Path) -> bool {
        self.drive_of(path).is_some_and(|(drive, _)| self.visible(drive, path).is_err())
    }

    /// `path` in the Windows form (`D:\Bilder\a.png`), on the drive `drive_of` picks.
    pub fn to_windows(&self, path: &Path) -> Result<String, PathError> {
        if !path.is_absolute() {
            return Err(PathError::NotAbsolute(path.into()));
        }
        if path.components().any(|c| matches!(c, Component::CurDir | Component::ParentDir)) {
            return Err(PathError::Steps(path.into()));
        }
        let (drive, rest) = self.drive_of(path).ok_or_else(|| PathError::Outside(path.into()))?;
        self.visible(drive, path)?;
        let mut parts = Vec::new();
        for c in rest.components() {
            let name = c.as_os_str();
            parts.push(check_name(name).map_err(|why| PathError::Name { component: name.into(), why })?);
        }
        Ok(format!("{}:\\{}", drive.letter.as_char(), parts.join("\\")))
    }

    /// The Linux path of `text` (`D:\Bilder\a.png`, the letter in either case, one trailing `\` for a folder).
    pub fn to_linux(&self, text: &str) -> Result<PathBuf, PathError> {
        if text.starts_with("\\\\") || text.starts_with("//") {
            return Err(PathError::Unc(text.into()));
        }
        let mut chars = text.chars();
        let letter = match (chars.next().and_then(Letter::new), chars.next()) {
            (Some(l), Some(':')) => l,
            _ => return Err(PathError::NotDrivePath(text.into())),
        };
        let Some(rest) = chars.as_str().strip_prefix('\\') else { return Err(PathError::DriveRelative(text.into())) };
        let rest = match rest.strip_suffix('\\') {
            Some(folder) if !folder.is_empty() => folder,
            _ => rest,
        };
        let drive = self.drives.iter().find(|d| d.letter == letter).ok_or(PathError::UnknownDrive(letter))?;
        let mut path = drive.root.clone();
        if !rest.is_empty() {
            for part in rest.split('\\') {
                let name = OsStr::new(part);
                check_name(name).map_err(|why| PathError::Name { component: name.into(), why })?;
                path.push(part);
            }
        }
        self.visible(drive, &path)?;
        Ok(path)
    }

    /// Err for a path in a hidden folder inside `drive` (a hidden folder above the drive's own root, as
    /// /data/windows is for C:, does not hide it).
    fn visible(&self, drive: &Drive, path: &Path) -> Result<(), PathError> {
        match self.hidden.iter().find(|h| h.starts_with(&drive.root) && **h != drive.root && path.starts_with(h)) {
            Some(h) => Err(PathError::Hidden { path: path.into(), folder: h.clone() }),
            None => Ok(()),
        }
    }
}

impl fmt::Display for Skipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let at = self.mount.display();
        match &self.why {
            Skip::NoId => write!(f, "{at} bekommt keinen Laufwerksbuchstaben: BitsOS kann seine Kennung nicht lesen"),
            Skip::NoLetter(id) => write!(f, "{at} bekommt keinen Laufwerksbuchstaben: für {id} ist keiner vergeben"),
            Skip::SameId { letter, first } => write!(f, "{at} ist dasselbe Laufwerk wie {} ({letter})", first.display()),
            Skip::OnFixedDrive(l) => write!(f, "{at} liegt auf dem Ordner von {l} und bekommt keinen eigenen Buchstaben"),
        }
    }
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::NotAbsolute(p) => write!(f, "{} ist kein vollständiger Pfad", p.display()),
            PathError::Steps(p) => write!(f, "{} enthält „.“ oder „..“", p.display()),
            PathError::Outside(p) => write!(f, "{} liegt auf keinem Laufwerk", p.display()),
            PathError::Hidden { path, folder } => write!(f, "{} liegt im versteckten Ordner {}", path.display(), folder.display()),
            PathError::Name { component, why } => write!(f, "„{}“: {why}", component.to_string_lossy()),
            PathError::NotDrivePath(t) => write!(f, "„{t}“ beginnt nicht mit einem Laufwerk wie D:\\"),
            PathError::Unc(t) => write!(f, "„{t}“ ist ein Netzwerk- oder Gerätepfad, kein Laufwerk"),
            PathError::DriveRelative(t) => write!(f, "„{t}“ fehlt der \\ nach dem Laufwerksbuchstaben"),
            PathError::UnknownDrive(l) => write!(f, "das Laufwerk {l} gibt es nicht"),
        }
    }
}
