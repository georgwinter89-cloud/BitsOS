//! Wave 60: each of Explorer's keys and each menu entry of the file view reaches the right engine call (the
//! command the view hands to its process; the engine is not run), and the mouse's rules: click, Strg and Umschalt,
//! the double click, the right button's menus, the frame, dragging onto a folder and the wheel.

use std::path::PathBuf;
use std::time::Duration;

use bitsfiles::{Op, RoomKind};
use smithay::input::keyboard::Keysym as K;

use crate::files_input::{BTN_LEFT, BTN_RIGHT, Drop, Mods, drop_rule};
use crate::files_look::{Hit, Mode, Tool};
use crate::files_menu::{Act, Kind};
use crate::files_model::{Clip, Cmd, Focus, PasteTo, Place, View};
use crate::files_test_fix as fix;

const NONE: Mods = Mods { ctrl: false, shift: false, alt: false, logo: false };
const CTRL: Mods = Mods { ctrl: true, ..NONE };
const SHIFT: Mods = Mods { shift: true, ..NONE };
const ALT: Mods = Mods { alt: true, ..NONE };
const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, ..NONE };

fn key(v: &mut View, sym: K, m: Mods) -> Vec<Cmd> {
    v.key(sym, "", m, Duration::ZERO)
}

fn typed(v: &mut View, s: &str) {
    for c in s.chars() {
        v.key(K::from_char(c), &c.to_string(), NONE, Duration::ZERO);
    }
}

fn bilder(n: &str) -> PathBuf {
    PathBuf::from("/data/Bilder").join(n)
}

fn picked(name: &str) -> View {
    let mut v = fix::in_bilder();
    v.sel.only(name.as_ref());
    v
}

fn jobs(c: &[Cmd]) -> Vec<Op> {
    c.iter().filter_map(|c| if let Cmd::Job(_, op) = c { Some(op.clone()) } else { None }).collect()
}

/// Enter opens: a file with its default program, a folder by going into it, several folders and files each.
#[test]
fn enter_opens_what_is_selected() {
    let mut v = picked("Hafen.JPG");
    assert_eq!(key(&mut v, K::Return, NONE), vec![Cmd::OpenFile(bilder("Hafen.JPG"))]);
    let mut v = picked("Urlaub 2026");
    let c = key(&mut v, K::KP_Enter, NONE);
    assert_eq!(c[0], Cmd::List(bilder("Urlaub 2026")));
    let mut v = picked("Urlaub 2026");
    v.sel.set.insert("Familie.png".into());
    assert_eq!(key(&mut v, K::Return, NONE), vec![Cmd::OpenWindow(bilder("Urlaub 2026")), Cmd::OpenFile(bilder("Familie.png"))], "in the order shown");
}

/// Rücktaste and Alt+Links go back, Alt+Rechts forward, Alt+Oben one level up.
#[test]
fn back_forward_and_up_by_keys() {
    let mut v = fix::in_bilder();
    v.go(Place::Folder(bilder("Urlaub 2026")));
    assert_eq!(key(&mut v, K::BackSpace, NONE)[0], Cmd::List("/data/Bilder".into()));
    assert_eq!(key(&mut v, K::Right, ALT)[0], Cmd::List(bilder("Urlaub 2026")));
    assert_eq!(key(&mut v, K::Left, ALT)[0], Cmd::List("/data/Bilder".into()));
    assert_eq!(key(&mut v, K::Up, ALT)[0], Cmd::List("/data".into()));
}

/// F2 makes the name a field with the name before its extension selected; typing replaces it, Enter renames,
/// Esc leaves the name as it was.
#[test]
fn f2_renames() {
    let mut v = picked("Sonnenuntergang.jpg");
    assert!(key(&mut v, K::F2, NONE).is_empty());
    let f = v.rename.as_ref().unwrap().1.look(true);
    assert_eq!(f.sel, Some((0, 15)));
    typed(&mut v, "Abend");
    assert_eq!(jobs(&key(&mut v, K::Return, NONE)), [Op::Rename { path: bilder("Sonnenuntergang.jpg"), name: "Abend.jpg".into() }]);
    let mut v = picked("Urlaub 2026");
    key(&mut v, K::F2, NONE);
    assert_eq!(v.rename.as_ref().unwrap().1.look(true).sel, Some((0, 11)), "a folder's whole name");
    assert!(key(&mut v, K::Escape, NONE).is_empty());
    assert!(v.rename.is_none() && v.focus == Focus::List);
}

