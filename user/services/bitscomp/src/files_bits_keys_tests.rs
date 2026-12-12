//! Wave 61: every key of the BitsOS look and every entry of its menus reaches the engine call it stands for (as
//! Dolphin has them), the address as text completes folder names from the engine's answer, and a drive path
//! never opens there.

use std::path::PathBuf;

use bitsfiles::Op;
use smithay::input::keyboard::Keysym as K;

use crate::files_bits::BitsCmd;
use crate::files_bits_test_fix::{self as fix, HOME, alt, ctrl, key};
use crate::files_input::Mods;
use crate::files_look::{Hit, Mode};
use crate::files_menu::Kind;
use crate::files_model::{Clip, Cmd, Focus, PasteTo, Place};

fn bilder() -> PathBuf {
    PathBuf::from(HOME).join("Bilder")
}

/// The keys both looks share reach the same engine calls in this look: F2 renames, Entf into the Papierkorb,
/// Strg+C/X copy and cut the selection, Strg+V pastes, Strg+A selects all, F5 reads again, Alt+Hoch goes up,
/// Alt+Links and Alt+Rechts walk the history, Alt+Pos1 the person's folder.
#[test]
fn the_shared_keys_reach_their_engine_calls() {
    let mut v = fix::view();
    key(&mut v, K::F2, Mods::default());
    assert_eq!(v.focus, Focus::Rename, "F2 renames");
    key(&mut v, K::Escape, Mods::default());
    let del = key(&mut v, K::Delete, Mods::default());
    assert!(
        matches!(del.as_slice(), [Cmd::Job(_, Op::Delete { paths })] if *paths == [bilder().join("Hafen.jpg")]),
        "{del:?}"
    );
    let c = key(&mut v, K::c, ctrl());
    assert_eq!(c, [Cmd::Clip(Clip::Files { cut: false, paths: vec![bilder().join("Hafen.jpg")] })]);
    let x = key(&mut v, K::x, ctrl());
    assert_eq!(x, [Cmd::Clip(Clip::Files { cut: true, paths: vec![bilder().join("Hafen.jpg")] })]);
    v.can_paste = true;
    assert_eq!(key(&mut v, K::v, ctrl()), [Cmd::Paste(PasteTo::Folder(bilder()))]);
    key(&mut v, K::a, ctrl());
    assert_eq!(v.sel.len(), 12, "Strg+A");
    assert!(
        matches!(key(&mut v, K::F5, Mods::default()).as_slice(), [Cmd::Bits(BitsCmd::Devices), Cmd::List(p)] | [Cmd::List(p)] if *p == bilder()),
        "F5 reads again"
    );
    let up = key(&mut v, K::Up, alt());
    assert!(up.contains(&Cmd::List(PathBuf::from(HOME))), "Alt+Hoch: {up:?}");
    assert_eq!(v.place, Place::Folder(PathBuf::from(HOME)));
    key(&mut v, K::Left, alt());
    assert_eq!(v.place, Place::Folder(bilder()), "Alt+Links");
    key(&mut v, K::Right, alt());
    assert_eq!(v.place, Place::Folder(PathBuf::from(HOME)), "Alt+Rechts");
    v.go(Place::Folder(bilder()));
    key(&mut v, K::Home, alt());
    assert_eq!(v.place, Place::Folder(PathBuf::from(HOME)), "Alt+Pos1");
}

