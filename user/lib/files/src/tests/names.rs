use crate::{By, Entry, EntryKind, Name, Order, RoomKind, label_of, natural, sort};
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::time::{Duration, UNIX_EPOCH};

/// A name that is not UTF-8 is shown losslessly (\xNN, \\) and leads back to its bytes; a text name is shown as it is
#[test]
fn names_that_are_not_text_are_shown_losslessly() {
    let t = Name::new(OsStr::new("Hafen.JPG"));
    assert!(t.is_text && t.shown == "Hafen.JPG");
    let raw = OsStr::from_bytes(b"caf\xe9 a\\b.txt");
    let n = Name::new(raw);
    assert!(!n.is_text);
    assert_eq!(n.shown, "caf\\xe9 a\\\\b.txt");
    assert_eq!(Name::from_shown(&n.shown, false).unwrap(), raw);
    let cut = OsStr::from_bytes(b"x\xc3");
    assert_eq!(Name::new(cut).shown, "x\\xc3", "a sequence cut off at the end");
    assert_eq!(Name::from_shown(&Name::new(cut).shown, false).unwrap(), cut);
    // Two different names never look the same: a text name that reads like an escape is a text name.
    assert_ne!(Name::new(OsStr::new("caf\\xe9.txt")), Name::new(OsStr::from_bytes(b"caf\xe9.txt")));
    assert_eq!(Name::from_shown("a\\q", false), None, "not such a form");
}

/// Windows' natural order: digit runs by value, case ignored, leading zeros only break a tie
#[test]
fn natural_order_as_windows_sorts_names() {
    let mut v = vec!["Datei 10", "datei 2", "Datei 1", "Datei 02", "abc", "Abd", "Datei 2b", "Datei"];
    v.sort_by(|a, b| natural(a, b));
    assert_eq!(v, ["abc", "Abd", "Datei", "Datei 1", "datei 2", "Datei 02", "Datei 2b", "Datei 10"]);
    assert_eq!(natural("Hafen.JPG", "Hafen.jpg"), Ordering::Equal, "case alone makes no order: the bytes decide in a listing");
    assert_eq!(natural("Bild 9.png", "Bild 10.png"), Ordering::Less);
    assert_eq!(natural("x99999999999999999999999", "x100000000000000000000000"), Ordering::Less, "numbers longer than u64");
}

/// Windows' German type labels: Dateiordner, JPG-Bild, PNG-Bild, SVG-Bild, WEBP-Bild, Textdokument, Anwendung, Windows Installer-Paket, else EXT-Datei
#[test]
fn type_labels_as_explorer_writes_them() {
    let l = |n: &str| label_of(OsStr::new(n));
    assert_eq!(l("Hafen.JPG"), "JPG-Bild");
    assert_eq!(l("a.png"), "PNG-Bild");
    assert_eq!(l("Skizze.svg"), "SVG-Bild");
    assert_eq!(l("karte.webp"), "WEBP-Bild");
    assert_eq!(l("liesmich.txt"), "Textdokument");
    assert_eq!(l("Setup.EXE"), "Anwendung");
    assert_eq!(l("office.msi"), "Windows Installer-Paket");
    assert_eq!(l("lied.mp3"), "MP3-Datei");
    assert_eq!(l("foto.jpeg"), "JPEG-Datei");
    assert_eq!(l(".bashrc"), "BASHRC-Datei", "Explorer reads all after the dot as the extension");
    assert_eq!(l("Makefile"), "Datei");
    assert_eq!(l("ende."), "Datei");
    assert_eq!(crate::FOLDER_LABEL, "Dateiordner");
}

fn e(name: &str, kind: EntryKind, size: u64, secs: u64) -> Entry {
    Entry {
        name: Name::new(OsStr::new(name)),
        path: name.into(),
        kind,
        to_folder: false,
        size,
        modified: UNIX_EPOCH + Duration::from_secs(secs),
        hidden: false,
        label: if kind == EntryKind::Folder { crate::FOLDER_LABEL.into() } else { label_of(OsStr::new(name)) },
    }
}

fn order_in(room: RoomKind, v: &[Entry], by: By, descending: bool) -> Vec<String> {
    let mut v = v.to_vec();
    sort(&mut v, Order { by, descending }, room);
    v.into_iter().map(|e| e.name.shown).collect()
}

fn order(v: &[Entry], by: By, descending: bool) -> Vec<String> {
    order_in(RoomKind::BitsOs, v, by, descending)
}

