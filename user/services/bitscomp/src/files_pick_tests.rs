//! Wave 63 (Georg 28.11.): "Anderes Programm wählen …" as a small dialog in each look: the library's programs with
//! a search field, run against the view's state; its parts' places as the layout gives them (no test plays the
//! person at the screen).

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use smithay::input::keyboard::Keysym as K;

use crate::files_input::Mods;
use crate::files_layout::Metrics;
use crate::files_layout_pick::{PICK_W, ROW_H, pick_box, rows_fit};
use crate::files_look::{Btn, Hit, PickHit, PickLook};
use crate::files_model::{Cmd, Focus, View};
use crate::files_test_fix as fix;
use crate::files_wire::LibProgram;

fn lib(id: &str, name: &str, generic: &str, keywords: &[&str], argv: &[&str], windows: bool) -> LibProgram {
    LibProgram {
        id: id.into(),
        name: name.into(),
        argv: argv.iter().map(|s| s.to_string()).collect(),
        windows,
        generic: generic.into(),
        keywords: keywords.iter().map(|k| k.to_string()).collect(),
        program: argv.last().map_or(String::new(), |a| a.rsplit('/').next().unwrap_or(a).to_string()),
        mime_types: Vec::new(),
        desktop_ids: Vec::new(),
        file_exec: None,
    }
}

/// The library's programs A to Z, as bitscomp sends them.
fn library() -> Vec<LibProgram> {
    vec![
        lib("org.x.bild", "Bildbetrachter", "Bilder ansehen", &["foto"], &["/bin/bitsrun", "--exec", "/usr/bin/viewer", "bild"], false),
        lib("brave", "Brave", "Webbrowser", &["internet"], &["/bin/sh", "/boot/BITSOS2/bin/brave"], false),
        lib("wine-notepad", "Editor", "Windows-Programm", &["windows", "wine"], &["/bin/bitsrun", "--windows", "C:\\windows\\notepad.exe"], true),
        lib("gimp", "GIMP", "Bildbearbeitung", &["malen"], &["/bin/bitsrun", "--exec", "/usr/bin/gimp", "gimp"], false),
        lib("libreoffice", "LibreOffice", "Büro", &["office"], &["/bin/sh", "/boot/BITSOS2/bin/libreoffice"], false),
    ]
}

fn file() -> PathBuf {
    PathBuf::from("/data/Bilder/Sonnenuntergang.jpg")
}

/// The Windows look in D:\Bilder, the picture selected, the library's programs known, the dialog open for it.
fn open() -> View {
    let mut v = fix::in_bilder();
    v.sel.only("Sonnenuntergang.jpg".as_ref());
    v.programs = library();
    v.pick_open(file());
    v
}

fn key(v: &mut View, sym: K, text: &str) -> Vec<Cmd> {
    if v.bits.is_some() { v.bits_key(sym, text, Mods::default(), Duration::ZERO) } else { v.key(sym, text, Mods::default(), Duration::ZERO) }
}

fn typed(v: &mut View, s: &str) {
    for c in s.chars() {
        let sym = K::from(c as u32);
        assert!(key(v, sym, &c.to_string()).is_empty(), "typing {c} started something");
    }
}

fn pick(v: &mut View) -> PickLook {
    if v.bits.is_some() { v.bits_look().unwrap().pick.expect("the dialog") } else { v.look().unwrap().pick.expect("the dialog") }
}

fn names(l: &PickLook) -> Vec<&str> {
    l.rows.iter().map(|r| r.name.as_str()).collect()
}

fn opened(argv: &[&str]) -> Vec<Cmd> {
    vec![Cmd::Open(argv.iter().map(OsString::from).collect())]
}

