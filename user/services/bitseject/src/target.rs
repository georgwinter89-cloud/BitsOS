//! What may be ejected: exactly a mount point `/media/<name>` (one name, no `.` or `..`), whose topmost mount is a
//! vfat volume in the mount table and which the kernel lists among its sticks (`/sys/bitsos/eject`). The kernel
//! checks again (the disk is a plain USB stick, never the boot stick or an internal disk); this is the first layer
//! and the one that says why in the person's words.

use laufwerke::Mount;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    /// Not of the form `/media/<name>`.
    NotBelowMedia,
    /// No FAT volume is mounted there (anymore).
    NotMounted,
    /// The kernel does not list it among the sticks it mounted.
    NotAStick,
}

/// The one folder name of `/media/<name>`, or None.
fn below_media(path: &str) -> Option<&str> {
    let name = path.strip_prefix("/media/")?;
    (!name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0', '\n'])).then_some(name)
}

/// `path` checked against the mount table and the kernel's sticks (their mount points, one per line).
pub fn check(path: &str, mounts: &[Mount], sticks: &str) -> Result<(), Bad> {
    below_media(path).ok_or(Bad::NotBelowMedia)?;
    let top = mounts.iter().rev().find(|m| m.point == Path::new(path)).ok_or(Bad::NotMounted)?;
    if top.fstype != "vfat" || top.root != Path::new("/") {
        return Err(Bad::NotMounted);
    }
    if !sticks.lines().any(|l| l == path) {
        return Err(Bad::NotAStick);
    }
    Ok(())
}
