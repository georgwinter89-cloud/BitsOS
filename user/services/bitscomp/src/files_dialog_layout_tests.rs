//! Wave 62: the file dialog's controls in each mode and each look: every control lies inside the foot and the
//! window, none on another, each is hit at its centre as itself; the view above keeps its own hits; the open
//! list and the question lie where the view's menus and copy window lie, the question taking every press. And
//! the buttons and keys through the pointer and the keyboard, with what they answer.

use smithay::input::keyboard::Keysym as K;

use super::*;
use crate::files_dialog::{Choice, Method, Request};
use crate::files_dialog_look::DHit;
use crate::files_dialog_test_fix::{WIN_BILDER, bits_bilder, dialog, glob, path, req, sent};
use crate::files_input::BTN_LEFT;
use crate::files_layout::{Metrics, R};
use crate::files_model::{Cmd, Focus, View};
use crate::room::RoomKind;

fn modes(folder: &str) -> Vec<(&'static str, Request)> {
    let with = |ask: Method, f: &dyn Fn(&mut Request)| {
        let mut r = req(ask, folder);
        f(&mut r);
        r
    };
    let filters = |r: &mut Request| r.opts.filters = vec![glob("Bilder", &["*.jpg"]), glob("Alle", &["*"])];
    vec![
        ("open", req(Method::OpenFile, folder)),
        ("open filtered", with(Method::OpenFile, &filters)),
        ("open multiple", with(Method::OpenFile, &|r| r.opts.multiple = true)),
        ("open folder", with(Method::OpenFile, &|r| r.opts.directory = true)),
        ("save", with(Method::SaveFile, &|r| r.opts.current_name = Some("Brief.odt".into()))),
        ("save filtered with choices", with(Method::SaveFile, &|r| {
            filters(r);
            r.opts.choices = vec![
                Choice { id: "auto".into(), label: "Automatische Dateinamenserweiterung".into(), options: Vec::new(), initial: "true".into() },
                Choice { id: "enc".into(), label: "Kodierung".into(), options: vec![("utf8".into(), "UTF-8".into())], initial: String::new() },
            ];
        })),
        ("save files", with(Method::SaveFiles, &|r| r.opts.files = vec!["a.txt".into()])),
    ]
}

fn boxes(f: &Foot) -> Vec<(DHit, R)> {
    let mut out = vec![(DHit::Name, f.name)];
    out.extend(f.filter.map(|r| (DHit::Filter, r)));
    out.extend(f.choices.iter().map(|(i, _, r)| (DHit::Choice(*i), *r)));
    out.extend([(DHit::Accept, f.accept), (DHit::Cancel, f.cancel)].into_iter().filter(|(_, r)| r.w > 0.0));
    out
}

fn laid(v: &View) -> (crate::files_dialog_look::DialogLook, Foot) {
    let look = v.dialog_look().expect("the dialog's look");
    let m = Metrics::new(&look.geo);
    let f = layout(&look, &m);
    (look, f)
}

fn centre(r: R) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

