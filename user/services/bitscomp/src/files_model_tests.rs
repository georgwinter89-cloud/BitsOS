//! Wave 60: the file view's places, its history and its address line, run against the view's state without an
//! engine: each step names the engine work it asks for.

use std::path::PathBuf;

use super::*;
use crate::files_test_fix as fix;

fn lists(cmds: &[Cmd]) -> Vec<PathBuf> {
    cmds.iter().filter_map(|c| if let Cmd::List(p) = c { Some(p.clone()) } else { None }).collect()
}

/// Going into a folder reads it and names the window after it; Zurück, Vor and one level up walk the history
/// as Explorer does (a drive's root goes up to Dieser PC, which has no level above).
#[test]
fn places_and_their_history() {
    let mut v = fix::view();
    assert_eq!(v.place, Place::Pc);
    let c = v.go(Place::Folder("/data".into()));
    assert_eq!(lists(&c), [PathBuf::from("/data")]);
    assert!(c.contains(&Cmd::Title("Daten (D:)".into())));
    v.go(Place::Folder("/data/Bilder".into()));
    assert_eq!(v.back, [Place::Pc, Place::Folder("/data".into())]);
    assert_eq!(lists(&v.go_back()), [PathBuf::from("/data")]);
    assert_eq!(v.fwd, [Place::Folder("/data/Bilder".into())]);
    assert_eq!(lists(&v.go_forward()), [PathBuf::from("/data/Bilder")]);
    let up = v.go_up();
    assert_eq!(lists(&up), [PathBuf::from("/data")]);
    assert_eq!(v.want, [std::ffi::OsString::from("Bilder")], "the folder left is selected in its parent");
    assert!(v.fwd.is_empty(), "a new step ends the forward list");
    assert_eq!(v.go_up(), vec![Cmd::Pc, Cmd::Title("Dieser PC".into())]);
    assert!(v.go_up().is_empty(), "nothing above Dieser PC");
    assert_eq!(v.parent(), None);
    v.go(Place::Trash);
    assert_eq!(v.parent(), Some(Place::Pc));
}

/// The address line takes a Windows path, a Linux path and the places' names; what is no place is said and
/// changes nothing. Its edit mode shows the Windows path, all of it selected.
#[test]
fn the_address_line_takes_windows_and_linux_paths() {
    let mut v = fix::in_bilder();
    v.begin_address();
    let f = v.address.as_ref().unwrap().look(true);
    assert_eq!((f.text.as_str(), f.sel), ("D:\\Bilder", Some((0, 9))));
    assert_eq!(lists(&v.address_go("E:\\Fotos")), [PathBuf::from("/media/stick/Fotos")]);
    assert_eq!(lists(&v.address_go("/data/Musik")), [PathBuf::from("/data/Musik")]);
    assert_eq!(lists(&v.address_go("C:\\")), [PathBuf::from("/data/windows/drive_c")]);
    assert_eq!(v.address_go("dieser pc"), vec![Cmd::Pc, Cmd::Title("Dieser PC".into())]);
    let place = v.place.clone();
    assert!(v.address_go("Bilder").is_empty());
    assert!(v.note.as_deref().is_some_and(|n| n.contains("„Bilder“")), "{:?}", v.note);
    assert_eq!(v.place, place);
    assert!(v.address_go("D:\\system").is_empty(), "a folder the map hides is no place");
}

/// The crumbs: Dieser PC, the drive, each folder; a path on no drive by its Linux parts.
#[test]
fn crumbs_name_their_places() {
    let mut v = fix::in_bilder();
    let (_, c) = v.crumbs();
    let names: Vec<&str> = c.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(names, ["Dieser PC", "Daten (D:)", "Bilder"]);
    assert_eq!(c[1].1, Place::Folder("/data".into()));
    v.go(Place::Folder("/tmp/x".into()));
    let (icon, c) = v.crumbs();
    assert_eq!(icon, None);
    assert_eq!(c.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(), ["/", "tmp", "x"]);
    assert_eq!(c[1].1, Place::Folder("/tmp".into()));
}

