//! One stable kind per error and one plain German line for the person (the view adds where it happened).

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// EACCES, EPERM.
    Permission,
    NotFound,
    /// ENOSPC, EDQUOT.
    NoSpace,
    /// EEXIST, ENOTEMPTY: the name is in use.
    NameTaken,
    /// EROFS.
    ReadOnly,
    /// The volume went away during the job (a stick pulled out): ENODEV, ENXIO, EIO, ESTALE, ENOTCONN, ENOMEDIUM.
    Removed,
    /// ENAMETOOLONG.
    TooLong,
    /// A name the target's file system refuses (the reason in German).
    NameInvalid(String),
    /// Where the job would have to destroy a file because the volume has no Papierkorb (the reason in German).
    NoTrash(String),
    /// A folder copied or moved into itself.
    IntoItself,
    /// A copy into the folder its source lies in already: it would meet itself.
    SameFolder,
    /// A link onto a file system that keeps none (FAT).
    NoLinks,
    /// A pipe, socket or device: neither file, folder nor link.
    Special,
    /// The file view's own rule: what lies in the Papierkorb is emptied there, not deleted again.
    InTrash,
    /// A delete for good where a Papierkorb is: it goes there instead.
    HasTrash,
    /// A folder where a file system is mounted cannot be moved or deleted.
    MountPoint,
    /// A table the engine reads could not be understood (the reason in German).
    Unreadable(String),
    /// The job's own thread ended in a program error (its report is lost; the files are as far as it got).
    Crashed,
    /// Removing into the Papierkorb was refused (rm's own words).
    Remove(String),
    /// Any other errno, kept for the event line.
    Other(i32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: Kind,
    pub path: Option<PathBuf>,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(kind: Kind, path: &Path) -> Error {
        Error { kind, path: Some(path.to_path_buf()) }
    }

    pub fn io(e: &io::Error, path: &Path) -> Error {
        Error::new(kind_of(e), path)
    }

    /// The raw errno for an event line (0 for the engine's own refusals).
    pub fn errno(&self) -> i32 {
        match self.kind {
            Kind::Other(n) => n,
            _ => 0,
        }
    }

    /// A path that names a file where a folder was asked for (ENOTDIR).
    pub fn is_not_dir(&self) -> bool {
        self.kind == Kind::Other(errno::ENOTDIR)
    }
}

/// The errnos the engine tells apart (linux-7.3.1/include/uapi/asm-generic/errno-base.h, errno.h).
pub(crate) mod errno {
    pub const EPERM: i32 = 1;
    pub const ENOENT: i32 = 2;
    pub const EIO: i32 = 5;
    pub const ENXIO: i32 = 6;
    pub const EACCES: i32 = 13;
    pub const EEXIST: i32 = 17;
    pub const EXDEV: i32 = 18;
    pub const ENODEV: i32 = 19;
    pub const ENOTDIR: i32 = 20;
    pub const ENOSPC: i32 = 28;
    pub const EROFS: i32 = 30;
    pub const ENAMETOOLONG: i32 = 36;
    pub const ENOTEMPTY: i32 = 39;
    pub const ENOTCONN: i32 = 107;
    pub const ESTALE: i32 = 116;
    pub const EDQUOT: i32 = 122;
    pub const ENOMEDIUM: i32 = 123;
}

/// The kind of an errno.
pub fn kind_of(e: &io::Error) -> Kind {
    use errno::*;
    match e.raw_os_error() {
        Some(EPERM | EACCES) => Kind::Permission,
        Some(ENOENT) => Kind::NotFound,
        Some(ENOSPC | EDQUOT) => Kind::NoSpace,
        Some(EEXIST | ENOTEMPTY) => Kind::NameTaken,
        Some(EROFS) => Kind::ReadOnly,
        Some(EIO | ENXIO | ENODEV | ENOTCONN | ESTALE | ENOMEDIUM) => Kind::Removed,
        Some(ENAMETOOLONG) => Kind::TooLong,
        Some(n) => Kind::Other(n),
        // An io::Error std made itself (no errno): only the kinds std names.
        None => match e.kind() {
            io::ErrorKind::NotFound => Kind::NotFound,
            io::ErrorKind::PermissionDenied => Kind::Permission,
            io::ErrorKind::AlreadyExists => Kind::NameTaken,
            _ => Kind::Other(0),
        },
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Kind::Permission => write!(f, "Dafür fehlt die Berechtigung."),
            Kind::NotFound => write!(f, "Das gibt es nicht (mehr)."),
            Kind::NoSpace => write!(f, "Auf dem Laufwerk ist kein Platz mehr frei."),
            Kind::NameTaken => write!(f, "Dieser Name ist schon vergeben."),
            Kind::ReadOnly => write!(f, "Das Laufwerk lässt sich nur lesen."),
            Kind::Removed => write!(f, "Das Laufwerk ist nicht mehr da (wurde der Stick abgezogen?)."),
            Kind::TooLong => write!(f, "Der Name oder Pfad ist zu lang."),
            Kind::NameInvalid(why) => write!(f, "Dieser Name geht hier nicht: {why}."),
            Kind::NoTrash(why) => write!(f, "{why}"),
            Kind::IntoItself => write!(f, "Ein Ordner kann nicht in sich selbst kopiert oder verschoben werden."),
            Kind::SameFolder => write!(f, "Das liegt schon in diesem Ordner."),
            Kind::NoLinks => write!(f, "Dieses Laufwerk kann keine Verknüpfungen speichern."),
            Kind::Special => write!(f, "Das ist weder Datei noch Ordner noch Verknüpfung und wird nicht kopiert."),
            Kind::InTrash => write!(f, "Das liegt im Papierkorb: dort wird es geleert, nicht noch einmal gelöscht."),
            Kind::HasTrash => write!(f, "Hier gibt es einen Papierkorb: es kommt dorthin, nicht endgültig weg."),
            Kind::MountPoint => write!(f, "Hier ist ein Laufwerk eingehängt; der Ordner selbst bleibt."),
            Kind::Unreadable(why) => write!(f, "{why}"),
            Kind::Crashed => write!(f, "Der Auftrag brach mit einem Programmfehler ab; was bis dahin geschah, bleibt."),
            Kind::Remove(why) => write!(f, "In den Papierkorb ging es nicht: {why}"),
            Kind::Other(n) => write!(f, "Das ging nicht (Fehler {n})."),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.path.as_deref().and_then(Path::file_name) {
            Some(n) => write!(f, "„{}“: {}", crate::name::shown(n), self.kind),
            None => write!(f, "{}", self.kind),
        }
    }
}
