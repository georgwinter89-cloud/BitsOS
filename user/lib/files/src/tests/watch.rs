use super::{disk, put};
use crate::{Change, Watch};
use std::ffi::OsString;

/// The watch of the open folder reports new, changed, moved and removed names in their order, and the folder's own end
#[test]
fn the_watch_follows_changes_made_elsewhere() {
    let d = disk("watch");
    let mut w = Watch::open(&d).unwrap();
    assert_eq!(w.changes().unwrap(), [], "nothing yet, and the call does not block");
    put(&d.join("neu.txt"), "a");
    std::fs::rename(d.join("neu.txt"), d.join("anders.txt")).unwrap();
    std::fs::remove_file(d.join("anders.txt")).unwrap();
    let o = |s: &str| OsString::from(s);
    assert_eq!(w.changes().unwrap(), [Change::Added(o("neu.txt")), Change::Changed(o("neu.txt")), Change::Removed(o("neu.txt")), Change::Added(o("anders.txt")), Change::Removed(o("anders.txt"))]);
    std::fs::remove_dir(&d).unwrap();
    assert!(w.changes().unwrap().contains(&Change::Gone));
}