/// Every control of each dialog mode lies in the foot, and a press on it hits that control.
#[test]
fn every_control_of_each_mode_lies_in_the_foot_and_is_hit_as_itself() {
    for look in [RoomKind::Windows, RoomKind::BitsOs] {
        let folder = if look == RoomKind::Windows { WIN_BILDER.to_string() } else { bits_bilder() };
        for (mode, r) in modes(&folder) {
            let (v, _) = dialog(look, r);
            let (dl, f) = laid(&v);
            let m = Metrics::new(&dl.geo);
            let (w, h) = crate::files_layout::design_size(dl.size, &m);
            let (_, vh) = crate::files_layout::design_size(v.size, &m);
            assert!(f.r.y >= vh - 1.0 && (f.r.bottom() - h).abs() < 0.5 && f.r.w == w, "{look:?} {mode}: the foot under the view {:?} (view {vh}, window {h})", f.r);
            let b = boxes(&f);
            assert!(b.iter().any(|(h, _)| *h == DHit::Accept) && b.iter().any(|(h, _)| *h == DHit::Cancel), "{look:?} {mode}: both buttons");
            for (i, (hit, r)) in b.iter().enumerate() {
                assert!(r.w > 20.0 && r.h > 20.0, "{look:?} {mode}: {hit:?} has a size {r:?}");
                assert!(r.x >= f.r.x && r.right() <= f.r.right() && r.y >= f.r.y && r.bottom() <= f.r.bottom(), "{look:?} {mode}: {hit:?} {r:?} in the foot {:?}", f.r);
                for (other, o) in &b[i + 1..] {
                    assert!(!r.meets(o), "{look:?} {mode}: {hit:?} {r:?} on {other:?} {o:?}");
                }
                let (x, y) = centre(*r);
                assert_eq!(f.hit(x, y), Some(*hit), "{look:?} {mode}: the centre of {hit:?}");
            }
            assert_eq!(f.hit(w / 2.0, vh / 2.0), None, "{look:?} {mode}: the view's part is the view's");
            // Explorer's buttons share a row of their own; KDE's sit one under the other at the right.
            let same_row = (f.accept.y - f.cancel.y).abs() < 0.5;
            assert_eq!(same_row, look == RoomKind::Windows, "{look:?} {mode}: the buttons' rows");
            if look == RoomKind::BitsOs {
                assert!((f.accept.y - f.name.y).abs() < 10.0, "{mode}: KDE's primary button beside the name");
            }
        }
    }
}

/// A folder dialog lists every folder, so the program's filters get no list in either look.
#[test]
fn a_folder_dialog_has_no_file_type_list() {
    for look in [RoomKind::Windows, RoomKind::BitsOs] {
        let folder = if look == RoomKind::Windows { WIN_BILDER.to_string() } else { bits_bilder() };
        for (method, directory) in [(Method::OpenFile, true), (Method::SaveFiles, false)] {
            let mut r = req(method, &folder);
            r.opts.directory = directory;
            r.opts.files = vec!["a.txt".into()];
            r.opts.filters = vec![glob("Bilder", &["*.jpg"])];
            let (v, _) = dialog(look, r);
            let (dl, f) = laid(&v);
            assert_eq!(dl.filter, None, "{look:?} {method:?}");
            assert_eq!(f.filter, None, "{look:?} {method:?}: no list laid out");
            assert!(!dl.rows.iter().any(|r| matches!(r, Row::Filter | Row::FilterCancel | Row::NameFilter)), "{look:?} {method:?}: {:?}", dl.rows);
            assert!(f.accept.w > 0.0 && f.cancel.w > 0.0, "{look:?} {method:?}: both buttons");
        }
    }
}

/// The view is laid out above the foot: its status line ends where the foot begins, so no part of it is hidden.
#[test]
fn the_view_takes_the_window_less_the_foot() {
    let (v, _) = dialog(RoomKind::Windows, req(Method::OpenFile, WIN_BILDER));
    let (look, lay) = v.laid_out().expect("the view's look");
    let (_, f) = laid(&v);
    assert!(lay.status.bottom() <= f.r.y + 1.0, "status {:?} over the foot {:?}", lay.status, f.r);
    assert_eq!(look.size, v.size);
    let (bv, _) = dialog(RoomKind::BitsOs, req(Method::OpenFile, &bits_bilder()));
    let (_, bf) = laid(&bv);
    let (_, bl) = bv.bits_laid_out().expect("the BitsOS look");
    assert!(bl.areas.status.is_some_and(|s| s.bottom() <= bf.r.y + 1.0), "{:?} {:?}", bl.areas.status, bf.r);
}

fn click(v: &mut View, h: DHit) -> Vec<Cmd> {
    let (_, f) = laid(v);
    let r = f.control(h).unwrap_or_else(|| panic!("{h:?} laid out"));
    let (x, y) = centre(r);
    let mut out = v.dialog_press(x, y, BTN_LEFT).expect("the dialog takes it");
    out.extend(v.dialog_release(x, y, BTN_LEFT).expect("and its release"));
    out
}

