use super::fat;
use crate::{Built, Layout, Letter, Letters, Map, PathError, Skip, Volume, Why};
use std::path::{Path, PathBuf};

fn vol(at: &str, id: Option<crate::DriveId>) -> Volume {
    Volume { mount: at.into(), fstype: "vfat".into(), source: "/dev/msd1p1".into(), id, label: None }
}

/// C:, D: and a stick E: at "/media/Mein Stick" (the paste tests use it too).
pub(super) fn map() -> Map {
    let mut l = Letters::default();
    l.assign(&fat(0x1a2b_3c4d)).unwrap();
    let b = Map::build(&Layout::bitsos(), &l, &[vol("/media/Mein Stick", Some(fat(0x1a2b_3c4d)))]);
    assert!(b.skipped.is_empty(), "{:?}", b.skipped);
    b.map
}

fn win(m: &Map, p: &str) -> String {
    m.to_windows(Path::new(p)).unwrap()
}

#[test]
fn letters_to_folders_and_back() {
    let m = map();
    let l = |c| Letter::new(c).unwrap();
    assert_eq!(m.root(l('c')), Some(Path::new("/data/windows/drive_c")));
    assert_eq!(m.root(l('D')), Some(Path::new("/data")));
    assert_eq!(m.root(l('e')), Some(Path::new("/media/Mein Stick")));
    assert_eq!(m.root(l('F')), None);
    assert_eq!(win(&m, "/data"), "D:\\");
    assert_eq!(win(&m, "/data/Bilder/a.png"), "D:\\Bilder\\a.png");
    assert_eq!(win(&m, "/data/windows/drive_c/Program Files/x.exe"), "C:\\Program Files\\x.exe", "C: wins inside the hidden prefix");
    assert_eq!(win(&m, "/media/Mein Stick/Urlaub"), "E:\\Urlaub");
    assert_eq!(m.to_linux("D:\\Bilder\\a.png"), Ok(PathBuf::from("/data/Bilder/a.png")));
    assert_eq!(m.to_linux("C:\\Windows"), Ok(PathBuf::from("/data/windows/drive_c/Windows")));
    assert_eq!(m.to_linux("E:\\"), Ok(PathBuf::from("/media/Mein Stick")));
    assert_eq!(m.to_linux("D:\\Bilder\\"), Ok(PathBuf::from("/data/Bilder")), "one trailing backslash: a folder");
}

#[test]
fn outside_every_drive_and_not_plain() {
    let m = map();
    assert_eq!(m.to_windows(Path::new("/usr/bin/foot")), Err(PathError::Outside("/usr/bin/foot".into())));
    assert_eq!(m.to_windows(Path::new("/database/x")), Err(PathError::Outside("/database/x".into())), "a folder name that only begins like /data");
    assert_eq!(m.to_windows(Path::new("data/x")), Err(PathError::NotAbsolute("data/x".into())));
    assert_eq!(m.to_windows(Path::new("/data/a/../system")), Err(PathError::Steps("/data/a/../system".into())));
}

#[test]
fn round_trip_over_many_names() {
    let m = map();
    for p in [
        "/data/Bilder/Urlaub 2026/Strand mit Möwe.JPG",
        "/data/a.b.c/d e f/.versteckt",
        "/data/Ä/ö/ü/ß/€",
        "/data/windows/drive_c/users/georg/AppData/Roaming/x.ini",
        "/media/Mein Stick/Musik/Lied (1).flac",
        &format!("/data/{}/{}", "x".repeat(200), "tief/".repeat(40).trim_end_matches('/')),
    ] {
        let w = win(&m, p);
        assert_eq!(m.to_linux(&w), Ok(PathBuf::from(p)), "{p} -> {w}");
        assert_eq!(win(&m, m.to_linux(&w).unwrap().to_str().unwrap()), w);
    }
}

#[test]
fn case_is_kept_and_only_the_letter_is_read_in_either_case() {
    let m = map();
    let (a, b) = (win(&m, "/data/Bild.png"), win(&m, "/data/bild.png"));
    assert_eq!((a.as_str(), b.as_str()), ("D:\\Bild.png", "D:\\bild.png"), "two names, two entries");
    assert_eq!(m.to_linux(&a), Ok(PathBuf::from("/data/Bild.png")));
    assert_eq!(m.to_linux(&b), Ok(PathBuf::from("/data/bild.png")));
    assert_eq!(m.to_linux("d:\\BILDER"), Ok(PathBuf::from("/data/BILDER")), "d: is D:, the name keeps its case");
    assert_eq!(win(&m, "/data/BILDER"), "D:\\BILDER", "written with an upper-case letter");
}