/// The dialog shows every program of the library with Windows' words, the first highlighted, the search field
/// with the keys, the view dimmed; typing filters as the library's search does (name, GenericName, keyword), the
/// best highlighted; Enter opens the file with it and closes the dialog
#[test]
fn the_dialog_lists_the_library_and_its_search_filters() {
    let mut v = open();
    let l = pick(&mut v);
    assert_eq!(l.title, "Wie möchten Sie diese Datei öffnen?");
    assert_eq!(l.line, "Sonnenuntergang.jpg");
    assert_eq!(l.placeholder, "Apps durchsuchen");
    assert_eq!(names(&l), ["Bildbetrachter", "Brave", "Editor", "GIMP", "LibreOffice"]);
    assert_eq!(l.rows[0].sub, "Bilder ansehen");
    assert_eq!((l.hl, l.total, l.first), (Some(0), 5, 0));
    assert_eq!(l.buttons, [(Btn::Ok, "OK".to_string()), (Btn::Cancel, "Abbrechen".to_string())]);
    assert!(l.search.focused && v.focus == Focus::Pick);
    assert!(v.look().unwrap().dim, "the view waits behind it");
    typed(&mut v, "bild");
    assert_eq!(names(&pick(&mut v)), ["Bildbetrachter", "GIMP"], "the name first, then the GenericName");
    assert_eq!(pick(&mut v).hl, Some(0));
    key(&mut v, K::BackSpace, "");
    key(&mut v, K::BackSpace, "");
    key(&mut v, K::BackSpace, "");
    key(&mut v, K::BackSpace, "");
    typed(&mut v, "office");
    assert_eq!(names(&pick(&mut v)), ["LibreOffice"], "a keyword");
    let mut w = open();
    key(&mut w, K::Down, "");
    key(&mut w, K::Down, "");
    w.paste_text("gimp\nzweite Zeile");
    assert_eq!((names(&pick(&mut w)), pick(&mut w).hl), (vec!["GIMP"], Some(0)), "a paste filters as typing does");
    assert_eq!(key(&mut v, K::Return, ""), opened(&["/bin/sh", "/boot/BITSOS2/bin/libreoffice", "/data/Bilder/Sonnenuntergang.jpg"]));
    assert!(v.pick.is_none() && v.look().unwrap().pick.is_none() && !v.look().unwrap().dim, "closed");
    assert_eq!(v.focus, Focus::List);
}

/// The arrows and Bild auf/ab walk the list and keep the highlight on screen in a low window; the wheel scrolls
/// the list alone; a Windows program gets the Windows path; a search that finds nothing highlights nothing and
/// Enter and OK start nothing
#[test]
fn the_keys_walk_the_list_and_a_search_without_hits_starts_nothing() {
    let mut v = open();
    // A window with room for two or three rows of the list.
    let m = Metrics::new(v.geo.as_ref().unwrap());
    let (_, dh) = crate::files_layout::design_size(v.size, &m);
    v.size.1 = ((2.0 * ROW_H + 340.0) * v.size.1 as f32 / dh) as i32;
    let fit = pick(&mut v).fit;
    assert!((1..5).contains(&fit), "fewer rows than programs: {fit}");
    for _ in 0..3 {
        key(&mut v, K::Down, "");
    }
    let l = pick(&mut v);
    assert_eq!(l.hl, Some(3));
    assert!(l.first <= 3 && 3 < l.first + fit, "the highlight on screen: {} {fit}", l.first);
    assert_eq!(l.rows.len(), fit);
    key(&mut v, K::Page_Down, "");
    assert_eq!(pick(&mut v).hl, Some(4), "clamped at the last");
    key(&mut v, K::Page_Up, "");
    key(&mut v, K::Page_Up, "");
    key(&mut v, K::Page_Up, "");
    assert_eq!((pick(&mut v).hl, pick(&mut v).first), (Some(0), 0));
    v.wheel(10.0);
    assert_eq!((pick(&mut v).hl, pick(&mut v).first), (Some(0), 5 - fit), "the wheel scrolls, clamped; the highlight stays");
    v.wheel(-10.0);
    assert_eq!(pick(&mut v).first, 0);
    let mut v = open();
    key(&mut v, K::Down, "");
    key(&mut v, K::Down, "");
    assert_eq!(key(&mut v, K::Return, ""), opened(&["/bin/bitsrun", "--windows", "C:\\windows\\notepad.exe", "D:\\Bilder\\Sonnenuntergang.jpg"]));
    let mut v = open();
    typed(&mut v, "xyz");
    let l = pick(&mut v);
    assert!(l.rows.is_empty() && l.hl.is_none() && l.total == 0);
    assert_eq!(l.empty, "Kein Programm gefunden");
    assert!(key(&mut v, K::Return, "").is_empty() && v.pick.is_some(), "Enter with nothing found");
    assert!(v.pick_click(PickHit::Button(Btn::Ok)).is_empty() && v.pick.is_some(), "OK with nothing found");
}

