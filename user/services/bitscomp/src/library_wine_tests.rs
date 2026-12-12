//! Wave 53: Wine's programs in the library, from a fake Windows folder: the menu entry as Wine 11's winemenubuilder
//! wrote it on this host (a shortcut saved in a scratch prefix with XDG_CURRENT_DESKTOP set, 26.11.; only the prefix
//! path is replaced), its icon, the shortcuts without an entry, and what is left out.

use std::path::Path;

use super::*;
use crate::library::tests::{png, scratch, write};
use crate::library::{IconCache, Roots, decode_icons, scan};

/// The file winemenubuilder wrote for `Start Menu/Programs/Testprogramm/Notizblock Test.lnk`.
const WRITTEN: &str = "[Desktop Entry]\nName=Notizblock Test\nExec=env \"WINEPREFIX=PFX\" wine \"C:\\\\\\\\ProgramData\\\\\\\\Microsoft\\\\\\\\Windows\\\\\\\\Start Menu\\\\\\\\Programs\\\\\\\\Testprogramm\\\\\\\\Notizblock Test.lnk\"\nType=Application\nStartupNotify=true\nIcon=8FC1_notepad.0\nStartupWMClass=notepad.exe\n";

fn roots(d: &Path) -> (Roots, Folders) {
    let f = Folders { home: d.join("home/1000"), prefix: d.join("windows") };
    let r = Roots { bin: d.join("bin"), apps: d.join("apps"), path: String::new(), steam: None, wine: Some(f.clone()) };
    (r, f)
}

fn menu(f: &Folders, rel: &str, text: &str) {
    write(&f.menu().join(rel), &text.replace("PFX", &f.prefix.to_string_lossy()));
}

