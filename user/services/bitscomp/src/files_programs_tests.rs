//! Wave 61: the library's programs in the file view (Georg 27.11.): "Anderes Programm wählen …" and Brave for
//! pictures; bitscomp's side sends the library's one index.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::files_menu::{Act, Kind};
use crate::files_model::{Cmd, View};
use crate::files_test_fix as fix;
use crate::files_wire::LibProgram;

fn lib(id: &str, name: &str, argv: &[&str], windows: bool) -> LibProgram {
    LibProgram { id: id.into(), name: name.into(), argv: argv.iter().map(|s| s.to_string()).collect(), windows, generic: String::new(), keywords: Vec::new(), program: String::new(), mime_types: Vec::new(), desktop_ids: Vec::new(), file_exec: None }
}

fn library() -> Vec<LibProgram> {
    vec![
        lib("brave", "Brave", &["/boot/BITSOS2/bin/brave"], false),
        lib("libreoffice", "LibreOffice", &["/boot/BITSOS2/bin/libreoffice"], false),
        lib("wine-notepad", "Editor", &["/bin/bitsrun", "--windows", "C:\\windows\\notepad.exe"], true),
    ]
}

fn picked(name: &str) -> View {
    let mut v = fix::in_bilder();
    v.sel.only(name.as_ref());
    v.programs = library();
    v
}

fn texts(v: &View, k: Kind) -> Vec<(String, Act, bool)> {
    v.menu_entries(k).into_iter().filter_map(|e| e.look.text.map(|t| (t, e.act, e.look.enabled))).collect()
}

fn argv(a: &[&str]) -> Vec<OsString> {
    a.iter().map(OsString::from).collect()
}