/// Entf moves into the Papierkorb; Strg+A selects all; Strg+C and Strg+X put the files on the clipboard (cut ones
/// are drawn faded), Strg+V pastes when the clipboard has files; Strg+Umschalt+C copies the Windows path in
/// quotes, as Explorer's "Als Pfad kopieren".
#[test]
fn delete_select_all_and_the_clipboard_keys() {
    let mut v = picked("Hafen.jpg");
    assert_eq!(jobs(&key(&mut v, K::Delete, NONE)), [Op::Delete { paths: vec![bilder("Hafen.jpg")] }]);
    key(&mut v, K::a, CTRL);
    assert_eq!(v.sel.len(), 8);
    let mut v = picked("Hafen.jpg");
    assert_eq!(key(&mut v, K::c, CTRL), vec![Cmd::Clip(Clip::Files { cut: false, paths: vec![bilder("Hafen.jpg")] })]);
    assert_eq!(key(&mut v, K::x, CTRL), vec![Cmd::Clip(Clip::Files { cut: true, paths: vec![bilder("Hafen.jpg")] })]);
    let crate::files_look::Content::Items(it) = v.look().unwrap().content else { panic!() };
    assert!(it.items.iter().any(|i| i.name == "Hafen.jpg" && i.cut));
    assert!(key(&mut v, K::v, CTRL).is_empty(), "nothing to paste");
    v.can_paste = true;
    assert_eq!(key(&mut v, K::v, CTRL), vec![Cmd::Paste(PasteTo::Folder("/data/Bilder".into()))]);
    assert_eq!(key(&mut v, K::C, CTRL_SHIFT), vec![Cmd::Clip(Clip::Text("\"D:\\Bilder\\Hafen.jpg\"".into()))]);
}

/// Strg+Umschalt+N asks for the new folder's free name, then makes it and renames it once it is listed; Alt+Enter
/// asks for the properties; F5 reads the folder again.
#[test]
fn new_folder_properties_and_f5() {
    let mut v = picked("Hafen.jpg");
    assert_eq!(key(&mut v, K::N, CTRL_SHIFT), vec![Cmd::NewFolder("/data/Bilder".into())]);
    assert_eq!(jobs(&v.new_folder_named("/data/Bilder".into(), "Neuer Ordner".into())), [Op::NewFolder { dir: "/data/Bilder".into(), name: "Neuer Ordner".into() }]);
    v.refresh();
    let seq = v.seq;
    let mut e = fix::bilder();
    e.push(fix::entry("/data/Bilder", "Neuer Ordner", true, 0));
    v.listed(seq, Ok(bitsfiles::Listing { dir: "/data/Bilder".into(), entries: e, hidden: 0, unreadable: Vec::new() }));
    assert_eq!(v.rename.as_ref().map(|(n, _)| n.clone()), Some("Neuer Ordner".into()), "F2 on the new folder");
    let mut v = picked("Hafen.jpg");
    assert_eq!(key(&mut v, K::Return, ALT), vec![Cmd::Props(bilder("Hafen.jpg"))]);
    assert_eq!(key(&mut v, K::F5, NONE), vec![Cmd::List("/data/Bilder".into())]);
}

/// Strg+L, F4 and Alt+D open the address line; Enter goes there (a Linux path too), Esc leaves it. Strg+F and F3
/// go to the search, whose text filters at once.
#[test]
fn the_address_line_and_the_search_by_keys() {
    for (sym, m) in [(K::l, CTRL), (K::F4, NONE), (K::d, ALT)] {
        let mut v = fix::in_bilder();
        key(&mut v, sym, m);
        assert_eq!(v.focus, Focus::Address, "{sym:?}");
        typed(&mut v, "E:\\");
        assert_eq!(key(&mut v, K::Return, NONE)[0], Cmd::List("/media/stick".into()), "typing replaced the selected path");
    }
    let mut v = fix::in_bilder();
    key(&mut v, K::F4, NONE);
    key(&mut v, K::Escape, NONE);
    assert!(v.address.is_none() && v.focus == Focus::List);
    for (sym, m) in [(K::f, CTRL), (K::F3, NONE)] {
        let mut v = fix::in_bilder();
        key(&mut v, sym, m);
        typed(&mut v, "jpg");
        assert_eq!(v.shown().len(), 3, "{sym:?}");
        key(&mut v, K::Escape, NONE);
        assert_eq!(v.shown().len(), 8);
    }
}