/// The start word: `pc` is Dieser PC, a drive path and a Linux path keep their case; a start at a file shows its
/// folder with it selected and opens it.
#[test]
fn a_start_and_a_file_given_as_the_place() {
    let mut v = fix::view();
    assert_eq!(v.start_at("pc"), vec![Cmd::Pc, Cmd::Title("Dieser PC".into())]);
    assert_eq!(lists(&v.start_at("D:\\Bilder\\Urlaub 2026")), [PathBuf::from("/data/Bilder/Urlaub 2026")]);
    lists(&v.start_at("/data/Bilder/Hafen.JPG"));
    let seq = v.seq;
    let not_dir = bitsfiles::Error { kind: bitsfiles::Kind::Other(20), path: Some("/data/Bilder/Hafen.JPG".into()) };
    let c = v.listed(seq, Err(not_dir));
    assert_eq!(v.place, Place::Folder("/data/Bilder".into()));
    assert_eq!(c, vec![Cmd::List("/data/Bilder".into()), Cmd::OpenFile("/data/Bilder/Hafen.JPG".into())]);
    assert_eq!(v.want, [std::ffi::OsString::from("Hafen.JPG")]);
}

/// A listing read again keeps the selection of what is still there; an answer for an older listing is dropped;
/// a folder that cannot be read says why in the content; the search filters by name as it is typed.
#[test]
fn listings_keep_the_selection_and_the_search_filters() {
    let mut v = fix::in_bilder();
    v.sel.only("Hafen.jpg".as_ref());
    v.refresh();
    let old = v.seq - 1;
    v.listed(old, Ok(bitsfiles::Listing { dir: "/data/Bilder".into(), entries: Vec::new(), hidden: 0, unreadable: Vec::new() }));
    assert_eq!(v.entries.len(), 8, "the older answer is dropped");
    let seq = v.seq;
    let mut fewer = fix::bilder();
    fewer.retain(|e| e.name.shown != "Familie.png");
    v.listed(seq, Ok(bitsfiles::Listing { dir: "/data/Bilder".into(), entries: fewer, hidden: 0, unreadable: Vec::new() }));
    assert!(v.sel.has("Hafen.jpg".as_ref()));
    v.search.insert("hafen");
    assert_eq!(v.shown().iter().map(|e| e.name.shown.as_str()).collect::<Vec<_>>(), ["Hafen.JPG", "Hafen.jpg"]);
    v.refresh();
    let seq = v.seq;
    v.listed(seq, Err(bitsfiles::Error { kind: bitsfiles::Kind::Permission, path: Some("/data/Bilder".into()) }));
    let crate::files_look::Content::Items(it) = v.look().unwrap().content else { panic!() };
    assert_eq!(it.empty, "Dafür fehlt die Berechtigung.");
}

