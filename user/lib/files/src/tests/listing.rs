use super::{disk, put};
use crate::{By, EntryKind, Order, Room, list, properties};
use laufwerke::{Layout, Letters, Map};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

const BY_NAME: Order = Order { by: By::Name, descending: false };

/// A listing keeps every name exactly as stored (case, bytes that are no text), tells folder, file, link and other apart and leads to openable paths
#[test]
fn a_listing_keeps_names_as_stored_and_tells_the_kinds() {
    let d = disk("kinds");
    put(&d.join("Hafen.JPG"), "gross");
    put(&d.join("Hafen.jpg"), "klein");
    std::fs::create_dir(d.join("Urlaub 2026")).unwrap();
    std::os::unix::fs::symlink("Urlaub 2026", d.join("Verweis")).unwrap();
    std::os::unix::fs::symlink("nirgends", d.join("kaputt")).unwrap();
    let sock = std::os::unix::net::UnixListener::bind(d.join("steckdose")).unwrap();
    let raw = OsStr::from_bytes(b"caf\xe9.txt");
    std::fs::write(d.join(raw), "bytes").unwrap();
    let l = list(&d, &Room::BitsOs, false, BY_NAME).unwrap();
    let shown: Vec<&str> = l.entries.iter().map(|e| e.name.shown.as_str()).collect();
    assert_eq!(shown, ["Urlaub 2026", "Verweis", "caf\\xe9.txt", "Hafen.JPG", "Hafen.jpg", "kaputt", "steckdose"]);
    let kind = |n: &str| l.entries.iter().find(|e| e.name.shown == n).unwrap();
    assert_eq!(kind("Urlaub 2026").kind, EntryKind::Folder);
    assert_eq!(kind("Urlaub 2026").label, "Dateiordner");
    assert!(kind("Verweis").kind == EntryKind::Link && kind("Verweis").to_folder && kind("Verweis").label == "Dateiordner");
    assert!(kind("kaputt").kind == EntryKind::Link && !kind("kaputt").to_folder);
    assert_eq!(kind("steckdose").kind, EntryKind::Other);
    assert_eq!(kind("Hafen.JPG").size, 5);
    let odd = kind("caf\\xe9.txt");
    assert!(!odd.name.is_text && odd.name.raw == raw);
    assert_eq!(std::fs::read_to_string(&odd.path).unwrap(), "bytes", "the stored name opens the file");
    assert!(l.unreadable.is_empty() && l.hidden == 0);
    drop(sock);
    let _ = std::fs::remove_dir_all(&d);
}

/// Hidden: names with a dot, and in a Windows room the drive map's folders (laufwerke's rules); show hidden shows them; C:'s own folder is not hidden by its prefix
#[test]
fn hidden_entries_follow_the_dot_and_the_drive_map() {
    let d = disk("hidden");
    for f in ["system", "windows/drive_c/Program Files", "appdata", "Bilder", ".papierkorb", "home"] {
        std::fs::create_dir_all(d.join(f)).unwrap();
    }
    put(&d.join(".versteckt"), "");
    let map = Map::build(&Layout::under(&d), &Letters::default(), &[]).map;
    let win = Room::Windows(map);
    let shown = |room: &Room, dir: &std::path::Path, all: bool| {
        let l = list(dir, room, all, BY_NAME).unwrap();
        (l.entries.iter().map(|e| e.name.shown.clone()).collect::<Vec<_>>(), l.hidden)
    };
    assert_eq!(shown(&win, &d, false), (vec!["Bilder".to_string(), "home".into()], 5));
    assert_eq!(shown(&Room::BitsOs, &d, false).0, ["appdata", "Bilder", "home", "system", "windows"], "a BitsOS room hides only dot names");
    assert_eq!(shown(&win, &d, true).0, [".papierkorb", "appdata", "Bilder", "home", "system", "windows", ".versteckt"]);
    assert_eq!(shown(&win, &d.join("windows/drive_c"), false).0, ["Program Files"], "C: inside the hidden prefix is shown");
    let _ = std::fs::remove_dir_all(&d);
}

/// Properties: name, type, the location in the Windows form in a Windows room, size, created (statx), modified, accessed
#[test]
fn properties_of_a_file_in_a_windows_room() {
    let d = disk("props");
    put(&d.join("Bilder/Hafen.jpg"), "123456");
    let room = Room::Windows(Map::build(&Layout::under(&d), &Letters::default(), &[]).map);
    let p = properties(&d.join("Bilder/Hafen.jpg"), &room).unwrap();
    assert_eq!(p.entry.label, "JPG-Bild");
    assert_eq!(p.entry.size, 6);
    assert_eq!(p.location.windows, Some(Ok("D:\\Bilder".to_string())));
    assert_eq!(p.location.linux, d.join("Bilder"));
    assert!(p.created.is_some(), "ext4 keeps the birth time and statx gives it");
    assert!(p.created.unwrap() <= p.modified && p.accessed >= p.created.unwrap());
    std::os::unix::fs::symlink("Hafen.jpg", d.join("Bilder/Verweis")).unwrap();
    assert_eq!(properties(&d.join("Bilder/Verweis"), &room).unwrap().link_to, Some("Hafen.jpg".into()));
    let b = properties(&d.join("Bilder/Hafen.jpg"), &Room::BitsOs).unwrap();
    assert_eq!(b.location.windows, None, "a BitsOS room shows the Linux path");
    let odd = d.join("Bilder/a:b.txt");
    put(&odd, "");
    assert!(properties(&odd, &room).unwrap().location.windows.unwrap().is_ok(), "the folder has a Windows form");
    let bad = d.join("con.txt");
    std::fs::create_dir_all(&bad).unwrap();
    put(&bad.join("x"), "");
    assert!(properties(&bad.join("x"), &room).unwrap().location.windows.unwrap().is_err(), "a folder Windows cannot name says why");
    let _ = std::fs::remove_dir_all(&d);
}

/// A path that names a file where a folder is listed says so (ENOTDIR, the view then opens the file in its folder); a missing one does not
#[test]
fn listing_a_file_says_it_is_no_folder() {
    let d = disk("notdir");
    put(&d.join("Hafen.JPG"), "gross");
    let e = list(&d.join("Hafen.JPG"), &Room::BitsOs, false, BY_NAME).unwrap_err();
    assert!(e.is_not_dir(), "{e:?}");
    assert!(!list(&d.join("fehlt"), &Room::BitsOs, false, BY_NAME).unwrap_err().is_not_dir());
    let _ = std::fs::remove_dir_all(&d);
}
