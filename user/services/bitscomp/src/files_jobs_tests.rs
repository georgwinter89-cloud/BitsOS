//! Wave 60: the copy window as the job's state makes it (Kopieren.dc.html), the answers its choices give, and what
//! a job's end leaves.

use std::time::Duration;

use bitsfiles::{Choice, End, Error, Kind as EKind, Outcome, Phase, Progress, Report};

use super::*;
use crate::files_look::{Btn, Hit};
use crate::files_model::Cmd;
use crate::files_test_fix as fix;

/// The draft's moment: the title, the warm state word, from and to, the bar at 34 %, "wartet auf deine Wahl", the
/// question with the name, the three choices (replace proposed, its line naming the stick's Papierkorb), and the
/// note why the two names meet on the stick; the window under it waits.
#[test]
fn the_copy_window_of_the_draft() {
    let mut v = fix::view();
    let id = fix::asking(&mut v);
    let l = v.look().unwrap();
    let c = l.copy.expect("the copy window");
    assert_eq!(c.title, "3 Elemente werden kopiert");
    assert_eq!((c.state.as_str(), c.waits), ("angehalten", true));
    let from_to: String = c.from_to.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(from_to, "von Bilder (D:\\Bilder) nach USB-Stick (E:)");
    assert_eq!(c.left, "34 % · 5,8 von 17,0 MB");
    assert_eq!(c.right, "wartet auf deine Wahl");
    let q = c.question.expect("the question");
    let text: String = q.text.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(text, "Im Ziel gibt es schon eine Datei namens „Hafen.jpg“.");
    assert!(q.text[1].1, "the name is strong");
    let titles: Vec<&str> = q.choices.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["Datei im Ziel ersetzen", "Diese Datei überspringen", "Beide vergleichen"]);
    assert_eq!(q.choices[0].sub, "Die alte Datei auf E: kommt in den Papierkorb des Sticks");
    assert_eq!(q.choices[1].sub, "Die Datei auf E: bleibt, wie sie ist");
    assert!(q.choices[0].on && !q.choices[1].on);
    assert_eq!(c.buttons, vec![(Btn::Cancel, "Abbrechen".to_string())]);
    assert_eq!(
        l.note.as_deref(),
        Some("Auf D: liegen „Hafen.JPG“ und „Hafen.jpg“ nebeneinander. Der Stick (FAT) kennt keinen Unterschied in der Schreibweise, darum treffen sie sich dort.")
    );
    assert!(l.dim);
    assert_eq!(v.copy_hit(Hit::Choice(0)), vec![Cmd::Answer(id, Choice::Replace, false)]);
}

/// The choices answer the job: replace and skip (with "for all" as ticked), compare shows both sides and turns
/// the proposal off, Abbrechen cancels at the question; Enter takes the proposed one, Esc cancels.
#[test]
fn the_choices_answer_the_job() {
    let mut v = fix::view();
    let id = fix::asking(&mut v);
    assert!(v.copy_hit(Hit::ForAll).is_empty());
    assert_eq!(v.copy_hit(Hit::Choice(1)), vec![Cmd::Answer(id, Choice::Skip, true)]);
    assert!(v.copy_hit(Hit::Choice(2)).is_empty());
    let q = v.copy_look().unwrap().question.unwrap();
    let (a, b) = q.compare.expect("both sides");
    assert_eq!((a.title.as_str(), b.title.as_str()), ("Im Ziel (E:)", "Neu von D:"));
    assert_eq!(a.rows[0], ("Größe".to_string(), "5,8 MB".to_string()));
    assert!(q.choices.iter().all(|c| c.on == (c.icon == crate::files_look::ChoiceIcon::Compare)));
    assert_eq!(v.copy_hit(Hit::Button(Btn::Cancel)), vec![Cmd::Answer(id, Choice::Cancel, false)]);
    assert_eq!(v.copy_enter(), vec![], "nothing proposed while comparing");
    v.copy_hit(Hit::Choice(2));
    assert_eq!(v.copy_enter(), vec![Cmd::Answer(id, Choice::Replace, true)]);
    assert_eq!(v.copy_escape(), vec![Cmd::Answer(id, Choice::Cancel, false)]);
}

/// Where the old file cannot go to a Papierkorb, "replace" is off and says why; skip is proposed.
#[test]
fn no_papierkorb_no_replace() {
    let mut v = fix::view();
    let id = fix::asking(&mut v);
    let j = v.jobs.iter_mut().find(|j| j.id == id).unwrap();
    j.question.as_mut().unwrap().replace = Err(Error { kind: EKind::NoTrash("Auf diesem Laufwerk gibt es keinen Papierkorb.".into()), path: None });
    let q = v.copy_look().unwrap().question.unwrap();
    assert!(!q.choices[0].enabled && q.choices[1].on);
    assert_eq!(q.choices[0].sub, "Auf diesem Laufwerk gibt es keinen Papierkorb.");
    assert!(v.copy_hit(Hit::Choice(0)).is_empty(), "replace does nothing then");
}