/// Dieser PC: the pinned folders and the drives with their space, the note that C: and D: share the data area,
/// a drive warm from 90 % used as in Explorer (Georg 27.11.; the draft's stick at 74 % is no longer warm); the
/// status line counts them all.
#[test]
fn dieser_pc_as_the_draft_shows_it() {
    let v = fix::view();
    let l = v.look().unwrap();
    let crate::files_look::Content::Pc { folders, drives, notes } = &l.content else { panic!() };
    assert_eq!(folders[0].name, "Downloads");
    assert_eq!(drives.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Windows (C:)", "Daten (D:)", "USB-Stick (E:)"]);
    assert_eq!(drives[0].caption, "612 GB frei von 884 GB");
    assert_eq!((drives[0].low, drives[2].low), (false, false), "31 % and 74 % used");
    let bar = |free: u64| {
        let mut w = fix::view();
        w.pc.drives[2].space = Ok(bitsfiles::Space { free, total: 1000 });
        let l = w.look().unwrap();
        let crate::files_look::Content::Pc { drives, .. } = l.content else { panic!() };
        drives[2].low
    };
    assert_eq!((bar(110), bar(101), bar(100), bar(0)), (false, false, true, true), "89 % and 89.9 % normal, 90 % and full warm");
    assert_eq!(drives[0].icon, crate::files_look::Ico::System);
    assert_eq!(notes, &["C: und D: liegen auf demselben Datenbereich, darum zeigen beide denselben freien Platz."]);
    assert_eq!(l.status.count, "4 Elemente");
    assert_eq!(l.placeholder, "Dieser PC durchsuchen");
    let nav: Vec<(&str, bool)> = l.nav.iter().map(|r| (r.text.as_str(), r.selected)).collect();
    assert_eq!(nav, [("Start", false), ("Downloads", false), ("Dieser PC", true), ("Windows (C:)", false), ("Daten (D:)", false), ("USB-Stick (E:)", false), ("Papierkorb", false)]);
    let mut b = fix::in_bilder();
    b.sel.only("Sonnenuntergang.jpg".as_ref());
    let l = b.look().unwrap();
    assert!(l.nav.iter().any(|r| r.text == "Daten (D:)" && r.holds), "the drive that holds the folder is marked");
    assert_eq!((l.status.count.as_str(), l.status.selection.as_str()), ("8 Elemente", "1 Element ausgewählt · 4,2 MB"));
}

/// Georg 28.11.: the Papierkorb place shows `bits papierkorb liste`'s lines as they are, each with who removed the
/// entry, in both looks; an empty trash and a failed listing say so.
#[test]
fn the_trash_place_shows_who_removed_each_entry_in_both_looks() {
    let lines = vec![
        "t2  /data/b.txt  1 Bytes  entfernt von Dateiansicht".to_string(),
        "t1  /data/a.txt  2 Bytes  entfernt von Assistent (c-17, rm)".to_string(),
        "2 Einträge, 3 Bytes".to_string(),
    ];
    let windows = |v: &View| match v.look().unwrap().content {
        crate::files_look::Content::Lines { lines, .. } => lines,
        other => panic!("not the trash's lines: {other:?}"),
    };
    let bits = |v: &mut View| v.bits_look().unwrap().panes[0].lines.clone().expect("the trash's lines").1;
    for (look, mut v) in [("Windows", fix::view()), ("BitsOS", crate::files_bits_test_fix::view())] {
        v.go(Place::Trash);
        let shown = |v: &mut View| if v.bits.is_some() { bits(v) } else { windows(v) };
        assert_eq!(shown(&mut v), ["Wird gelesen …"], "{look}");
        v.trash_read(Ok(lines.clone()));
        assert_eq!(shown(&mut v), lines, "{look}");
        v.trash_read(Ok(Vec::new()));
        assert_eq!(shown(&mut v), ["Der Papierkorb ist leer."], "{look}");
        v.trash_read(Err("bits fehlt".into()));
        assert_eq!(shown(&mut v), ["bits fehlt"], "{look}");
    }
}

/// Georg 28.11.: the desktop's address bar moves the view as its own address line does, in both looks: Zurück
/// leads back, a text that names no place keeps the place with the line why, the BitsOS look refuses a drive letter.
#[test]
fn the_desktops_address_bar_moves_the_view_in_both_looks() {
    let mut v = fix::in_bilder();
    assert_eq!(lists(&v.address_moved("D:\\Musik")), [PathBuf::from("/data/Musik")]);
    assert_eq!(v.place, Place::Folder("/data/Musik".into()));
    assert_eq!(lists(&v.go_back()), [PathBuf::from("/data/Bilder")], "Zurück leads back");
    assert!(v.address_moved("Q:\\Nirgends").is_empty());
    assert_eq!(v.place, Place::Folder("/data/Bilder".into()), "the place stays");
    assert!(v.note.as_deref().is_some_and(|n| n.contains("Nirgends")), "{:?}", v.note);
    let mut b = crate::files_bits_test_fix::view();
    let before = b.place.clone();
    assert!(b.address_moved("D:\\Bilder").is_empty());
    assert_eq!(b.place, before, "no drive letter in a BitsOS look");
    assert!(b.note.as_deref().is_some_and(|n| n.contains("Laufwerksbuchstabe")), "{:?}", b.note);
    let to = before.clone();
    let Place::Folder(home) = to else { panic!("{to:?}") };
    let up = home.parent().unwrap().to_path_buf();
    assert_eq!(lists(&b.address_moved(&up.display().to_string())), [up.clone()]);
    assert_eq!(b.place, Place::Folder(up));
}