#[test]
fn hidden_folders_are_refused_in_both_directions() {
    let m = map();
    for (p, folder) in [
        ("/data/system/journal", "/data/system"),
        ("/data/system", "/data/system"),
        ("/data/appdata/laufwerke/letters", "/data/appdata"),
        ("/data/windows/dosdevices/d:", "/data/windows"),
        ("/data/windows", "/data/windows"),
        // Georg 27.11.: BitsOS's own folders of the data area.
        ("/data/lost+found", "/data/lost+found"),
        ("/data/lost+found/#12", "/data/lost+found"),
        ("/data/bitsos-access/grants", "/data/bitsos-access"),
        ("/data/leistung", "/data/leistung"),
    ] {
        assert_eq!(m.to_windows(Path::new(p)), Err(PathError::Hidden { path: p.into(), folder: folder.into() }), "{p}");
    }
    assert!(matches!(m.to_linux("D:\\system\\journal"), Err(PathError::Hidden { .. })));
    assert!(matches!(m.to_linux("D:\\windows\\drive_c"), Err(PathError::Hidden { .. })), "C:'s files only as C:");
    assert!(matches!(m.to_linux("d:\\appdata"), Err(PathError::Hidden { .. })));
    for w in ["D:\\lost+found", "D:\\bitsos-access\\grants", "D:\\leistung\\nacht.json"] {
        assert!(matches!(m.to_linux(w), Err(PathError::Hidden { .. })), "{w}");
    }
    assert_eq!(win(&m, "/data/systemfehler.txt"), "D:\\systemfehler.txt", "a name that only begins like a hidden folder");
    assert_eq!(win(&m, "/data/leistungen.txt"), "D:\\leistungen.txt", "the same for the new ones");
    assert_eq!(win(&m, "/data/Bilder/leistung"), "D:\\Bilder\\leistung", "only at D:'s top");
}

#[test]
fn names_windows_cannot_carry_are_reported_not_changed() {
    let m = map();
    for (p, comp, why) in [
        ("/data/a?b/x", "a?b", Why::Char('?')),
        ("/data/back\\slash", "back\\slash", Why::Char('\\')),
        ("/data/ende.", "ende.", Why::TrailingDot),
        ("/data/Bilder/con.txt", "con.txt", Why::Reserved),
    ] {
        let before = PathBuf::from(p);
        assert_eq!(m.to_windows(&before), Err(PathError::Name { component: comp.into(), why }), "{p}");
        assert_eq!(before, PathBuf::from(p), "the input is never altered");
    }
    assert_eq!(m.to_linux("D:\\a|b"), Err(PathError::Name { component: "a|b".into(), why: Why::Char('|') }));
    assert_eq!(m.to_linux("D:\\Bilder/x"), Err(PathError::Name { component: "Bilder/x".into(), why: Why::Char('/') }));
    assert_eq!(m.to_linux("D:\\a\\..\\system"), Err(PathError::Name { component: "..".into(), why: Why::Dot }));
    assert_eq!(m.to_linux("D:\\a\\\\b"), Err(PathError::Name { component: "".into(), why: Why::Empty }));
    assert_eq!(m.to_linux("D:\\\\"), Err(PathError::Name { component: "".into(), why: Why::Empty }));
    assert_eq!(m.to_linux("D:\\NUL"), Err(PathError::Name { component: "NUL".into(), why: Why::Reserved }));
}

#[test]
fn windows_forms_that_are_no_drive_path() {
    let m = map();
    assert_eq!(m.to_linux("\\\\server\\share\\x"), Err(PathError::Unc("\\\\server\\share\\x".into())));
    assert_eq!(m.to_linux("\\\\?\\D:\\x"), Err(PathError::Unc("\\\\?\\D:\\x".into())));
    assert_eq!(m.to_linux("D:"), Err(PathError::DriveRelative("D:".into())));
    assert_eq!(m.to_linux("D:Bilder"), Err(PathError::DriveRelative("D:Bilder".into())));
    assert_eq!(m.to_linux("D:/Bilder"), Err(PathError::DriveRelative("D:/Bilder".into())));
    assert_eq!(m.to_linux("/data/x"), Err(PathError::NotDrivePath("/data/x".into())));
    assert_eq!(m.to_linux("1:\\x"), Err(PathError::NotDrivePath("1:\\x".into())));
    assert_eq!(m.to_linux("Z:\\x"), Err(PathError::UnknownDrive(Letter::new('z').unwrap())), "no Z: to the whole Linux root");
}