/// The dialog's buttons answer on their release over them, not on the press.
#[test]
fn the_buttons_answer_on_their_release() {
    let (mut v, _) = dialog(RoomKind::Windows, req(Method::OpenFile, WIN_BILDER));
    v.sel.only("Hafen.jpg".as_ref());
    let (_, f) = laid(&v);
    let (x, y) = centre(f.accept);
    assert_eq!(v.dialog_press(x, y, BTN_LEFT), Some(Vec::new()));
    assert_eq!(v.dialog_release(f.cancel.x + 2.0, f.cancel.y + 2.0, BTN_LEFT), Some(Vec::new()), "let go elsewhere: nothing");
    let a = sent(&click(&mut v, DHit::Accept)).and_then(|a| a.chosen).expect("Öffnen answers");
    assert_eq!(a.paths, [path("/data/Bilder/Hafen.jpg")]);
    let (mut v, _) = dialog(RoomKind::BitsOs, req(Method::SaveFile, &bits_bilder()));
    let a = sent(&click(&mut v, DHit::Cancel)).expect("Abbrechen answers");
    assert_eq!(a.chosen, None, "a cancel");
}

/// The file type list opens on a press, and a press on a type makes it the filter.
#[test]
fn the_file_type_list_opens_and_takes_a_filter() {
    let mut r = req(Method::OpenFile, WIN_BILDER);
    r.opts.filters = vec![glob("JPEG", &["*.jpg"]), glob("Alle", &["*"])];
    let (mut v, _) = dialog(RoomKind::Windows, r);
    click(&mut v, DHit::Filter);
    let (look, f) = laid(&v);
    let (owner, menu) = look.drop.clone().expect("the list is open");
    assert_eq!(owner, DHit::Filter);
    assert_eq!(menu.entries.iter().filter_map(|e| e.text.clone()).collect::<Vec<_>>(), ["JPEG", "Alle"]);
    let entry = f.floats.menus[0].entries[1];
    assert_eq!(f.hit(entry.x + 4.0, entry.y + 4.0), Some(DHit::Entry(1)));
    let (x, y) = centre(entry);
    v.dialog_press(x, y, BTN_LEFT);
    assert_eq!(v.dialog.as_ref().unwrap().filter, Some(1));
    assert!(v.dialog.as_ref().unwrap().drop.is_none(), "taken: it closes");
    assert_eq!(v.shown().len(), 8);
    // The keys: Pfeil runter and Enter take, Esc closes the list alone.
    click(&mut v, DHit::Filter);
    assert_eq!(v.dialog_key(K::Down), Some(Vec::new()));
    assert_eq!(v.dialog_key(K::Return), Some(Vec::new()));
    assert_eq!(v.dialog.as_ref().unwrap().filter, Some(0));
    click(&mut v, DHit::Filter);
    assert_eq!(v.dialog_key(K::Escape), Some(Vec::new()));
    assert!(v.dialog.as_ref().unwrap().drop.is_none() && !v.dialog.as_ref().unwrap().answered, "Esc closed the list, not the dialog");
}

/// A press on a check-box choice turns it over.
#[test]
fn a_check_box_choice_turns_over_on_a_press() {
    let mut r = req(Method::SaveFile, WIN_BILDER);
    r.opts.choices = vec![Choice { id: "auto".into(), label: "Automatisch".into(), options: Vec::new(), initial: "true".into() }];
    let (mut v, _) = dialog(RoomKind::BitsOs, r);
    click(&mut v, DHit::Choice(0));
    assert_eq!(v.dialog.as_ref().unwrap().picks, ["false"]);
    assert_eq!(v.dialog_look().unwrap().choices[0].check, Some(false));
}

