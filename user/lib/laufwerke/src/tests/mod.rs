//! Host tests of the drive map, one file per concern.

mod dosdev;
mod letters;
mod map;
mod mounts;
mod names;
mod paste;
mod store;

use crate::{DriveId, Layout};
use std::path::{Path, PathBuf};

/// A fresh folder for one test, reached without a symlink (the dosdevices writer wants a canonical prefix).
fn dir(name: &str) -> PathBuf {
    let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let d = base.join(format!("laufwerke-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fat(serial: u32) -> DriveId {
    DriveId::FatSerial(serial)
}

fn uuid(last: u8) -> [u8; 16] {
    let mut b = [0x11u8; 16];
    b[15] = last;
    b
}

/// The BitsOS layout with its letters file in `d`.
fn layout_in(d: &Path) -> Layout {
    Layout { letters_file: d.join("appdata/laufwerke/letters"), ..Layout::bitsos() }
}