/// The arrows walk the list (Umschalt widens), in the grid views also sideways and by rows; typed letters jump.
#[test]
fn arrows_and_typed_letters() {
    let mut v = fix::in_bilder();
    key(&mut v, K::Down, NONE);
    key(&mut v, K::Down, NONE);
    assert!(v.sel.has("Urlaub 2026".as_ref()) && v.sel.len() == 1);
    key(&mut v, K::Down, SHIFT);
    assert_eq!(v.sel.len(), 2);
    key(&mut v, K::End, NONE);
    assert!(v.sel.has("Weihnachtskarte.webp".as_ref()));
    v.set_mode(Mode::Icons);
    key(&mut v, K::Home, NONE);
    key(&mut v, K::Right, NONE);
    assert!(v.sel.has("Urlaub 2026".as_ref()));
    key(&mut v, K::Down, NONE);
    let cols = v.grid().unwrap().cols;
    assert!(v.sel.has(v.names()[(1 + cols).min(7)]));
    v.key(K::s, "s", NONE, Duration::from_millis(5000));
    assert!(v.sel.has("Skizze Wohnzimmer.svg".as_ref()));
    v.key(K::o, "o", NONE, Duration::from_millis(5100));
    assert!(v.sel.has("Sonnenuntergang.jpg".as_ref()), "letters soon after each other are one name");
    v.key(K::h, "h", NONE, Duration::from_millis(9000));
    assert!(v.sel.has("Hafen.JPG".as_ref()), "a pause starts a new name");
}

/// Strg+Umschalt+2, 6 and 7 switch to large icons, details and tiles, as Explorer's view keys.
#[test]
fn the_view_keys() {
    let mut v = fix::in_bilder();
    v.key(K::quotedbl, "\"", CTRL_SHIFT, Duration::ZERO);
    assert_eq!(v.mode, Mode::Icons);
    v.key(K::slash, "/", CTRL_SHIFT, Duration::ZERO);
    assert_eq!(v.mode, Mode::Tiles);
    v.key(K::ampersand, "&", CTRL_SHIFT, Duration::ZERO);
    assert_eq!(v.mode, Mode::Details);
}

fn acts(v: &View, k: Kind) -> Vec<(String, Act, String, bool)> {
    v.menu_entries(k).into_iter().filter_map(|e| e.look.text.clone().map(|t| (t, e.act, e.look.key.clone(), e.look.enabled))).collect()
}

/// A file's menu has Ordner.dc.html's entries with Explorer's keys; a folder's has no "Öffnen mit"; each entry
/// does what its key does.
#[test]
fn the_menu_of_a_file_and_of_a_folder() {
    let v = picked("Sonnenuntergang.jpg");
    let names: Vec<(String, String)> = acts(&v, Kind::Item).into_iter().map(|(t, _, k, _)| (t, k)).collect();
    let want = [("Öffnen", "Enter"), ("Öffnen mit", ""), ("Ausschneiden", "Strg+X"), ("Kopieren", "Strg+C"), ("Pfad kopieren", "Strg+Umschalt+C"), ("Umbenennen", "F2"), ("In den Papierkorb", "Entf"), ("Eigenschaften", "Alt+Enter")];
    assert_eq!(names, want.map(|(a, b)| (a.to_string(), b.to_string())));
    let v = picked("Urlaub 2026");
    assert!(acts(&v, Kind::Item).iter().all(|(t, ..)| t != "Öffnen mit"));
    let p = bilder("Sonnenuntergang.jpg");
    let cases: [(Act, Vec<Cmd>); 6] = [
        (Act::Open, vec![Cmd::OpenFile(p.clone())]),
        (Act::Cut, vec![Cmd::Clip(Clip::Files { cut: true, paths: vec![p.clone()] })]),
        (Act::Copy, vec![Cmd::Clip(Clip::Files { cut: false, paths: vec![p.clone()] })]),
        (Act::CopyPath, vec![Cmd::Clip(Clip::Text("\"D:\\Bilder\\Sonnenuntergang.jpg\"".into()))]),
        (Act::Delete, vec![Cmd::Job(1, Op::Delete { paths: vec![p.clone()] })]),
        (Act::Props, vec![Cmd::Props(p.clone())]),
    ];
    for (a, want) in cases {
        let mut v = picked("Sonnenuntergang.jpg");
        assert_eq!(v.act(a, Kind::Item), want, "{a:?}");
    }
    let mut v = picked("Sonnenuntergang.jpg");
    v.act(Act::Rename, Kind::Item);
    assert_eq!(v.focus, Focus::Rename);
}