/// Esc cancels once (an open field of the view closes first), Enter in the name field takes the name, Tab walks.
#[test]
fn esc_cancels_enter_in_the_name_takes_and_tab_walks() {
    let (mut v, _) = dialog(RoomKind::Windows, req(Method::SaveFile, WIN_BILDER));
    v.dialog.as_mut().unwrap().name = crate::files_field::Field::new("neu.txt");
    assert_eq!(v.focus, Focus::Name);
    let c = v.dialog_key(K::Return).expect("taken");
    assert!(matches!(c.as_slice(), [Cmd::Dialog(crate::files_dialog::DialogCmd::Check(..))]), "{c:?}");
    assert_eq!(v.dialog_key(K::Tab), Some(Vec::new()));
    assert_eq!(v.focus, Focus::List);
    assert_eq!(v.dialog_key(K::Return), None, "Enter in the list is the view's (open_selected)");
    let a = sent(&v.dialog_key(K::Escape).unwrap()).expect("Esc cancels");
    assert_eq!(a.chosen, None, "a cancel");
    assert_eq!(v.dialog_key(K::Escape), Some(Vec::new()), "answered: no second answer");
    // A field of the view closes first.
    let (mut v, _) = dialog(RoomKind::Windows, req(Method::OpenFile, WIN_BILDER));
    v.begin_address();
    assert_eq!(v.dialog_key(K::Escape), None, "the address line's Esc");
}

/// While the replace question shows, it takes every press and its own keys; the view and the foot behind take none.
#[test]
fn the_question_takes_every_press_and_its_keys() {
    let (mut v, _) = dialog(RoomKind::Windows, req(Method::SaveFile, WIN_BILDER));
    let p = std::path::PathBuf::from("/data/Bilder/Hafen.jpg");
    v.dialog_checked(crate::files_dialog::Purpose::Typed, vec![(p, Ok(crate::files_dialog::Found::File))]);
    let (look, f) = laid(&v);
    let q = f.floats.copy.as_ref().expect("the question laid out");
    assert_eq!(look.ask.as_ref().unwrap().buttons.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(), ["Ja", "Nein"]);
    assert_eq!(f.hit(1.0, 1.0), Some(DHit::Panel), "the view behind takes nothing");
    let (x, y) = centre(f.accept);
    assert_eq!(f.hit(x, y), Some(DHit::Panel), "nor the foot");
    let yes = q.buttons[0].1;
    assert_eq!(f.hit(yes.x + 2.0, yes.y + 2.0), Some(DHit::Yes));
    assert_eq!(v.dialog_key(K::Tab), Some(Vec::new()));
    assert_eq!(v.dialog.as_ref().unwrap().replace.as_ref().unwrap().focus_no, Some(true), "Tab to Nein");
    assert_eq!(v.dialog_key(K::Return), Some(Vec::new()), "Enter on Nein: nothing");
    assert!(v.dialog.as_ref().unwrap().replace.is_none());
    v.dialog_checked(crate::files_dialog::Purpose::Typed, vec![(std::path::PathBuf::from("/data/Bilder/Hafen.jpg"), Ok(crate::files_dialog::Found::File))]);
    let c = v.dialog_key(K::Return).expect("Enter: the proposed Ja");
    assert!(matches!(c.as_slice(), [Cmd::Job(_, bitsfiles::Op::Delete { .. })]), "{c:?}");
}

/// Every dialog hit and foot row crosses the link to bitscomp whole.
#[test]
fn every_dialog_hit_and_row_crosses_the_wire() {
    use crate::files_wire::{Dec, Enc, Wire};
    for h in [DHit::Name, DHit::Filter, DHit::Choice(3), DHit::Accept, DHit::Cancel, DHit::Entry(9), DHit::Yes, DHit::No, DHit::Panel] {
        let mut e = Enc::default();
        h.put(&mut e);
        assert_eq!(DHit::get(&mut Dec::new(&e.0)), Ok(h));
    }
    for r in [Row::Name, Row::NameFilter, Row::NameAccept, Row::Filter, Row::FilterCancel, Row::Choice(2), Row::Buttons, Row::Cancel] {
        let mut e = Enc::default();
        r.put(&mut e);
        assert_eq!(Row::get(&mut Dec::new(&e.0)), Ok(r));
    }
}