/// Esc and Abbrechen close it with nothing started; the view's keys do not reach the view while it is open (Entf
/// edits the search, it deletes no file); a click on a row highlights it, a double click opens with it
#[test]
fn it_is_modal_and_closes_with_nothing_started() {
    let mut v = open();
    for sym in [K::Delete, K::F2, K::F5, K::Tab] {
        assert!(key(&mut v, sym, "").is_empty(), "{sym:?} reached the view");
    }
    assert!(v.jobs.is_empty() && v.rename.is_none());
    assert!(key(&mut v, K::Escape, "").is_empty());
    assert!(v.pick.is_none() && v.focus == Focus::List, "Esc closed it");
    let mut v = open();
    v.press = Some(crate::files_model::Press::Part(Hit::Pick(PickHit::Button(Btn::Cancel))));
    assert!(v.click(Hit::Pick(PickHit::Button(Btn::Cancel))).is_empty() && v.pick.is_none(), "Abbrechen closed it");
    let mut v = open();
    assert!(v.pick_press(PickHit::Row(3), false).is_empty());
    assert_eq!(pick(&mut v).hl, Some(3));
    assert_eq!(v.pick_press(PickHit::Row(3), true), opened(&["/bin/bitsrun", "--exec", "/usr/bin/gimp", "gimp", "/data/Bilder/Sonnenuntergang.jpg"]));
    assert!(v.pick.is_none());
    let mut v = open();
    v.pick_press(PickHit::Row(1), false);
    assert_eq!(v.click(Hit::Pick(PickHit::Button(Btn::Ok))), opened(&["/bin/sh", "/boot/BITSOS2/bin/brave", "/data/Bilder/Sonnenuntergang.jpg"]));
}

/// The BitsOS look's dialog has KDE's words and the same parts; its own keys (F3, Strg+H) do not reach the panes,
/// typed letters go into the search field
#[test]
fn the_bitsos_look_has_kdes_words() {
    let mut v = crate::files_bits_test_fix::view();
    v.programs = library();
    let f = v.selected().first().map(|e| e.path.clone()).expect("Hafen.jpg");
    v.open_menu(crate::files_menu::Kind::Item, (400.0, 300.0));
    v.act(crate::files_menu::Act::Other, crate::files_menu::Kind::Item);
    assert_eq!(v.pick.as_ref().map(|p| p.file.clone()), Some(f));
    let l = pick(&mut v);
    assert_eq!(l.title, "Öffnen mit");
    assert_eq!(l.line, "Wählen Sie das Programm aus, mit dem „Hafen.jpg“ geöffnet werden soll.");
    assert_eq!(l.placeholder, "Suchen …");
    assert!(v.bits_look().unwrap().dim);
    assert!(key(&mut v, K::F3, "").is_empty());
    assert!(!v.b().split(), "F3 did not split behind the dialog");
    typed(&mut v, "gimp");
    assert_eq!(names(&pick(&mut v)), ["GIMP"]);
}

/// The layout: the dialog inside the content and centred, 560 wide; the field, the list and the buttons inside it
/// one under the other; the rows inside the list one under the other; the buttons side by side at the right; a
/// point on each part hits it (a row by its place in the filtered list), elsewhere it is a panel (modal)
#[test]
fn the_dialogs_parts_lie_inside_it_and_hit_as_themselves() {
    for mut v in [open(), {
        let mut b = crate::files_bits_test_fix::view();
        b.programs = library();
        b.pick_open(file());
        b
    }] {
        let m = Metrics::new(v.geo.as_ref().unwrap());
        let (w, h) = crate::files_layout::design_size(v.size, &m);
        let mut l = pick(&mut v);
        l.first = 1;
        let b = pick_box(&l, &m, w, h);
        assert_eq!(b.r.w, PICK_W);
        assert!((b.r.x + b.r.w / 2.0 - w / 2.0).abs() < 1.0 && b.r.y >= 0.0 && b.r.bottom() <= h, "{:?} in {w}x{h}", b.r);
        let inside = |a: crate::files_layout::R, o: crate::files_layout::R| a.x >= o.x && a.y >= o.y && a.right() <= o.right() + 0.01 && a.bottom() <= o.bottom() + 0.01;
        for (n, r) in [("title", b.title), ("line", b.line), ("search", b.search), ("list", b.list)] {
            assert!(inside(r, b.r), "{n}");
        }
        assert!(b.title.bottom() <= b.line.y && b.line.bottom() <= b.search.y && b.search.bottom() <= b.list.y);
        assert_eq!(b.rows.len(), l.rows.len().min(l.fit));
        for (i, r) in b.rows.iter().enumerate() {
            assert!(inside(*r, b.list), "row {i}");
            assert_eq!(b.hit(r.x + 10.0, r.y + r.h / 2.0), Hit::Pick(PickHit::Row(1 + i)));
        }
        assert_eq!(b.buttons.iter().map(|(x, _)| *x).collect::<Vec<_>>(), [Btn::Ok, Btn::Cancel]);
        let (ok, cancel) = (b.buttons[0].1, b.buttons[1].1);
        assert!(ok.right() <= cancel.x && inside(ok, b.r) && inside(cancel, b.r) && ok.y >= b.list.bottom());
        assert_eq!(b.hit(cancel.x + 4.0, cancel.y + 4.0), Hit::Pick(PickHit::Button(Btn::Cancel)));
        assert_eq!(b.hit(b.search.x + 4.0, b.search.y + 4.0), Hit::Pick(PickHit::Search));
        assert_eq!(b.hit(b.title.x + 4.0, b.title.y + 4.0), Hit::Panel);
        assert_eq!(b.hit(2.0, 2.0), Hit::Panel, "outside it: modal");
        let hit = if v.bits.is_some() { v.bits_hit(2.0, 2.0) } else { v.laid_out().and_then(|(lk, lay)| lay.hit(&lk, 2.0, 2.0)) };
        assert_eq!(hit, Some(Hit::Panel), "the view's own hit test: nothing under the dialog");
    }
    assert_eq!(rows_fit(10_000.0, 7), 7, "never more rows than programs");
    assert_eq!(rows_fit(10.0, 7), 1, "at least one");
    assert_eq!(rows_fit(10_000.0, 0), 1);
}