/// "Anderes Programm wählen …" opens its dialog (files_pick) with the library's programs in the library's order;
/// the one chosen opens the file as its last argument, a Windows program by the Windows path
#[test]
fn another_program_offers_the_librarys_programs() {
    let mut v = picked("Sonnenuntergang.jpg");
    let p = PathBuf::from("/data/Bilder/Sonnenuntergang.jpg");
    v.open_menu(Kind::Item, (400.0, 300.0));
    v.menu_hover(0, 1);
    v.choices = Some((p.clone(), Ok(Vec::new())));
    let sub = texts(&v, Kind::OpenWith);
    let other = sub.iter().position(|(t, ..)| t == "Anderes Programm wählen …").expect("the entry");
    assert!(sub[other].2, "on with the library's programs");
    assert_eq!(sub[other].1, Act::Other);
    assert!(v.menu_act(1, other + 1).is_empty(), "it opens the dialog, starts nothing");
    assert!(v.menu.is_none(), "the menu closed");
    let look = v.look().unwrap().pick.expect("the dialog");
    assert_eq!(look.rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Brave", "LibreOffice", "Editor"], "the library's order");
    assert_eq!(v.pick.as_ref().map(|k| k.file.clone()), Some(p.clone()));
    let mut v = picked("Sonnenuntergang.jpg");
    assert_eq!(v.open_other(1, &p), vec![Cmd::Open(argv(&["/boot/BITSOS2/bin/libreoffice", "/data/Bilder/Sonnenuntergang.jpg"]))]);
    assert_eq!(v.open_other(2, &p), vec![Cmd::Open(argv(&["/bin/bitsrun", "--windows", "C:\\windows\\notepad.exe", "D:\\Bilder\\Sonnenuntergang.jpg"]))]);
    let mut v = picked("Sonnenuntergang.jpg");
    v.room = bitsfiles::Room::BitsOs;
    assert!(v.open_other(2, &p).is_empty() && v.note.as_deref().is_some_and(|n| n.contains("Windows-Pfad")), "no Windows path, no start: {:?}", v.note);
    v.programs.clear();
    let sub = texts(&v, Kind::OpenWith);
    assert!(!sub.last().unwrap().2, "without programs the entry is off");
}

/// Pictures open with Brave (the library's) as their default until BitsOS has a picture viewer; the engine's own Brave goes, its others stay behind; other files and a library without Brave keep the engine's list
#[test]
fn brave_is_the_default_for_pictures() {
    let v = picked("Sonnenuntergang.jpg");
    let p = PathBuf::from("/data/Bilder/Sonnenuntergang.jpg");
    let prog = |n: &str, d| bitsfiles::Program { id: n.into(), name: n.into(), argv: vec![n.into()], default: d };
    let got = v.with_picture_default(&p, vec![prog("Bildbetrachter", true), prog("Brave", false)]);
    let shown: Vec<(&str, bool)> = got.iter().map(|x| (x.name.as_str(), x.default)).collect();
    assert_eq!(shown, [("Brave", true), ("Bildbetrachter", false)]);
    assert_eq!(got[0].argv, argv(&["/boot/BITSOS2/bin/brave", "/data/Bilder/Sonnenuntergang.jpg"]));
    assert_eq!(v.with_picture_default(&p, Vec::new()).len(), 1, "also where the engine knows no program for the type (V2 has no globs2)");
    let txt = PathBuf::from("/data/Bilder/liesmich.txt");
    assert_eq!(v.with_picture_default(&txt, vec![prog("Editor", true)]), vec![prog("Editor", true)]);
    let mut w = picked("Sonnenuntergang.jpg");
    w.programs.retain(|x| x.id != "brave");
    assert_eq!(w.with_picture_default(&p, vec![prog("Bildbetrachter", true)]), vec![prog("Bildbetrachter", true)]);
    for n in ["a.JPEG", "b.png", "c.webp", "d.HEIC"] {
        assert_eq!(v.with_picture_default(&PathBuf::from("/data").join(n), Vec::new()).len(), 1, "{n}");
    }
}

/// bitscomp sends the library's programs that take files: not its own pages, not Steam's games; a Wine program
/// marked; each with its MIME types, desktop file ids and how its Exec opens a file
#[test]
fn the_compositor_sends_the_librarys_programs() {
    let mut ix = crate::library::Index::builtin();
    let builtin = ix.entries.len();
    let mut e = ix.entries[0].clone();
    e.id = "brave".into();
    e.name = "Brave".into();
    e.exec = vec!["/boot/BITSOS2/bin/brave".into()];
    e.source = crate::library::Source::Stick;
    e.mime_types = vec!["text/html".into()];
    e.desktop_ids = vec!["brave.desktop".into()];
    e.file_exec = Some(crate::library::FileExec { head: vec!["/bin/sh".into(), "/boot/BITSOS2/bin/brave".into()], line: "brave %U".into(), icon: String::new(), location: "/boot/BITSOS2/bin/brave.desktop".into() });
    let mut w = e.clone();
    w.id = "notepad".into();
    w.source = crate::library::Source::Wine;
    ix.entries.extend([e.clone(), w]);
    let sent = crate::files_page::programs_of(&ix);
    assert!(builtin > 0);
    assert_eq!(sent.iter().map(|p| (p.id.as_str(), p.windows)).collect::<Vec<_>>(), [("brave", false), ("notepad", true)]);
    assert_eq!(sent[0].argv, ["/boot/BITSOS2/bin/brave"]);
    assert_eq!((&sent[0].mime_types, &sent[0].desktop_ids, &sent[0].file_exec), (&e.mime_types, &e.desktop_ids, &e.file_exec), "what Öffnen mit needs (Georg 28.11.)");
}

/// PK-F (Georg 08.12.: "Datei öffnen, BitsOS installiert"): a package file's first choice is "Installieren", the
/// Programme page with the file's plan (its path as given); another file gets no such entry.
#[test]
fn a_package_file_offers_installieren_first() {
    let v = picked("Sonnenuntergang.jpg");
    let other = bitsfiles::Program { id: "ark".into(), name: "Ark".into(), argv: argv(&["/bin/ark"]), default: true };
    let p = PathBuf::from("/data/home/1000/Downloads/Pfdemo-1.0-1-x86_64.pkg.tar.zst");
    let got = v.with_package_install(&p, vec![other.clone()]);
    assert_eq!(got.iter().map(|p| (p.name.as_str(), p.default)).collect::<Vec<_>>(), [("Installieren", true), ("Ark", false)]);
    let want = crate::page_app::argv("programme/datei/data/home/1000/Downloads/Pfdemo-1.0-1-x86_64.pkg.tar.zst");
    assert_eq!(got[0].argv, want.iter().map(OsString::from).collect::<Vec<_>>());
    assert_eq!(v.with_package_install(&PathBuf::from("/data/x.tar.zst"), vec![other.clone()]), vec![other]);
}
