//! Wave 61: the view's side of Georg's answers of 27.11.: "Endgültig löschen?" before anything is deleted where no
//! Papierkorb is, the new names of a copy into its own folder selected, Name descending by the room's kind.

use std::path::PathBuf;
use std::time::Duration;

use bitsfiles::{By, End, Error, Kind as EKind, Op, Order, Outcome, Report, Room};
use smithay::input::keyboard::Keysym as K;

use crate::files_input::Mods;
use crate::files_look::{Btn, Hit};
use crate::files_model::{Cmd, Place, View};
use crate::files_test_fix as fix;

const WHY: &str = "Auf diesem Laufwerk (tmpfs) gibt es keinen Papierkorb; nichts wurde gelöscht oder ersetzt.";

fn key(v: &mut View, sym: K) -> Vec<Cmd> {
    v.key(sym, "", Mods::default(), Duration::ZERO)
}

fn jobs(c: &[Cmd]) -> Vec<Op> {
    c.iter().filter_map(|c| if let Cmd::Job(_, op) = c { Some(op.clone()) } else { None }).collect()
}

/// A delete of `names` in /tmp whose engine left them all (no Papierkorb there): the view as it then asks.
fn asked(names: &[&str]) -> (View, Vec<PathBuf>) {
    let mut v = fix::view();
    v.place = Place::Folder("/tmp".into());
    let paths: Vec<PathBuf> = names.iter().map(|n| PathBuf::from("/tmp").join(n)).collect();
    v.start_job(Op::Delete { paths: paths.clone() });
    let id = v.jobs[0].id;
    let report = Report { forever: paths.clone(), ..Report::default() };
    let e = Error { kind: EKind::NoTrash(WHY.into()), path: Some(paths[0].clone()) };
    v.job_done(id, Outcome { end: End::Failed(e), report });
    (v, paths)
}

/// Where no Papierkorb is the copy window asks with Explorer's words and Ja and Nein, the view dimmed behind it; Nein, Esc and the keys of the view behind it delete nothing
#[test]
fn without_the_yes_nothing_is_deleted() {
    let (mut v, _) = asked(&["b.txt"]);
    let l = v.look().unwrap();
    let c = l.copy.expect("the question");
    assert_eq!(c.title, "Endgültig löschen?");
    assert_eq!(c.lines, ["Möchten Sie „b.txt“ wirklich endgültig löschen?", WHY]);
    assert_eq!(c.buttons, [(Btn::Yes, "Ja".to_string()), (Btn::No, "Nein".to_string())]);
    assert!(l.dim, "the view waits behind it");
    for sym in [K::Delete, K::a, K::F2, K::BackSpace] {
        assert!(key(&mut v, sym).is_empty(), "{sym:?} reached the view");
    }
    assert!(v.look().unwrap().copy.is_some(), "still asking");
    assert!(key(&mut v, K::Escape).is_empty());
    assert!(v.look().unwrap().copy.is_none() && !v.look().unwrap().dim, "Esc ends it with nothing deleted");
    let (mut v, _) = asked(&["b.txt"]);
    assert!(v.copy_hit(Hit::Button(Btn::No)).is_empty());
    assert!(v.jobs.is_empty(), "Nein ends it with nothing deleted");
    // Georg 28.11.: Nein is proposed and focused from the start, so Enter alone (and Leertaste) delete nothing.
    for sym in [K::Return, K::KP_Enter, K::space] {
        let (mut v, _) = asked(&["b.txt"]);
        assert_eq!(v.look().unwrap().copy.unwrap().focus, Some(Hit::Button(Btn::No)), "Nein focused at the start");
        assert!(key(&mut v, sym).is_empty(), "{sym:?} on the proposed Nein");
        assert!(v.jobs.is_empty(), "{sym:?} ended it with nothing deleted");
    }
    // Tab to Ja and back: Enter takes the focused Nein again.
    let (mut v, _) = asked(&["b.txt"]);
    key(&mut v, K::Tab);
    assert_eq!(v.look().unwrap().copy.unwrap().focus, Some(Hit::Button(Btn::Yes)));
    key(&mut v, K::Right);
    assert!(key(&mut v, K::Return).is_empty(), "Enter on the focused Nein");
    assert!(v.jobs.is_empty());
}