#[test]
fn wines_menu_entry_becomes_a_library_program_that_starts_through_the_launcher() {
    let d = scratch("wine-source");
    let (r, f) = roots(&d);
    menu(&f, "Testprogramm/Notizblock Test.desktop", WRITTEN);
    let icon = f.icons().join("hicolor/256x256/apps/8FC1_notepad.0.png");
    std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
    std::fs::write(&icon, png(1, 1, 6, 8, &[0, 10, 200, 30, 255], &[])).unwrap();
    write(&f.icons().join("hicolor/48x48/apps/8FC1_notepad.0.png"), "smaller, not taken");
    let mut s = scan(&r, &|_| false);
    let e = s.index.entries.iter().find(|e| e.source == Source::Wine).expect("the Wine entry").clone();
    assert_eq!((e.id.as_str(), e.name.as_str(), e.address.as_str()), ("wine-testprogramm-notizblock-test", "Notizblock Test", "programm/wine-testprogramm-notizblock-test"));
    let lnk = "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Testprogramm\\Notizblock Test.lnk";
    assert_eq!(e.exec, ["wine", lnk], "Wine's own Exec, the prefix and Wine's loader word gone");
    assert_eq!((e.wm_class.as_str(), e.generic.as_str()), ("notepad.exe", GENERIC));
    assert!(e.owns("notepad.exe"), "its windows are known by StartupWMClass");
    assert_eq!(e.icon, Icon::Pending(icon.clone()), "the 256 px icon, the smallest at least a tile");
    assert_eq!(e.source.word(), "wine");
    decode_icons(&mut s.index, &mut IconCache::default(), &mut s.notes);
    let e = s.index.entries.iter().find(|e| e.source == Source::Wine).unwrap();
    assert!(matches!(&e.icon, Icon::Image(p, _) if *p == icon), "{:?} {:?}", e.icon, s.notes);
    // The start search and the address bar read the same index.
    assert_eq!(s.index.matches("notiz").first().map(|e| e.id.as_str()), Some("wine-testprogramm-notizblock-test"));
    assert!(s.index.matches("windows").iter().any(|e| e.source == Source::Wine), "found as a Windows program");
    assert!(s.index.by_address("programm/wine-testprogramm-notizblock-test").is_some());
    assert!(s.dirs.contains(&f.menu().join("Testprogramm")), "the folder of the shortcut is watched: {:?}", s.dirs);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn shortcuts_without_an_entry_come_in_and_foreign_or_hidden_entries_stay_out() {
    let d = scratch("wine-lnk");
    let (r, f) = roots(&d);
    menu(&f, "Spiele/Über Tetris.desktop", WRITTEN);
    // Another Windows folder, a variable the launcher drops, no prefix at all, not Wine, hidden: left out.
    menu(&f, "Fremd.desktop", &WRITTEN.replace("PFX", "/home/x/.wine").replace("Name=Notizblock Test", "Name=Fremd"));
    menu(&f, "Debug.desktop", &WRITTEN.replace("env ", "env WINEDEBUG=+all ").replace("Name=Notizblock Test", "Name=Debug"));
    menu(&f, "Ohne.desktop", "[Desktop Entry]\nType=Application\nName=Ohne\nExec=wine C:\\\\\\\\x.exe\n");
    menu(&f, "Andere.desktop", "[Desktop Entry]\nType=Application\nName=Andere\nExec=env WINEPREFIX=PFX steam\n");
    menu(&f, "Versteckt.desktop", &WRITTEN.replace("Name=Notizblock Test", "Name=Versteckt\nNoDisplay=true"));
    let all = f.prefix.join("drive_c/ProgramData").join(START_MENU);
    let own = f.prefix.join("drive_c/users/georg/AppData/Roaming").join(START_MENU);
    write(&all.join("Spiele/Notizblock Test.lnk"), "an entry has this name: the entry wins");
    write(&own.join("Werkzeug/Rechner.LNK"), "no entry: the shortcut itself");
    write(&f.prefix.join("drive_c/users/Public/AppData/Roaming").join(START_MENU).join("Nein.lnk"), "Public is no person");
    let s = scan(&r, &|_| false);
    let wine: Vec<(&str, &str)> = s.index.entries.iter().filter(|e| e.source == Source::Wine).map(|e| (e.id.as_str(), e.name.as_str())).collect();
    assert_eq!(wine, [("wine-spiele-uber-tetris", "Notizblock Test"), ("wine-lnk-werkzeug-rechner", "Rechner")], "A-Z");
    let rechner = s.index.entries.iter().find(|e| e.name == "Rechner").unwrap();
    assert_eq!(rechner.exec, ["wine", &own.join("Werkzeug/Rechner.LNK").to_string_lossy()]);
    assert_eq!(rechner.icon, Icon::Fallback('R'));
    for (file, why) in [("Fremd", "its Windows folder is /home/x/.wine"), ("Debug", "sets WINEDEBUG"), ("Ohne", "names no WINEPREFIX"), ("Andere", "starts steam, not wine"), ("Versteckt", "not shown: NoDisplay=true")] {
        assert!(s.notes.iter().any(|n| n.contains(&format!("{file}.desktop")) && n.contains(why)), "{file}: {:?}", s.notes);
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_windows_folder_that_is_not_there_yet_is_watched_from_its_nearest_parent() {
    let d = scratch("wine-none");
    let (r, f) = roots(&d);
    let s = scan(&r, &|_| false);
    assert!(s.index.entries.iter().all(|e| e.source != Source::Wine));
    assert!(s.dirs.contains(&d), "the nearest existing parent of the missing folders: {:?}", s.dirs);
    assert!(s.notes.iter().all(|n| !n.starts_with("wine:")), "a missing Windows folder is no problem: {:?}", s.notes);
    assert_eq!(f.start_menus(&mut crate::library::Scan::default()).len(), 1, "without users only ProgramData's");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn ids_are_address_words() {
    assert_eq!(slug(Path::new("Spiele/Über Tetris.desktop")), "spiele-uber-tetris");
    assert_eq!(slug(Path::new("A  B/(x86) C.lnk")), "a-b-x86-c");
}

/// What follows `wine` in an Exec is passed on as it is, whatever form (written here by hand, not by Wine): a
/// shortcut by its Linux path, `start …`, another of Wine's programs; env takes the last WINEPREFIX.
#[test]
fn whatever_follows_wine_in_an_exec_is_passed_on() {
    let pfx = Path::new("/data/windows");
    let w = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    let ok = |s: &str| wine_exec(&w(s), pfx);
    assert_eq!(ok("env WINEPREFIX=/data/windows wine start /unix /data/windows/drive_c/x.lnk"), Ok(w("wine start /unix /data/windows/drive_c/x.lnk")));
    assert_eq!(ok("/usr/bin/env WINEPREFIX=/data/windows /usr/bin/wine winebrowser https://x"), Ok(w("wine winebrowser https://x")));
    assert_eq!(ok("env WINEPREFIX=/home/x/.wine WINEPREFIX=/data/windows wine a.exe"), Ok(w("wine a.exe")));
    assert!(ok("env WINEPREFIX=/data/windows WINEPREFIX=/home/x/.wine wine a.exe").unwrap_err().contains("/home/x/.wine"));
    assert!(ok("env WINEPREFIX=/data/windows wine").unwrap_err().contains("nothing to start"));
    assert!(ok("env WINEPREFIX=/data/windows").unwrap_err().contains("starts nothing"));
}

/// Georg 28.11.: a Wine menu entry's MimeType (where winemenubuilder wrote one) reaches the index, under the desktop
/// file id mimeapps.list knows it by (its path below applications/, a nested folder too); a shortcut has none;
/// neither has a `.desktop` Exec for files (a Windows program takes the file's Windows path)
#[test]
fn wines_entries_bring_their_mime_types() {
    let d = scratch("wine-mime");
    let (r, f) = roots(&d);
    menu(&f, "Bilder/Malen.desktop", &WRITTEN.replace("Name=Notizblock Test", "Name=Malen").replace("Type=Application\n", "Type=Application\nMimeType=image/png;image/bmp;\n"));
    write(&f.start_menus(&mut Scan::default())[0].join("Spiel.lnk"), "lnk");
    let s = scan(&r, &|_| false);
    let malen = s.index.entries.iter().find(|e| e.name == "Malen").expect("the menu entry");
    assert_eq!(malen.mime_types, ["image/png", "image/bmp"]);
    assert_eq!(malen.desktop_ids, ["wine-Programs-Bilder-Malen.desktop"], "its path below applications/, as gio names it");
    assert!(malen.file_exec.is_none());
    let lnk = s.index.entries.iter().find(|e| e.name == "Spiel").expect("the shortcut");
    assert!(lnk.mime_types.is_empty() && lnk.file_exec.is_none());
    let _ = std::fs::remove_dir_all(&d);
}

/// A Wine menu entry with the program window keys gets no window and starts no service: they count for the stick and
/// installed packages only (a Wine program is never the program the kernel records for it), and a note says so.
#[test]
fn wines_entries_get_no_program_window() {
    let d = scratch("wine-window");
    let (r, f) = roots(&d);
    menu(&f, "Testprogramm/Notizblock Test.desktop", &format!("{WRITTEN}X-BitsOS-Window=notizblock\nX-BitsOS-Serve=dienst\n"));
    let s = scan(&r, &|_| false);
    let e = s.index.entries.iter().find(|e| e.source == Source::Wine).expect("the Wine entry");
    assert!(e.window.is_none());
    assert!(s.notes.iter().any(|n| n.contains("count for the stick and packages only, not for wine")), "{:?}", s.notes);
    let (start, twice) = crate::pwin::serve::wanted(&s.index, &Default::default());
    assert!(start.is_empty() && twice.is_empty(), "{start:?} {twice:?}");
    let _ = std::fs::remove_dir_all(&d);
}