/// "Öffnen mit": the pointer on it asks the engine for the programs (once); its entries start a program with the
/// file, the default marked "Standard"; "Anderes Programm wählen …" is off while bitscomp sent no programs
/// (files_programs_tests has it with the library's).
#[test]
fn open_with_lists_the_programs_and_starts_one() {
    let mut v = picked("Sonnenuntergang.jpg");
    v.open_menu(Kind::Item, (400.0, 300.0));
    let p = bilder("Sonnenuntergang.jpg");
    assert_eq!(v.menu_hover(0, 1), vec![Cmd::Choices(p.clone())]);
    assert!(v.menu_hover(0, 1).is_empty(), "asked once");
    let prog = |n: &str, d| bitsfiles::Program { id: n.into(), name: n.into(), argv: vec![n.into(), p.clone().into_os_string()], default: d };
    v.choices = Some((p.clone(), Ok(vec![prog("Bildbetrachter", true), prog("Brave", false)])));
    let sub = acts(&v, Kind::OpenWith);
    assert_eq!(sub[0], ("Bildbetrachter".into(), Act::OpenWith(0), "Standard".into(), true));
    assert_eq!(sub.last().map(|(t, _, _, on)| (t.as_str(), *on)), Some(("Anderes Programm wählen …", false)));
    assert_eq!(v.menu_act(1, 1), vec![Cmd::Open(vec!["Brave".into(), p.into_os_string()])]);
    assert!(v.menu.is_none(), "the menu closes");
}

/// The empty area's menu: Neu, Einfügen, Sortieren, Ansicht, Aktualisieren; each does what the command bar's
/// lists do.
#[test]
fn the_menu_of_the_empty_area_and_the_command_bars_lists() {
    let mut v = fix::in_bilder();
    let names: Vec<String> = acts(&v, Kind::Empty).into_iter().map(|(t, ..)| t).collect();
    assert_eq!(names, ["Neu", "Einfügen", "Sortieren", "Ansicht", "Aktualisieren"]);
    assert!(!acts(&v, Kind::Empty)[1].3, "Einfügen only with files on the clipboard");
    assert_eq!(v.act(Act::NewFolder, Kind::New), vec![Cmd::NewFolder("/data/Bilder".into())]);
    assert_eq!(v.act(Act::Refresh, Kind::Empty), vec![Cmd::List("/data/Bilder".into())]);
    v.act(Act::SortBy(bitsfiles::By::Size), Kind::Sort);
    assert_eq!(v.order.by, bitsfiles::By::Size);
    v.act(Act::Descending(true), Kind::Sort);
    assert!(v.order.descending);
    let sort = acts(&v, Kind::Sort);
    assert_eq!(sort.iter().map(|(t, ..)| t.as_str()).collect::<Vec<_>>(), ["Name", "Änderungsdatum", "Typ", "Größe", "Aufsteigend", "Absteigend"]);
    v.act(Act::Mode(Mode::Tiles), Kind::View);
    assert_eq!(v.mode, Mode::Tiles);
    assert_eq!(v.act(Act::Hidden, Kind::View), vec![Cmd::List("/data/Bilder".into())]);
    assert!(v.show_hidden);
    let view = acts(&v, Kind::View);
    assert_eq!(view.iter().map(|(t, ..)| t.as_str()).collect::<Vec<_>>(), ["Details", "Kacheln", "Große Symbole", "Ausgeblendete Elemente"]);
    v.tool(Tool::New);
    assert_eq!(v.menu.as_ref().map(|m| m.kind), Some(Kind::New));
    v.tool(Tool::Details);
    assert!(v.pane);
    v.menu = None;
    let mut v = picked("Hafen.jpg");
    assert_eq!(jobs(&v.tool(Tool::Delete)), [Op::Delete { paths: vec![bilder("Hafen.jpg")] }]);
}