#[test]
fn volumes_without_an_id_or_a_letter_get_no_drive() {
    let mut l = Letters::default();
    l.assign(&fat(1)).unwrap();
    let vols = [vol("/media/a", None), vol("/media/b", Some(fat(2))), vol("/media/c", Some(fat(1))), vol("/media/d", Some(fat(1))), vol("/data", Some(fat(1)))];
    let Built { map, skipped } = Map::build(&Layout::bitsos(), &l, &vols);
    assert_eq!(map.drives().iter().map(|d| d.letter.as_char()).collect::<String>(), "CDE");
    assert_eq!(map.root(Letter::new('E').unwrap()), Some(Path::new("/media/c")));
    let why: Vec<(&str, &Skip)> = skipped.iter().map(|s| (s.mount.to_str().unwrap(), &s.why)).collect();
    assert_eq!(why, [
        ("/media/a", &Skip::NoId),
        ("/media/b", &Skip::NoLetter(fat(2))),
        ("/media/d", &Skip::SameId { letter: Letter::new('E').unwrap(), first: "/media/c".into() }),
        ("/data", &Skip::OnFixedDrive(Letter::D)),
    ]);
    assert_eq!(skipped[0].to_string(), "/media/a bekommt keinen Laufwerksbuchstaben: BitsOS kann seine Kennung nicht lesen");
}

#[test]
fn two_maps_do_not_touch_each_other() {
    let a = map();
    let other = Layout { prefix: "/srv/wine".into(), data_root: "/srv/daten".into(), hidden: vec![], ..Layout::bitsos() };
    let b = Map::build(&other, &Letters::default(), &[]).map;
    assert_eq!(win(&a, "/data/x"), "D:\\x");
    assert_eq!(win(&b, "/srv/daten/x"), "D:\\x");
    assert_eq!(win(&b, "/srv/wine/drive_c/x"), "C:\\x");
    assert!(b.to_windows(Path::new("/data/x")).is_err());
    assert!(a.to_windows(Path::new("/srv/daten/x")).is_err());
    assert_eq!(win(&a, "/data/x"), "D:\\x", "building b changed nothing in a");
}

#[test]
fn drives_come_in_letter_order_whatever_the_mount_order() {
    let mut l = Letters::default();
    l.assign(&fat(1)).unwrap();
    l.assign(&fat(2)).unwrap();
    // F:'s stick is mounted before E:'s.
    let b = Map::build(&Layout::bitsos(), &l, &[vol("/media/f", Some(fat(2))), vol("/media/e", Some(fat(1)))]);
    let order: Vec<(char, &str)> = b.map.drives().iter().map(|d| (d.letter.as_char(), d.root.to_str().unwrap())).collect();
    assert_eq!(order, [('C', "/data/windows/drive_c"), ('D', "/data"), ('E', "/media/e"), ('F', "/media/f")]);
}

#[test]
fn every_map_has_c_and_d_and_never_a_b_or_z() {
    // The dosdevices writer relies on it: a map is never empty, always has C:, and A:, B:, Z: cannot be in it.
    let none = Map::build(&Layout::bitsos(), &Letters::default(), &[]);
    let letters: String = none.map.drives().iter().map(|d| d.letter.as_char()).collect();
    assert_eq!(letters, "CD");
    let mut l = Letters::default();
    let vols: Vec<Volume> = (0..30).map(|i| vol(&format!("/media/s{i}"), Some(fat(i)))).collect();
    for v in &vols {
        let _ = l.assign(v.id.as_ref().unwrap());
    }
    let all: String = Map::build(&Layout::bitsos(), &l, &vols).map.drives().iter().map(|d| d.letter.as_char()).collect();
    assert_eq!(all, "CDEFGHIJKLMNOPQRSTUVWXY");
}

/// is_hidden tells the file view which folders a drive keeps out of BitsOS's own views; C: below the hidden prefix is not hidden
#[test]
fn hidden_folders_for_the_file_view() {
    let m = map();
    for p in ["/data/system", "/data/windows", "/data/appdata/laufwerke", "/data/windows/dosdevices", "/data/lost+found", "/data/bitsos-access", "/data/leistung"] {
        assert!(m.is_hidden(Path::new(p)), "{p}");
    }
    for p in ["/data", "/data/Bilder", "/data/windows/drive_c", "/data/windows/drive_c/Program Files", "/media/Mein Stick/system", "/etc"] {
        assert!(!m.is_hidden(Path::new(p)), "{p}");
    }
}

/// windows_kind tells programs (.exe) and installers (.msi) in any case, only by an absolute path
#[test]
fn windows_programs_by_their_extension() {
    use crate::{WindowsKind, windows_kind};
    assert_eq!(windows_kind("/data/Setup.EXE"), Ok(WindowsKind::Program));
    assert_eq!(windows_kind("/data/office.Msi"), Ok(WindowsKind::Installer));
    assert!(windows_kind("setup.exe").unwrap_err().contains("ganzen Pfad"));
    assert!(windows_kind("/data/readme.txt").unwrap_err().contains("kein Windows-Programm"));
    assert!(windows_kind("/data/exe").is_err());
}