/// A running copy shows half a second after it began, with Anhalten and Abbrechen; paused it says so and offers
/// Fortsetzen; each button reaches the job.
#[test]
fn a_running_job_its_window_and_its_buttons() {
    let mut v = fix::in_bilder();
    v.sel.only("Hafen.jpg".as_ref());
    v.copy_selected(false);
    let c = v.pasted("/media/stick".into(), false, vec!["/data/Bilder/Hafen.jpg".into()]);
    let Some(Cmd::Job(id, _)) = c.first().cloned() else { panic!("{c:?}") };
    let since = v.jobs[0].since;
    assert!(!v.tick(since + Duration::from_millis(100)) && v.copy_look().is_none(), "not at once");
    assert!(v.tick(since + SHOW_AFTER));
    let p = Progress { items_done: 0, items_total: 1, bytes_done: 1 << 20, bytes_total: 4 << 20, phase: Phase::Working, current: Some("/data/Bilder/Hafen.jpg".into()), meetings: Vec::new() };
    v.job_state(id, p.clone(), None);
    let c = v.copy_look().unwrap();
    assert_eq!((c.title.as_str(), c.state.as_str(), c.waits), ("1 Element wird kopiert", "läuft", false));
    assert_eq!((c.left.as_str(), c.right.as_str()), ("25 % · 1,0 von 4,0 MB", "Hafen.jpg"));
    assert_eq!(c.buttons.iter().map(|(b, _)| *b).collect::<Vec<_>>(), [Btn::Pause, Btn::Cancel]);
    assert_eq!(v.copy_hit(Hit::Button(Btn::Pause)), vec![Cmd::Pause(id)]);
    v.job_state(id, Progress { phase: Phase::Paused, ..p }, None);
    let c = v.copy_look().unwrap();
    assert_eq!((c.state.as_str(), c.right.as_str()), ("angehalten", "angehalten"));
    assert_eq!(c.buttons[0], (Btn::Resume, "Fortsetzen".to_string()));
    assert_eq!(v.copy_hit(Hit::Button(Btn::Resume)), vec![Cmd::Resume(id)]);
    assert_eq!(v.copy_hit(Hit::Button(Btn::Cancel)), vec![Cmd::Cancel(id)]);
    assert!(!v.look().unwrap().dim, "a running job leaves the window usable");
}

/// A job's end: done, its window goes and the folder is read again; failed or with things left out, it stays
/// with each reason and "Schließen"; a new folder's or a rename's failure is a note; a cancel just ends.
#[test]
fn what_a_jobs_end_leaves() {
    let mut v = fix::in_bilder();
    let c = v.delete_selected();
    assert!(c.is_empty(), "nothing selected, nothing deleted");
    v.sel.only("Hafen.jpg".as_ref());
    let Some(Cmd::Job(id, _)) = v.delete_selected().first().cloned() else { panic!() };
    let c = v.job_done(id, Outcome { end: End::Done, report: Report::default() });
    assert_eq!(c, vec![Cmd::List("/data/Bilder".into())]);
    assert!(v.jobs.is_empty());
    let Some(Cmd::Job(id, _)) = v.delete_selected().first().cloned() else { panic!() };
    let gone = Error { kind: EKind::Removed, path: Some("/media/stick/x".into()) };
    v.job_done(id, Outcome { end: End::Failed(gone), report: Report::default() });
    let c = v.copy_look().expect("the window stays");
    assert_eq!(c.lines, ["E:\\x: Das Laufwerk ist nicht mehr da (wurde der Stick abgezogen?)."]);
    assert_eq!(c.buttons, vec![(Btn::Close, "Schließen".to_string())]);
    assert_eq!(c.state, "beendet");
    v.copy_hit(Hit::Button(Btn::Close));
    assert!(v.copy_look().is_none());
    let Some(Cmd::Job(id, _)) = v.delete_selected().first().cloned() else { panic!() };
    v.job_done(id, Outcome { end: End::Cancelled, report: Report { left_out: vec![Error { kind: EKind::Special, path: None }], ..Default::default() } });
    assert!(v.jobs.is_empty(), "a cancelled job just ends");
    let Some(Cmd::Job(id, _)) = v.new_folder_named("/data/Bilder".into(), "Neuer Ordner".into()).first().cloned() else { panic!() };
    v.job_done(id, Outcome { end: End::Failed(Error { kind: EKind::NameTaken, path: Some("/data/Bilder/Neuer Ordner".into()) }), report: Report::default() });
    assert_eq!(v.note.as_deref(), Some("D:\\Bilder\\Neuer Ordner: Dieser Name ist schon vergeben."));
    assert!(v.rename_new.is_none());
}

/// A target on no drive (a Linux path in a Windows room): the lines name its folder instead of a letter.
#[test]
fn a_target_off_every_drive_is_named_by_its_folder() {
    let mut v = fix::view();
    let id = fix::asking(&mut v);
    let j = v.jobs.iter_mut().find(|j| j.id == id).unwrap();
    let q = j.question.as_mut().unwrap();
    q.target.path = "/tmp/ablage/Hafen.JPG".into();
    q.source.path = "/opt/fotos/Hafen.jpg".into();
    j.compare = true;
    let q = v.copy_look().unwrap().question.unwrap();
    assert_eq!(q.choices[0].sub, "Die alte Datei in „ablage“ kommt in den Papierkorb");
    assert_eq!(q.choices[1].sub, "Die Datei in „ablage“ bleibt, wie sie ist");
    let (a, b) = q.compare.clone().unwrap();
    assert_eq!((a.title.as_str(), b.title.as_str()), ("Im Ziel", "Neu"));
    let note = v.meeting_note().unwrap();
    assert!(note.starts_with("In „fotos“ liegen ") && note.contains(" Das Ziel (FAT) kennt"), "{note}");
    assert!(!format!("{q:?}{note}").contains('?'), "no stand-in letter");
}