/// A menu by keys: the arrows move the highlight past the separators, Rechts opens a submenu, Enter acts, Esc
/// closes the submenu first.
#[test]
fn a_menu_by_keys() {
    let mut v = fix::in_bilder();
    v.open_menu(Kind::Empty, (500.0, 300.0));
    key(&mut v, K::Down, NONE);
    assert_eq!(v.menu.as_ref().unwrap().hl, Some(0));
    key(&mut v, K::Down, NONE);
    assert_eq!(v.menu.as_ref().unwrap().hl, Some(3), "Einfügen is off, the separator is passed");
    key(&mut v, K::Right, NONE);
    assert!(v.menu.as_ref().unwrap().sub.is_some_and(|s| s.1 == Kind::Sort));
    key(&mut v, K::Escape, NONE);
    assert!(v.menu.as_ref().is_some_and(|m| m.sub.is_none()));
    key(&mut v, K::Up, NONE);
    key(&mut v, K::Up, NONE);
    assert_eq!(key(&mut v, K::Return, NONE), vec![Cmd::List("/data/Bilder".into())], "up from Sortieren past the top: Aktualisieren");
    assert!(v.menu.is_none());
}

fn click(v: &mut View, h: Hit, m: Mods, t: u64) -> Vec<Cmd> {
    let (x, y) = fix::spot(v, h);
    let mut c = v.press(x, y, BTN_LEFT, m, Duration::from_millis(t));
    c.extend(v.release(x, y, BTN_LEFT, m));
    c
}

/// The mouse: a click selects one, Strg adds, Umschalt selects the range, a double click opens; a right click on
/// an unselected item selects it and opens its menu, on the empty area clears the selection and opens that menu.
#[test]
fn clicks_double_clicks_and_the_right_button() {
    let mut v = fix::in_bilder();
    click(&mut v, Hit::Item(2), NONE, 0);
    click(&mut v, Hit::Item(4), CTRL, 1000);
    assert_eq!(v.sel.len(), 2);
    click(&mut v, Hit::Item(6), SHIFT, 2000);
    assert_eq!(v.sel.len(), 3, "from the anchor (4) to 6");
    click(&mut v, Hit::Item(3), NONE, 3000);
    let c = click(&mut v, Hit::Item(3), NONE, 3200);
    assert_eq!(c, vec![Cmd::OpenFile(bilder("Hafen.JPG"))], "the second click soon after opens");
    let c = click(&mut v, Hit::Item(0), NONE, 5000);
    assert!(c.is_empty());
    assert_eq!(click(&mut v, Hit::Item(0), NONE, 5300)[0], Cmd::List(bilder("Bildschirmfotos")));
    let mut v = fix::in_bilder();
    let (x, y) = fix::spot(&v, Hit::Item(5));
    v.press(x, y, BTN_RIGHT, NONE, Duration::ZERO);
    assert!(v.sel.has("Skizze Wohnzimmer.svg".as_ref()));
    assert_eq!(v.menu.as_ref().map(|m| m.kind), Some(Kind::Item));
    v.press(x, y, BTN_LEFT, NONE, Duration::from_secs(9));
    assert!(v.menu.is_none(), "a click elsewhere only closes the menu");
    let (_, lay) = v.laid_out().unwrap();
    let crate::files_layout_body::Body::Items { grid, .. } = &lay.body else { panic!() };
    let (ex, ey) = (grid.view.x + 40.0, grid.view.bottom() - 10.0);
    v.press(ex, ey, BTN_RIGHT, NONE, Duration::ZERO);
    assert!(v.sel.set.is_empty());
    assert_eq!(v.menu.as_ref().map(|m| m.kind), Some(Kind::Empty));
}

/// A frame drawn on the empty area selects the rows it touches (with Strg against what was selected).
#[test]
fn the_frame_selects_what_it_touches() {
    let mut v = fix::in_bilder();
    let (_, lay) = v.laid_out().unwrap();
    let crate::files_layout_body::Body::Items { grid, cells, .. } = &lay.body else { panic!() };
    let (x0, y0) = (grid.view.x + 10.0, grid.view.bottom() - 6.0);
    let y1 = cells[5].1.y + 4.0;
    v.press(x0, y0, BTN_LEFT, NONE, Duration::ZERO);
    v.motion(x0 + 300.0, y1, NONE);
    assert!(v.look().unwrap().frame.is_some(), "the frame is drawn");
    v.release(x0 + 300.0, y1, BTN_LEFT, NONE);
    assert_eq!(v.sel.len(), 3, "rows 5, 6 and 7");
    assert!(v.sel.has("Skizze Wohnzimmer.svg".as_ref()) && v.sel.has("Weihnachtskarte.webp".as_ref()));
}