/// This look's own keys: F3 splits (and closes the split), Tab switches the side, F7 the tree, F9 the places,
/// F11 the information panel, Strg+H hidden files (both panes and the tree read again), Strg+1/2/3 the views,
/// Strg+F the search; F4 (Dolphin's terminal) and Explorer's view keys do nothing here.
#[test]
fn the_looks_own_keys() {
    let mut v = fix::view();
    assert_eq!(key(&mut v, K::F3, Mods::default()), [Cmd::Bits(BitsCmd::ListParked)]);
    assert!(v.b().split());
    assert_eq!(v.b().parked.as_ref().unwrap().place, Place::Folder(bilder()), "the second pane opens the same folder");
    assert_eq!(key(&mut v, K::Tab, Mods::default()), [Cmd::Bits(BitsCmd::Swap)]);
    key(&mut v, K::F3, Mods::default());
    assert!(!v.b().split(), "F3 closes the split");
    assert_eq!(key(&mut v, K::Tab, Mods::default()), Vec::<Cmd>::new(), "no side to switch to");
    let t = key(&mut v, K::F7, Mods::default());
    assert!(v.b().tree_on && t.contains(&Cmd::Bits(BitsCmd::Tree(PathBuf::from("/")))), "F7: {t:?}");
    key(&mut v, K::F9, Mods::default());
    assert!(!v.b().places, "F9");
    key(&mut v, K::F11, Mods::default());
    assert!(!v.b().info, "F11");
    key(&mut v, K::F3, Mods::default());
    let h = key(&mut v, K::h, ctrl());
    assert!(v.show_hidden, "Strg+H");
    assert!(
        h.contains(&Cmd::List(bilder()))
            && h.contains(&Cmd::Bits(BitsCmd::ListParked))
            && h.contains(&Cmd::Bits(BitsCmd::Tree(PathBuf::from("/")))),
        "both panes and the tree: {h:?}"
    );
    for (k, m) in [(K::_1, Mode::Icons), (K::_2, Mode::Tiles), (K::_3, Mode::Details)] {
        key(&mut v, k, ctrl());
        assert_eq!(v.mode, m, "Strg+{k:?}");
    }
    let before = v.mode;
    let shift_ctrl = Mods { ctrl: true, shift: true, ..Mods::default() };
    assert!(key(&mut v, K::_6, shift_ctrl).is_empty() && v.mode == before, "Explorer's view keys are not taken");
    assert!(key(&mut v, K::F4, Mods::default()).is_empty() && v.address.is_none(), "F4 is Dolphin's terminal: nothing");
    key(&mut v, K::f, ctrl());
    assert_eq!(v.focus, Focus::Search, "Strg+F");
}

/// Strg+L and F6 make the address text (the Linux path) and ask for its folder's subfolders; the engine's names
/// complete the typed one (hidden ones for a dot), Pfeil runter highlights, Tab takes, Enter goes, Esc goes back to
/// the crumbs.
#[test]
fn the_address_as_text_completes_folder_names() {
    for k in [(K::l, ctrl()), (K::F6, Mods::default())] {
        let mut v = fix::view();
        let out = key(&mut v, k.0, k.1);
        assert_eq!(v.address.as_ref().map(|f| f.text().to_string()), Some(format!("{HOME}/Bilder")));
        assert_eq!(out, [Cmd::Bits(BitsCmd::Complete(PathBuf::from(HOME)))], "{k:?}");
    }
    let mut v = fix::view();
    key(&mut v, K::l, ctrl());
    key(&mut v, K::End, Mods::default());
    for _ in 0.."Bilder".len() {
        key(&mut v, K::BackSpace, Mods::default());
    }
    v.complete_read(PathBuf::from(HOME), Ok(vec![".cache".into(), ".config".into(), "Bilder".into(), "Musik".into()]));
    assert_eq!(v.completions(), [format!("{HOME}/Bilder/"), format!("{HOME}/Musik/")], "no hidden ones without a dot");
    v.bits_key(K::period, ".", Mods::default(), std::time::Duration::ZERO);
    v.bits_key(K::c, "c", Mods::default(), std::time::Duration::ZERO);
    assert_eq!(v.completions(), [format!("{HOME}/.cache/"), format!("{HOME}/.config/")]);
    key(&mut v, K::Down, Mods::default());
    key(&mut v, K::Down, Mods::default());
    assert_eq!(v.b().complete.hl, Some(1));
    key(&mut v, K::Tab, Mods::default());
    assert_eq!(v.address.as_ref().unwrap().text(), format!("{HOME}/.config/"), "Tab takes the highlighted");
    let go = key(&mut v, K::Return, Mods::default());
    assert!(go.contains(&Cmd::List(PathBuf::from(HOME).join(".config"))), "{go:?}");
    assert!(v.address.is_none() && v.focus == Focus::List);
    key(&mut v, K::l, ctrl());
    key(&mut v, K::Escape, Mods::default());
    assert!(v.address.is_none(), "Esc: the crumbs again");
}