/// Ja (a click, or Tab to Ja and Enter or Leertaste) deletes for good exactly what the question named
#[test]
fn the_yes_deletes_for_good_what_it_asked_for() {
    let (mut v, paths) = asked(&["a.txt", "b.txt", "c"]);
    assert_eq!(v.look().unwrap().copy.unwrap().lines[0], "Möchten Sie diese 3 Elemente wirklich endgültig löschen?");
    assert_eq!(jobs(&v.copy_hit(Hit::Button(Btn::Yes))), [Op::DeleteForever { paths: paths.clone() }]);
    assert_eq!(v.jobs.len(), 1, "only the new job");
    v.tick(v.jobs[0].since + crate::files_jobs::SHOW_AFTER);
    assert_eq!(v.look().unwrap().copy.unwrap().title, "3 Elemente werden endgültig gelöscht");
    for sym in [K::Return, K::space] {
        let (mut v, paths) = asked(&["b.txt"]);
        assert!(key(&mut v, K::Tab).is_empty());
        assert_eq!(v.look().unwrap().copy.unwrap().focus, Some(Hit::Button(Btn::Yes)));
        assert_eq!(jobs(&key(&mut v, sym)), [Op::DeleteForever { paths }], "{sym:?} on the focused Ja");
    }
}

/// A delete into the Papierkorb that failed for another reason keeps its result line and asks nothing
#[test]
fn another_failure_asks_nothing() {
    let mut v = fix::view();
    v.place = Place::Folder("/data/Bilder".into());
    v.start_job(Op::Delete { paths: vec!["/data/Bilder/a.png".into()] });
    let id = v.jobs[0].id;
    let e = Error { kind: EKind::Permission, path: Some("/data/Bilder/a.png".into()) };
    v.job_done(id, Outcome { end: End::Failed(e), report: Report::default() });
    let c = v.look().unwrap().copy.unwrap();
    assert_eq!(c.buttons.iter().map(|(b, _)| *b).collect::<Vec<_>>(), [Btn::Close]);
    assert!(!v.look().unwrap().dim);
    // A delete the person cancelled asks nothing afterwards, also for names without a Papierkorb.
    v.jobs.clear();
    v.start_job(Op::Delete { paths: vec!["/tmp/b.txt".into()] });
    let id = v.jobs[0].id;
    v.job_done(id, Outcome { end: End::Cancelled, report: Report { forever: vec!["/tmp/b.txt".into()], ..Report::default() } });
    assert!(v.jobs.is_empty() && v.look().unwrap().copy.is_none());
}

/// A copy into its own folder: the view asks the engine with its room's kind and selects the new names the engine made ("Hafen - Kopie.jpg"), not the originals
#[test]
fn a_copy_into_its_own_folder_selects_the_copy() {
    let mut v = fix::in_bilder();
    let src = PathBuf::from("/data/Bilder/Hafen.jpg");
    let c = v.pasted("/data/Bilder".into(), false, vec![src.clone()]);
    assert_eq!(jobs(&c), [Op::Copy { sources: vec![src], to: "/data/Bilder".into(), room: bitsfiles::RoomKind::Windows }]);
    let id = v.jobs[0].id;
    let made = PathBuf::from("/data/Bilder/Hafen - Kopie.jpg");
    v.job_done(id, Outcome { end: End::Done, report: Report { made: vec![made], ..Report::default() } });
    let mut entries = v.entries.clone();
    entries.push(fix::entry("/data/Bilder", "Hafen - Kopie.jpg", false, 7));
    let seq = v.seq;
    v.listed(seq, Ok(bitsfiles::Listing { dir: "/data/Bilder".into(), entries, hidden: 0, unreadable: Vec::new() }));
    assert_eq!(v.selected().iter().map(|e| e.name.shown.as_str()).collect::<Vec<_>>(), ["Hafen - Kopie.jpg"]);
}

/// Every column sorted descending puts the folders last in a Windows room (Georg 27.11. for the name, 28.11. for
/// every column), first in a BitsOS room; ascending keeps them first in both
#[test]
fn descending_by_the_rooms_kind() {
    let folders = |v: &View| v.entries.iter().map(|e| e.folder_like()).collect::<Vec<_>>();
    for by in [By::Name, By::Date, By::Type, By::Size] {
        let mut v = fix::in_bilder();
        v.set_order(Order { by, descending: true });
        let f = folders(&v);
        assert!(!f[0] && *f.last().unwrap(), "Windows, {by:?}: a file first, a folder last: {f:?}");
        v.set_order(Order { by, descending: false });
        assert!(folders(&v)[0], "Windows, {by:?} ascending: the folders first");
        v.room = Room::BitsOs;
        v.set_order(Order { by, descending: true });
        assert!(folders(&v)[0], "BitsOS, {by:?}: the folders first");
    }
}