/// The dialog's look and every part's hit cross the wire as themselves
#[test]
fn the_dialog_crosses_the_wire() {
    use crate::files_wire::{Dec, Enc, Frames, ToDesk, Wire, frame};
    let v = open();
    let look = v.look().unwrap();
    assert!(look.pick.is_some());
    let mut f = Frames::default();
    f.fill(&mut &frame(&ToDesk::Look(Box::new(look.clone())))[..]).unwrap();
    assert_eq!(f.next::<ToDesk>(), Some(Ok(ToDesk::Look(Box::new(look)))));
    for h in [Hit::Pick(PickHit::Row(7)), Hit::Pick(PickHit::Search), Hit::Pick(PickHit::Button(Btn::Ok)), Hit::Pick(PickHit::Button(Btn::Cancel))] {
        let mut e = Enc::default();
        h.put(&mut e);
        assert_eq!(Hit::get(&mut Dec::new(&e.0)), Ok(h));
    }
    let mut e = Enc::default();
    22u8.put(&mut e);
    3usize.put(&mut e);
    0usize.put(&mut e);
    assert!(Hit::get(&mut Dec::new(&e.0)).is_err(), "no such part");
}

/// Each look draws its dialog: the highlighted row accent-soft, a row's icon from the library (here its letter
/// square), the rest of the row not highlighted
#[test]
fn each_look_draws_the_highlighted_row() {
    let t = crate::theme::test_theme();
    for bits in [false, true] {
        let mut v = if bits { crate::files_bits_test_fix::view() } else { fix::in_bilder() };
        v.programs = library();
        v.pick_open(file());
        key(&mut v, K::Down, "");
        let l = pick(&mut v);
        let m = Metrics::new(v.geo.as_ref().unwrap());
        let (w, h) = crate::files_layout::design_size(v.size, &m);
        let b = pick_box(&l, &m, w, h);
        let icons: Vec<crate::library::Icon> = l.rows.iter().map(|r| crate::library::Icon::Fallback(crate::library::letter(&r.name))).collect();
        let c = if bits {
            crate::files_bits_draw_float::pick(&l, &b, None, &icons, &t, &m)
        } else {
            crate::files_draw_float::pick(&l, &b, None, &icons, &t, &m)
        };
        let margin = if bits { 1.0 } else { crate::deco::hud::BRACKET_OUT };
        let k = m.geo.board as f32;
        let at = |r: crate::files_layout::R, dx: f32| c.pixel(((r.x - b.r.x + margin + dx) * k) as i32, ((r.y - b.r.y + margin + r.h / 2.0) * k) as i32);
        assert_eq!(at(b.rows[1], b.rows[1].w - 12.0), crate::canvas::pack(t.accent_soft), "bits={bits}: the highlighted row");
        assert_ne!(at(b.rows[0], b.rows[0].w - 12.0), crate::canvas::pack(t.accent_soft), "bits={bits}: another row");
    }
}

/// A held Enter or Esc that closes the dialog arms no repeat (it would reach the view behind it and open the file
/// again); a held arrow walks the list
#[test]
fn a_held_enter_that_closes_it_does_not_repeat() {
    let now = std::time::Instant::now();
    for sym in [K::Return, K::Escape] {
        let mut v = open();
        let (repeat, _) = crate::files_proc::pressed(&mut v, (sym, "", Mods::default(), Duration::ZERO), true, 600, now);
        assert!(repeat.is_none(), "{sym:?}");
        assert!(v.pick.is_none());
    }
    let mut v = open();
    let (repeat, _) = crate::files_proc::pressed(&mut v, (K::Down, "", Mods::default(), Duration::ZERO), true, 600, now);
    assert!(repeat.is_some(), "an arrow repeats");
}
