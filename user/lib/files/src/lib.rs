//! Wave 60 (plan/spec/windows-raeume.md step 54): the file view's engine, one library for every look (the Windows
//! look now, the Dolphin-like BitsOS look later). It runs in the file view's own process as the person (uid 1000),
//! never inside the compositor, and draws nothing: a folder's listing and its watch, "Dieser PC" with the drives,
//! the Windows paths both ways (laufwerke), the operations as jobs off the caller's thread with progress, pause,
//! resume, cancel and conflicts, delete into BitsOS's Papierkorb, open with, properties, and one stable kind and
//! one German line per error.

#![forbid(unsafe_code)]

mod assoc;
mod copy;
mod entry;
mod error;
mod forever;
mod fsinfo;
mod job;
mod kopie;
mod label;
mod list;
mod mime;
mod moving;
mod name;
mod open;
mod ops;
mod places;
mod props;
mod room;
mod sort;
mod trash;
mod watch;

pub use entry::{Entry, Kind as EntryKind};
pub use error::{Error, Kind, Result, kind_of};
pub use fsinfo::{Fold, Fs, Mounts, fold_key};
pub use job::{Choice, Conflict, End, Job, Meeting, Notify, Outcome, Phase, Progress, Report, Side, Size, Why};
pub use label::{FOLDER as FOLDER_LABEL, is_picture, of_file as label_of};
pub use list::{Listing, list};
pub use mime::{Globs, Kin, data_dirs_of_env, glob_matches};
pub use name::{Name, shown_file};
pub use open::{Candidate, Choices, Opens, Program, Sources, choices};
pub use ops::{Op, free_name};
pub use places::{DriveInfo, Pinned, Space, drive_name, drives, pinned, room_map, space};
pub use props::{Properties, properties};
pub use room::{Location, Room, RoomKind};
pub use sort::{By, Order, natural, sort};
pub use trash::Trashed;
pub use watch::{Change, Watch};

#[cfg(test)]
mod tests;