/// A drive path typed in a BitsOS room's file view says why instead of opening anything.
#[test]
fn a_drive_path_never_opens_here() {
    let mut v = fix::view();
    key(&mut v, K::l, ctrl());
    *v.address.as_mut().unwrap() = crate::files_field::Field::new("D:\\Bilder");
    assert!(key(&mut v, K::Return, Mods::default()).is_empty());
    assert!(v.note.as_deref().is_some_and(|n| n.contains("Laufwerksbuchstabe")), "{:?}", v.note);
    assert_eq!(v.place, Place::Folder(bilder()));
}

/// The menus' entries reach their engine calls in this look as in the other (the same menus: files_menu), named
/// with Dolphin's words, and the view menu names Dolphin's three views.
#[test]
fn the_menu_entries_reach_their_engine_calls() {
    let mut v = fix::view();
    let texts = |v: &crate::files_model::View, k: Kind| {
        v.menu_entries(k).into_iter().map(|e| e.look.text.unwrap_or_default()).collect::<Vec<_>>()
    };
    assert_eq!(texts(&v, Kind::View), ["Symbole", "Kompakt", "Details", "", "Versteckte Dateien"]);
    // Georg 28.11.: Dolphin's words in the context menus; the keys stay BitsOS's own.
    let keys = |v: &crate::files_model::View, k: Kind| v.menu_entries(k).into_iter().map(|e| e.look.key).collect::<Vec<_>>();
    assert_eq!(
        texts(&v, Kind::Item),
        ["Öffnen", "Öffnen mit", "", "Ausschneiden", "Kopieren", "Speicherort kopieren", "", "Umbenennen …", "In den Papierkorb verschieben", "", "Eigenschaften"]
    );
    assert_eq!(keys(&v, Kind::Item), ["Enter", "", "", "Strg+X", "Strg+C", "Strg+Umschalt+C", "", "F2", "Entf", "", "Alt+Enter"]);
    assert_eq!(texts(&v, Kind::Empty), ["Neu erstellen", "Einfügen", "", "Sortieren nach", "Ansichtsmodus", "", "Neu laden"]);
    assert_eq!(texts(&v, Kind::New), ["Ordner …"]);
    let act = |v: &mut crate::files_model::View, k: Kind, text: &str| {
        v.open_menu(k, (400.0, 300.0));
        let i = texts(v, k).iter().position(|t| t == text).unwrap_or_else(|| panic!("{text}"));
        v.menu_act(0, i)
    };
    assert!(matches!(act(&mut v, Kind::Item, "In den Papierkorb verschieben").as_slice(), [Cmd::Job(_, Op::Delete { .. })]));
    assert!(matches!(act(&mut v, Kind::Item, "Kopieren").as_slice(), [Cmd::Clip(Clip::Files { cut: false, .. })]));
    assert!(matches!(act(&mut v, Kind::Item, "Ausschneiden").as_slice(), [Cmd::Clip(Clip::Files { cut: true, .. })]));
    assert!(
        matches!(act(&mut v, Kind::Item, "Speicherort kopieren").as_slice(), [Cmd::Clip(Clip::Text(t))] if t.contains("/data/home/1000/Bilder/Hafen.jpg")),
        "real Linux paths"
    );
    assert_eq!(act(&mut v, Kind::Item, "Eigenschaften"), [Cmd::Props(bilder().join("Hafen.jpg"))]);
    assert_eq!(act(&mut v, Kind::Item, "Öffnen"), [Cmd::OpenFile(bilder().join("Hafen.jpg"))]);
    act(&mut v, Kind::Item, "Umbenennen …");
    assert_eq!(v.focus, Focus::Rename);
    v.rename = None;
    v.focus = Focus::List;
    assert_eq!(act(&mut v, Kind::New, "Ordner …"), [Cmd::NewFolder(bilder())]);
    assert!(matches!(act(&mut v, Kind::Empty, "Neu laden").as_slice(), [Cmd::List(p)] if *p == bilder()));
    act(&mut v, Kind::View, "Details");
    assert_eq!(v.mode, Mode::Details);
    assert!(act(&mut v, Kind::View, "Versteckte Dateien").contains(&Cmd::List(bilder())));
    assert!(v.show_hidden);
}