/// Explorer's drop rule: within one drive (letter) a move, onto another a copy; Strg copies, Umschalt moves;
/// onto the Papierkorb a delete.
#[test]
fn the_drop_rule() {
    assert_eq!(drop_rule(Some('D'), Some('D'), false, NONE), Drop::Move);
    assert_eq!(drop_rule(Some('D'), Some('E'), false, NONE), Drop::Copy);
    assert_eq!(drop_rule(Some('D'), Some('C'), false, NONE), Drop::Copy, "C: and D: are two drives, though on one volume");
    assert_eq!(drop_rule(Some('D'), Some('D'), false, CTRL), Drop::Copy);
    assert_eq!(drop_rule(Some('D'), Some('E'), false, SHIFT), Drop::Move);
    assert_eq!(drop_rule(Some('D'), None, true, CTRL), Drop::Delete);
    assert_eq!(drop_rule(None, None, false, NONE), Drop::Copy);
}

fn drag(v: &mut View, from: Hit, to: Hit, m: Mods) -> Vec<Cmd> {
    let (x, y) = fix::spot(v, from);
    let (tx, ty) = fix::spot(v, to);
    v.press(x, y, BTN_LEFT, NONE, Duration::ZERO);
    v.motion(x + 20.0, y + 20.0, m);
    v.motion(tx, ty, m);
    v.release(tx, ty, BTN_LEFT, m)
}

/// Dragging files onto a folder row moves them (one drive), onto the stick's row in the navigation pane copies
/// them, onto the Papierkorb deletes them; onto a file nothing happens.
#[test]
fn drag_and_drop_between_folders() {
    let mut v = fix::in_bilder();
    let c = drag(&mut v, Hit::Item(2), Hit::Item(1), NONE);
    assert_eq!(jobs(&c), [Op::Move { sources: vec![bilder("Familie.png")], to: bilder("Urlaub 2026") }]);
    let nav = |v: &View, name: &str| Hit::Nav(v.nav().iter().position(|(r, _)| r.text == name).unwrap());
    let mut v = fix::in_bilder();
    let to = nav(&v, "USB-Stick (E:)");
    assert_eq!(jobs(&drag(&mut v, Hit::Item(3), to, NONE)), [Op::Copy { sources: vec![bilder("Hafen.JPG")], to: "/media/stick".into(), room: RoomKind::Windows }]);
    let mut v = fix::in_bilder();
    let to = nav(&v, "Daten (D:)");
    assert_eq!(jobs(&drag(&mut v, Hit::Item(3), to, CTRL)), [Op::Copy { sources: vec![bilder("Hafen.JPG")], to: "/data".into(), room: RoomKind::Windows }]);
    let mut v = fix::in_bilder();
    let to = nav(&v, "Papierkorb");
    assert_eq!(jobs(&drag(&mut v, Hit::Item(3), to, NONE)), [Op::Delete { paths: vec![bilder("Hafen.JPG")] }]);
    let mut v = fix::in_bilder();
    assert!(drag(&mut v, Hit::Item(3), Hit::Item(4), NONE).is_empty());
}

/// The parts of the bars: Zurück, Vor, Eine Ebene höher, Aktualisieren, a crumb, the address field, the search,
/// a navigation row, a column head (sorts, a second click turns the order), the status line's view switches.
#[test]
fn the_bars_parts_by_the_mouse() {
    let mut v = fix::in_bilder();
    assert_eq!(click(&mut v, Hit::Up, NONE, 0)[0], Cmd::List("/data".into()));
    assert_eq!(click(&mut v, Hit::Back, NONE, 1000)[0], Cmd::List("/data/Bilder".into()));
    assert_eq!(click(&mut v, Hit::Forward, NONE, 2000)[0], Cmd::List("/data".into()));
    v.go_back();
    let seq = v.seq;
    v.listed(seq, Ok(bitsfiles::Listing { dir: "/data/Bilder".into(), entries: fix::bilder(), hidden: 0, unreadable: Vec::new() }));
    assert_eq!(click(&mut v, Hit::Refresh, NONE, 3000), vec![Cmd::List("/data/Bilder".into())]);
    assert_eq!(click(&mut v, Hit::Crumb(0), NONE, 4000)[0], Cmd::Pc);
    let mut v = fix::in_bilder();
    click(&mut v, Hit::Column(crate::files_look::Col::Size), NONE, 0);
    assert_eq!(v.order.by, bitsfiles::By::Size);
    click(&mut v, Hit::Column(crate::files_look::Col::Size), NONE, 5000);
    assert!(v.order.descending);
    click(&mut v, Hit::StatusView(Mode::Tiles), NONE, 9000);
    assert_eq!(v.mode, Mode::Tiles);
    click(&mut v, Hit::Search, NONE, 12000);
    assert_eq!(v.focus, Focus::Search);
    let mut v = fix::in_bilder();
    let (ax, ay) = fix::spot(&v, Hit::Crumb(1));
    let (_, lay) = v.laid_out().unwrap();
    let a = lay.address;
    v.press(a.right() - 20.0, ay, BTN_LEFT, NONE, Duration::ZERO);
    v.release(a.right() - 20.0, ay, BTN_LEFT, NONE);
    assert_eq!(v.focus, Focus::Address, "the field outside the crumbs turns into the path ({ax})");
    let mut v = fix::in_bilder();
    let n = v.nav().iter().position(|(_, p)| *p == Place::Trash).unwrap();
    assert_eq!(click(&mut v, Hit::Nav(n), NONE, 0)[0], Cmd::Trash);
}