/// Folders first, then each of Name, Änderungsdatum, Typ and Größe both ways (a BitsOS room, as Dolphin); names equal without case keep their byte order
#[test]
fn listings_sort_by_each_column_both_ways_with_folders_first() {
    let mut link = e("Verweis", EntryKind::Link, 7, 50);
    link.to_folder = true;
    link.label = crate::FOLDER_LABEL.into();
    let v = vec![
        e("Hafen.jpg", EntryKind::File, 300, 30),
        e("Urlaub 10", EntryKind::Folder, 0, 10),
        e("Hafen.JPG", EntryKind::File, 500, 20),
        e("Urlaub 2", EntryKind::Folder, 0, 40),
        e("brief.txt", EntryKind::File, 100, 60),
        link,
    ];
    assert_eq!(order(&v, By::Name, false), ["Urlaub 2", "Urlaub 10", "Verweis", "brief.txt", "Hafen.JPG", "Hafen.jpg"]);
    assert_eq!(order(&v, By::Name, true), ["Verweis", "Urlaub 10", "Urlaub 2", "Hafen.jpg", "Hafen.JPG", "brief.txt"]);
    assert_eq!(order(&v, By::Date, false), ["Urlaub 10", "Urlaub 2", "Verweis", "Hafen.JPG", "Hafen.jpg", "brief.txt"]);
    assert_eq!(order(&v, By::Date, true), ["Verweis", "Urlaub 2", "Urlaub 10", "brief.txt", "Hafen.jpg", "Hafen.JPG"]);
    assert_eq!(order(&v, By::Type, false), ["Urlaub 2", "Urlaub 10", "Verweis", "Hafen.JPG", "Hafen.jpg", "brief.txt"]);
    assert_eq!(order(&v, By::Type, true), ["Verweis", "Urlaub 10", "Urlaub 2", "brief.txt", "Hafen.jpg", "Hafen.JPG"]);
    assert_eq!(order(&v, By::Size, false), ["Urlaub 2", "Urlaub 10", "Verweis", "brief.txt", "Hafen.jpg", "Hafen.JPG"]);
    assert_eq!(order(&v, By::Size, true), ["Verweis", "Urlaub 10", "Urlaub 2", "Hafen.JPG", "Hafen.jpg", "brief.txt"]);
}

/// Georg 27.11. and 28.11.: every column sorted descending turns a Windows room's whole listing round as Explorer
/// does (folders last, the files and the folders each in the column's descending order); a BitsOS room keeps the
/// folders first as Dolphin does; ascending keeps the folders first in both rooms
#[test]
fn every_descending_column_puts_folders_last_only_in_a_windows_room() {
    let mut link = e("Verweis", EntryKind::Link, 7, 50);
    link.to_folder = true;
    let v = vec![e("Hafen.jpg", EntryKind::File, 300, 30), e("Urlaub 10", EntryKind::Folder, 0, 10), e("brief.txt", EntryKind::File, 100, 60), e("Urlaub 2", EntryKind::Folder, 0, 40), link];
    let win = |by, d| order_in(RoomKind::Windows, &v, by, d);
    assert_eq!(win(By::Name, true), ["Hafen.jpg", "brief.txt", "Verweis", "Urlaub 10", "Urlaub 2"]);
    assert_eq!(order(&v, By::Name, true), ["Verweis", "Urlaub 10", "Urlaub 2", "Hafen.jpg", "brief.txt"], "a BitsOS room keeps them first");
    assert_eq!(win(By::Size, true), ["Hafen.jpg", "brief.txt", "Verweis", "Urlaub 10", "Urlaub 2"]);
    assert_eq!(win(By::Date, true), ["brief.txt", "Hafen.jpg", "Verweis", "Urlaub 2", "Urlaub 10"]);
    let folders = ["Verweis", "Urlaub 10", "Urlaub 2"];
    for by in [By::Name, By::Date, By::Type, By::Size] {
        assert_eq!(win(by, false), order(&v, by, false), "{by:?} ascending: folders first in both rooms");
        let bits = order(&v, by, true);
        assert!(folders.contains(&bits[0].as_str()), "{by:?} descending, BitsOS: a folder first: {bits:?}");
        let (fs, files): (Vec<String>, Vec<String>) = bits.into_iter().partition(|n| folders.contains(&n.as_str()));
        assert_eq!(win(by, true), [files, fs].concat(), "{by:?} descending, Windows: the same order turned round by group");
    }
}