/// The look's own buttons: the view switch, Teilen, Suchen, the menu button (the folder's menu), the slider,
/// "Öffnen mit …" (the programs of the one file), a place, a crumb, the eject (a line: Georg's to decide).
#[test]
fn the_looks_buttons_reach_their_calls() {
    use crate::files_bits_look::BitsHit as B;
    let mut v = fix::view();
    v.click(Hit::Bits(B::View(Mode::Details)));
    assert_eq!(v.mode, Mode::Details);
    assert_eq!(v.click(Hit::Bits(B::Split)), [Cmd::Bits(BitsCmd::ListParked)]);
    v.click(Hit::Bits(B::Split));
    v.click(Hit::Bits(B::Search));
    assert_eq!(v.focus, Focus::Search);
    v.focus = Focus::List;
    v.click(Hit::Bits(B::Menu));
    assert_eq!(v.menu.as_ref().map(|m| m.kind), Some(Kind::Empty));
    v.menu = None;
    v.click(Hit::Bits(B::Slider(5)));
    assert_eq!(v.b().slider, 5);
    v.set_mode(Mode::Icons);
    assert_eq!(v.click(Hit::Bits(B::OpenWith)), [Cmd::Choices(bilder().join("Hafen.jpg"))]);
    assert_eq!(v.menu.as_ref().map(|m| m.kind), Some(Kind::OpenWith));
    v.menu = None;
    let dl = v.click(Hit::Bits(B::Place(2)));
    assert!(dl.contains(&Cmd::List(PathBuf::from(HOME).join("Downloads"))), "Orte's Downloads: {dl:?}");
    let c = v.click(Hit::Bits(B::Crumb(0)));
    assert!(c.contains(&Cmd::List(PathBuf::from(HOME))), "the crumb of the person's folder: {c:?}");
    assert_eq!(
        v.click(Hit::Bits(B::Eject(8))),
        [Cmd::Bits(BitsCmd::Eject(PathBuf::from("/media/stick")))],
        "the stick's eject asks bitseject for its mount point"
    );
    assert_eq!(v.note.as_deref(), Some(crate::files_bits_text::EJECTING));
    assert!(v.click(Hit::Bits(B::Eject(7))).is_empty(), "the data volume's row has no eject: nothing is asked");
}

/// Wave 63 (sticks): bitseject's answer is the status line; only a done eject reads the devices again (the stick's
/// row goes with the mount table), a refusal or an unreachable service leaves them.
#[test]
fn bitsejects_answer_is_the_status_line() {
    let mut v = fix::view();
    let ok = bitseject::Answer::yes(bitseject::say::SAFE);
    assert_eq!(v.bits_ejected(Ok(ok)), [Cmd::Bits(BitsCmd::Devices)]);
    assert_eq!(v.note.as_deref(), Some(bitseject::say::SAFE));
    assert!(v.bits_ejected(Ok(bitseject::Answer::no(bitseject::say::BUSY))).is_empty());
    assert_eq!(v.note.as_deref(), Some(bitseject::say::BUSY));
    assert!(v.bits_ejected(Err("Der Auswerf-Dienst ist nicht erreichbar (x).".into())).is_empty());
    assert_eq!(v.note.as_deref(), Some("Der Auswerf-Dienst ist nicht erreichbar (x)."));
}

/// Wave 61 integration: the BitsOS look's keys go through the same repeat decision as the Windows look's
/// (files_proc::pressed). A held Enter that answers the copy card's question arms no repeat, so none reaches the
/// pane behind it; once the question is gone, a held key repeats again.
#[test]
fn a_press_that_answers_the_cards_question_does_not_repeat() {
    use std::time::{Duration, Instant};
    let mut v = fix::view();
    let id = crate::files_test_fix::asking(&mut v);
    let now = Instant::now();
    let press = |v: &mut crate::files_model::View, sym: K| crate::files_proc::pressed(v, (sym, "", Mods::default(), Duration::ZERO), true, 600, now);
    assert!(v.asks());
    let (repeat, c) = press(&mut v, K::Return);
    assert!(repeat.is_none(), "the press on the question arms nothing");
    assert_eq!(c, vec![Cmd::Answer(id, bitsfiles::Choice::Replace, false)], "the BitsOS look's keys answer the card");
    v.job_state(id, bitsfiles::Progress::default(), None);
    assert!(!v.asks());
    assert_eq!(press(&mut v, K::Down).0, Some((now + Duration::from_millis(600), Duration::ZERO)), "a new press repeats");
}