/// The wheel scrolls three rows a notch and stops at the ends; the pointer over a row is its hover.
#[test]
fn the_wheel_and_the_hover() {
    let mut v = fix::in_bilder();
    let many: Vec<bitsfiles::Entry> = (0..400).map(|i| fix::entry("/data/Bilder", &format!("Bild {i}.png"), false, 100)).collect();
    let seq = v.seq;
    v.listed(seq, Ok(bitsfiles::Listing { dir: "/data/Bilder".into(), entries: many, hidden: 0, unreadable: Vec::new() }));
    v.wheel(3.0);
    assert_eq!(v.scroll, 3.0 * 38.0);
    v.wheel(-10.0);
    assert_eq!(v.scroll, 0.0);
    v.wheel(100_000.0);
    let crate::files_look::Content::Items(it) = v.look().unwrap().content else { panic!() };
    assert_eq!(it.first + it.items.len(), 400, "the end is on screen");
    let (x, y) = fix::spot(&v, Hit::Item(399));
    v.motion(x, y, NONE);
    assert_eq!(v.hover, Some(Hit::Item(399)));
}

/// The properties panel floats with its rows and "Schließen" (a click there or Esc closes it); the Details button
/// shows the selected item's lines in the pane at the right.
#[test]
fn the_properties_panel_and_the_details_pane() {
    let mut v = picked("Hafen.jpg");
    let rows = vec![("Typ".to_string(), "JPG-Bild".to_string()), ("Größe".to_string(), "5,6 MB".to_string())];
    v.props = Some(crate::files_look::CardLook { icon: crate::files_look::Ico::Image, title: "Hafen.jpg".into(), sub: "JPG-Bild".into(), rows });
    let (_, lay) = v.laid_out().unwrap();
    let p = lay.floats.props.as_ref().expect("the panel");
    assert_eq!((p.r.w, p.rows.len()), (crate::files_layout_float::PROPS_W, 2));
    click(&mut v, Hit::PropsClose, NONE, 0);
    assert!(v.props.is_none());
    v.props = Some(crate::files_look::CardLook { icon: crate::files_look::Ico::Image, title: "x".into(), sub: String::new(), rows: Vec::new() });
    key(&mut v, K::Escape, NONE);
    assert!(v.props.is_none(), "Esc closes it");
    click(&mut v, Hit::Tool(Tool::Details), NONE, 5000);
    let card = v.look().unwrap().details.expect("the Details pane");
    assert_eq!(card.title, "Hafen.jpg");
    assert!(card.rows.iter().any(|(k, val)| k == "Ort" && val == "D:\\Bilder"));
    let (_, lay) = v.laid_out().unwrap();
    assert_eq!(lay.details.map(|r| r.w), Some(crate::files_layout::DETAILS_W));
}

/// The copy window's question is modal for the keys as for the pointer (Windows' dialog): Entf, Rücktaste,
/// Strg+V, Strg+X, F2, Strg+A, Alt+Links and letters reach nothing behind it, the place stays and no job starts.
#[test]
fn no_key_reaches_the_view_behind_the_question() {
    let mut v = fix::in_bilder();
    v.sel.only("Familie.png".as_ref());
    v.can_paste = true;
    fix::asking(&mut v);
    let (place, sel, jobs) = (v.place.clone(), v.sel.clone(), v.jobs.len());
    for (sym, m) in [(K::Delete, NONE), (K::BackSpace, NONE), (K::v, CTRL), (K::x, CTRL), (K::F2, NONE), (K::a, CTRL), (K::Left, ALT), (K::F5, NONE), (K::n, CTRL_SHIFT)] {
        assert_eq!(key(&mut v, sym, m), vec![], "{sym:?} {m:?}");
    }
    typed(&mut v, "son");
    assert_eq!((v.place.clone(), v.sel.clone(), v.jobs.len()), (place, sel, jobs));
    assert_eq!(v.focus, Focus::List);
    assert!(v.rename.is_none() && v.clip.is_none());
}

/// Its parts by keys: Tab and the arrows walk the choices that act, the box "for all" and Abbrechen (Umschalt+Tab
/// back, round at the ends), the focused one is drawn with the ring; Leertaste ticks the box, Enter takes the
/// focused choice (on the box: the proposed one), Esc cancels.
#[test]
fn the_question_by_keys() {
    let mut v = fix::view();
    let id = fix::asking(&mut v);
    assert_eq!(v.copy_look().unwrap().focus, None, "no ring until a key moves");
    let focus = |v: &View| v.copy_look().unwrap().focus;
    key(&mut v, K::Tab, NONE);
    assert_eq!(focus(&v), Some(Hit::Choice(1)), "from the proposed replace to skip");
    key(&mut v, K::Down, NONE);
    key(&mut v, K::Tab, NONE);
    assert_eq!(focus(&v), Some(Hit::ForAll));
    assert_eq!(key(&mut v, K::space, NONE), vec![]);
    assert!(v.copy_look().unwrap().question.unwrap().for_all, "Leertaste ticks the box");
    assert_eq!(key(&mut v, K::Return, NONE), vec![Cmd::Answer(id, bitsfiles::Choice::Replace, true)], "Enter on the box: the proposed choice");
    key(&mut v, K::Tab, NONE);
    assert_eq!(focus(&v), Some(Hit::Button(crate::files_look::Btn::Cancel)));
    key(&mut v, K::Tab, NONE);
    assert_eq!(focus(&v), Some(Hit::Choice(0)), "round to the first");
    key(&mut v, K::ISO_Left_Tab, SHIFT);
    for _ in 0..3 {
        key(&mut v, K::Up, NONE);
    }
    assert_eq!(focus(&v), Some(Hit::Choice(1)), "back round: Abbrechen, the box, compare, skip");
    assert_eq!(key(&mut v, K::Return, NONE), vec![Cmd::Answer(id, bitsfiles::Choice::Skip, true)]);
    key(&mut v, K::Down, NONE);
    assert_eq!(key(&mut v, K::space, NONE), vec![], "Beide vergleichen");
    assert!(v.copy_look().unwrap().question.unwrap().compare.is_some());
    assert_eq!(key(&mut v, K::Escape, NONE), vec![Cmd::Answer(id, bitsfiles::Choice::Cancel, false)]);
}

/// Where "replace" cannot act, the keys skip it: Tab from skip goes on to the box, back from skip to Abbrechen.
#[test]
fn the_keys_skip_a_choice_that_cannot_act() {
    let mut v = fix::view();
    let id = fix::asking(&mut v);
    let j = v.jobs.iter_mut().find(|j| j.id == id).unwrap();
    j.question.as_mut().unwrap().replace = Err(bitsfiles::Error { kind: bitsfiles::Kind::NoTrash("kein Papierkorb".into()), path: None });
    key(&mut v, K::ISO_Left_Tab, SHIFT);
    assert_eq!(v.copy_look().unwrap().focus, Some(Hit::Button(crate::files_look::Btn::Cancel)), "back from skip, past replace");
    assert_eq!(key(&mut v, K::Return, NONE), vec![Cmd::Answer(id, bitsfiles::Choice::Cancel, false)]);
}

/// Alt+Enter on a tile of Dieser PC gives its properties, as the tile's menu entry does.
#[test]
fn alt_enter_on_a_tile_of_dieser_pc() {
    let mut v = fix::view();
    v.start_at(crate::files_proc::PC_WORD);
    for _ in 0..3 {
        key(&mut v, K::Right, NONE);
    }
    assert_eq!(v.pc_sel, Some(Hit::Drive(1)), "Downloads, C:, then D:");
    assert_eq!(key(&mut v, K::Return, ALT), vec![Cmd::Props(PathBuf::from("/data"))]);
    assert_eq!(v.act(Act::Props, Kind::Tile(Hit::Drive(1))), vec![Cmd::Props(PathBuf::from("/data"))], "the same as the menu's");
}
