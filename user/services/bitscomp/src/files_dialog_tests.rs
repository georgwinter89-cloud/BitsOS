//! Wave 62: the file dialog's state without a disk: what each way of choosing answers through the contract (the
//! paths, the choices, the filter, the cancel), the filter on the listing, the suggested name's selection, the
//! replace question and its trash job, the folder it begins in, and that a dialog never starts a program or takes
//! the program's title.

use std::path::PathBuf;

use bitsfiles::{End, Op, Outcome, Report};

use super::*;
use crate::files_dialog_test_fix::{WIN_BILDER, bits_bilder, dialog, gated, glob, path, picked, req, sent};
use crate::files_model::{Cmd, Focus};

fn sel(v: &mut View, names: &[&str]) {
    v.sel = Default::default();
    for (i, n) in names.iter().enumerate() {
        if i == 0 {
            v.sel.only(n.as_ref());
        } else {
            v.sel.set.insert(n.into());
        }
    }
}

fn shown(v: &View) -> Vec<String> {
    v.shown().iter().map(|e| e.name.shown.clone()).collect()
}

/// The listing takes the program's first filter unless its current_filter names another (by its name, too).
#[test]
fn the_first_filter_shows_unless_current_filter_names_another() {
    let fs = vec![glob("Bilder", &["*.png", "*.jpg"]), glob("Alle Dateien", &["*"])];
    assert_eq!(first_filter(&fs, None), Some(0));
    assert_eq!(first_filter(&fs, Some(&fs[1])), Some(1), "current_filter names the second");
    assert_eq!(first_filter(&fs, Some(&glob("Alle Dateien", &["*.*"]))), Some(1), "by its name when its rules differ");
    assert_eq!(first_filter(&fs, Some(&glob("Fremd", &["*.x"]))), Some(0), "one not in the list: the first");
    assert_eq!(first_filter(&[], Some(&fs[0])), None, "no list: current_filter applies alone");
    let mut r = req(Method::OpenFile, WIN_BILDER);
    r.opts.current_filter = Some(glob("Nur PNG", &["*.png"]));
    let (v, _) = dialog(RoomKind::Windows, r);
    assert_eq!(shown(&v), ["Bildschirmfotos", "Urlaub 2026", "Familie.png"], "applied unconditionally, folders stay");
}

/// The portal's globs are case-sensitive: `*.jpg` leaves `Hafen.JPG` out; a filter chosen anew lists anew.
#[test]
fn the_filter_lets_through_what_it_names_and_the_folders() {
    let mut r = req(Method::OpenFile, WIN_BILDER);
    r.opts.filters = vec![glob("JPEG", &["*.jpg"]), glob("Alle", &["*"])];
    let (mut v, _) = dialog(RoomKind::Windows, r);
    assert_eq!(shown(&v), ["Bildschirmfotos", "Urlaub 2026", "Hafen.jpg", "Sonnenuntergang.jpg"]);
    v.dialog.as_mut().unwrap().filter = Some(1);
    assert_eq!(shown(&v).len(), 8, "Alle: every name");
}

/// A program's MIME-type filter matches a file by its type, the type's aliases and its parents.
#[test]
fn a_mime_filter_matches_by_the_type_and_its_parents() {
    let dir = std::env::temp_dir().join(format!("dialog-mime-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("mime")).unwrap();
    std::fs::write(dir.join("mime/globs2"), "50:image/png:*.png\n50:image/jpeg:*.jpg\n50:text/x-csrc:*.c\n").unwrap();
    std::fs::write(dir.join("mime/subclasses"), "text/x-csrc text/plain\n").unwrap();
    std::fs::write(dir.join("mime/aliases"), "image/x-png image/png\n").unwrap();
    let t = crate::files_dialog_types::Types::read(std::slice::from_ref(&dir)).unwrap();
    assert!(t.is("a.png", "image/png") && t.is("a.png", "image/x-png"), "the type and its alias");
    assert!(t.is("main.c", "text/plain"), "a parent's filter takes the subtype");
    assert!(t.is("a.jpg", "image/*") && !t.is("main.c", "image/*"));
    assert!(!t.is("ohne", "text/plain"), "no type known: no match");
    let mut r = req(Method::OpenFile, WIN_BILDER);
    r.opts.filters = vec![Filter { name: "PNG".into(), rules: vec![(MIME, "image/png".into())] }];
    let (mut v, cmds) = dialog(RoomKind::Windows, r);
    assert!(cmds.contains(&Cmd::Dialog(DialogCmd::Types)), "the database is read for it");
    assert_eq!(shown(&v), ["Bildschirmfotos", "Urlaub 2026"], "before the database: no file");
    v.dialog.as_mut().unwrap().types = Some(t);
    assert_eq!(shown(&v), ["Bildschirmfotos", "Urlaub 2026", "Familie.png"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The program's suggested name stands in the field with the part before its extension selected.
#[test]
fn the_suggested_name_is_selected_without_its_extension() {
    for (name, stem) in [("Brief.odt", 5), (".bashrc", 7), ("archiv.tar.gz", 10), ("Notiz", 5), ("Ordner.", 6), ("", 0)] {
        assert_eq!(stem_len(name), stem, "{name}");
        let mut r = req(Method::SaveFile, WIN_BILDER);
        r.opts.current_name = Some(name.into());
        let d = Dialog::new(r, RoomKind::Windows);
        let l = d.name.look(true);
        assert_eq!(l.text, name);
        assert_eq!(l.sel, (stem > 0).then_some((0, stem)), "{name}: the stem selected");
    }
    let mut r = req(Method::SaveFile, WIN_BILDER);
    r.opts.current_file = Some(path("/data/Bilder/Hafen.jpg"));
    let d = Dialog::new(r, RoomKind::BitsOs);
    assert_eq!(d.name.look(true).sel, Some((0, 5)), "current_file's name when no current_name");
    let (v, _) = dialog(RoomKind::Windows, req(Method::SaveFile, WIN_BILDER));
    assert_eq!(v.focus, Focus::Name, "Speichern begins in the name field");
}

/// Enter and the double click (open_selected): a folder is entered, a file chosen, nothing ever started.
#[test]
fn a_file_is_chosen_and_a_folder_entered() {
    for look in [RoomKind::Windows, RoomKind::BitsOs] {
        let folder = if look == RoomKind::Windows { WIN_BILDER.to_string() } else { bits_bilder() };
        let (mut v, _) = dialog(look, req(Method::OpenFile, &folder));
        sel(&mut v, &["Urlaub 2026"]);
        let c = v.open_selected();
        let c = gated(&mut v, c);
        assert!(c.iter().any(|c| matches!(c, Cmd::List(p) if p.ends_with("Urlaub 2026"))), "{look:?}: into the folder: {c:?}");
        assert!(c.iter().all(|c| !matches!(c, Cmd::Title(_) | Cmd::Open(_) | Cmd::OpenFile(_) | Cmd::OpenWindow(_))), "{look:?}: {c:?}");
        let (mut v, _) = dialog(look, req(Method::OpenFile, &folder));
        // A file both boards' Bilder hold.
        sel(&mut v, &["Sonnenuntergang.jpg"]);
        let a = sent(&v.open_selected()).expect("chosen");
        assert_eq!(a.id, 7);
        assert_eq!(a.chosen.expect("a choice").paths, [path(&format!("{folder}/Sonnenuntergang.jpg"))]);
        assert!(sent(&v.dialog_cancel()).is_none(), "answered once");
    }
}

/// Öffnen (the button, Enter in the name field) with a folder selected alone enters it, as the list's Enter does;
/// the name an earlier file left in the field does not win over the selection.
#[test]
fn oeffnen_on_a_folder_enters_it() {
    for look in [RoomKind::Windows, RoomKind::BitsOs] {
        let folder = if look == RoomKind::Windows { WIN_BILDER.to_string() } else { bits_bilder() };
        let (mut v, _) = dialog(look, req(Method::OpenFile, &folder));
        sel(&mut v, &["Urlaub 2026"]);
        v.dialog_mirror();
        let c = v.dialog_accept();
        assert!(c.iter().any(|c| matches!(c, Cmd::List(p) if p.ends_with("Urlaub 2026"))), "{look:?}: into the folder: {c:?}");
        assert!(sent(&c).is_none(), "{look:?}: no answer");
        let (mut v, _) = dialog(look, req(Method::OpenFile, &folder));
        sel(&mut v, &["Sonnenuntergang.jpg"]);
        v.dialog_mirror();
        sel(&mut v, &["Urlaub 2026"]);
        v.dialog_mirror();
        assert_eq!(v.dialog.as_ref().unwrap().name.text(), "Sonnenuntergang.jpg", "{look:?}: a folder is no file name");
        v.focus = Focus::Name;
        let c = v.dialog_key(smithay::input::keyboard::Keysym::Return).expect("Enter in the name field");
        assert!(c.iter().any(|c| matches!(c, Cmd::List(p) if p.ends_with("Urlaub 2026"))) && sent(&c).is_none(), "{look:?}: {c:?}");
    }
}

/// Several files are answered only when the program allows several.
#[test]
fn several_files_only_when_the_program_allows_them() {
    for multiple in [false, true] {
        let mut r = req(Method::OpenFile, WIN_BILDER);
        r.opts.multiple = multiple;
        let (mut v, _) = dialog(RoomKind::Windows, r);
        sel(&mut v, &["Familie.png", "Hafen.jpg"]);
        let a = picked(&v.dialog_accept()).expect("chosen");
        assert_eq!(a.paths.len(), if multiple { 2 } else { 1 });
    }
}

/// Inside a dialog the view starts no program and sets no title of its own; the plain file view is untouched.
#[test]
fn a_dialog_starts_no_program_and_keeps_the_programs_title() {
    let (mut v, _) = dialog(RoomKind::Windows, req(Method::OpenFile, WIN_BILDER));
    assert_eq!(v.gate(Cmd::Open(vec!["brave".into()])), Err(Vec::new()));
    assert_eq!(v.gate(Cmd::Choices(PathBuf::from("/x"))), Err(Vec::new()));
    assert_eq!(v.gate(Cmd::Title("Bilder".into())), Err(Vec::new()));
    assert_eq!(v.gate(Cmd::OpenFile(PathBuf::from("/data/a.txt"))), Err(vec![Cmd::Dialog(DialogCmd::Check(vec![PathBuf::from("/data/a.txt")], Purpose::Typed))]), "a typed file path is looked at");
    let into = v.gate(Cmd::OpenWindow(PathBuf::from("/data/Bilder/Urlaub 2026"))).expect_err("taken");
    assert!(into.contains(&Cmd::List(PathBuf::from("/data/Bilder/Urlaub 2026"))), "a folder for a window of its own is entered");
    assert_eq!(v.gate(Cmd::Pc), Ok(Cmd::Pc), "the view's own work goes on");
    let mut plain = crate::files_test_fix::in_bilder();
    assert_eq!(plain.gate(Cmd::Open(vec!["brave".into()])), Ok(Cmd::Open(vec!["brave".into()])), "the file view is untouched");
    // Öffnen mit is no entry of a dialog's menu.
    sel(&mut v, &["Familie.png"]);
    let menu: Vec<String> = v.menu_entries(crate::files_menu::Kind::Item).into_iter().filter_map(|e| e.look.text).collect();
    assert!(!menu.iter().any(|t| t == "Öffnen mit"), "{menu:?}");
}

/// A name or path typed in the field is looked at first: a new name is saved, a folder is entered.
#[test]
fn the_name_typed_is_looked_at_first() {
    let (mut v, _) = dialog(RoomKind::Windows, req(Method::SaveFile, WIN_BILDER));
    v.dialog.as_mut().unwrap().name = crate::files_field::Field::new("Brief.odt");
    let c = v.dialog_accept();
    let p = PathBuf::from("/data/Bilder/Brief.odt");
    assert_eq!(c, vec![Cmd::Dialog(DialogCmd::Check(vec![p.clone()], Purpose::Typed))]);
    let a = picked(&v.dialog_checked(Purpose::Typed, vec![(p.clone(), Ok(Found::Nothing))])).expect("a new name: saved");
    assert_eq!(a.paths, [path("/data/Bilder/Brief.odt")]);
    // A Windows path in a Windows room, a folder typed: entered.
    let (mut v, _) = dialog(RoomKind::Windows, req(Method::SaveFile, WIN_BILDER));
    v.dialog.as_mut().unwrap().name = crate::files_field::Field::new("D:\\Bilder\\Urlaub 2026");
    let c = v.dialog_accept();
    let urlaub = PathBuf::from("/data/Bilder/Urlaub 2026");
    assert_eq!(c, vec![Cmd::Dialog(DialogCmd::Check(vec![urlaub.clone()], Purpose::Typed))], "D:\\ is the room's drive");
    let c = v.dialog_checked(Purpose::Typed, vec![(urlaub.clone(), Ok(Found::Folder))]);
    assert!(c.contains(&Cmd::List(urlaub)) && sent(&c).is_none());
    // Öffnen of a name that is not there: the look's line, no answer.
    let (mut v, _) = dialog(RoomKind::BitsOs, req(Method::OpenFile, &bits_bilder()));
    v.dialog.as_mut().unwrap().name = crate::files_field::Field::new("fehlt.txt");
    v.dialog.as_mut().unwrap().typed = true;
    let p = PathBuf::from(bits_bilder()).join("fehlt.txt");
    assert!(sent(&v.dialog_checked(Purpose::Typed, vec![(p, Ok(Found::Nothing))])).is_none());
    assert_eq!(v.note.as_deref(), Some("„fehlt.txt“ existiert nicht."));
}

fn done() -> Outcome {
    Outcome { end: End::Done, report: Report::default() }
}

/// Speichern over a name that exists: the question; Ja trashes it with the view's delete job and answers after
/// it; Nein answers nothing and touches nothing; a drive without a Papierkorb keeps the dialog with the line.
#[test]
fn an_existing_name_asks_and_ja_puts_the_old_file_into_the_papierkorb_first() {
    let p = PathBuf::from("/data/Bilder/Hafen.jpg");
    let (mut v, _) = dialog(RoomKind::Windows, req(Method::SaveFile, WIN_BILDER));
    assert!(v.dialog_checked(Purpose::Typed, vec![(p.clone(), Ok(Found::File))]).is_empty());
    assert!(v.asks(), "the view behind is dimmed");
    let q = v.dialog_look().unwrap().ask.expect("the question");
    assert_eq!(q.title, "Speichern unter bestätigen");
    assert_eq!(q.lines[0], "„Hafen.jpg“ ist bereits vorhanden.");
    assert!(v.dialog_replace_answer(false).is_empty(), "Nein: nothing");
    assert!(!v.asks() && v.jobs.is_empty());
    v.dialog_checked(Purpose::Typed, vec![(p.clone(), Ok(Found::File))]);
    let c = v.dialog_replace_answer(true);
    let [Cmd::Job(id, Op::Delete { paths })] = c.as_slice() else { panic!("the trash job: {c:?}") };
    assert_eq!(paths, &[p.clone()]);
    assert!(sent(&c).is_none(), "no answer before the old file is in the Papierkorb");
    let a = picked(&v.dialog_replaced(*id, &done()).expect("the dialog's job")).expect("then the answer");
    assert_eq!(a.paths, [path("/data/Bilder/Hafen.jpg")]);
    assert!(v.dialog_replaced(99, &done()).is_none(), "another job is the view's");
    // A stick without a Papierkorb: the engine's line, the dialog stays.
    let (mut v, _) = dialog(RoomKind::BitsOs, req(Method::SaveFile, &bits_bilder()));
    v.dialog_checked(Purpose::Typed, vec![(p.clone(), Ok(Found::File))]);
    let w = crate::files_dialog_words::replace(RoomKind::BitsOs, "Hafen.jpg");
    assert_eq!((w.yes.as_str(), w.no.as_str()), ("Überschreiben", "Abbrechen"));
    let Some(Cmd::Job(id, _)) = v.dialog_replace_answer(true).first().cloned() else { panic!("job") };
    let why = bitsfiles::Kind::NoTrash("Auf dem Stick gibt es keinen Papierkorb; nichts wurde gelöscht oder ersetzt.".into());
    let failed = Outcome { end: End::Failed(bitsfiles::Error { kind: why, path: None }), report: Report { forever: vec![p], ..Report::default() } };
    assert!(sent(&v.dialog_replaced(id, &failed).unwrap()).is_none(), "nothing answered");
    assert!(v.note.as_deref().is_some_and(|n| n.contains("keinen Papierkorb")), "{:?}", v.note);
    assert!(v.jobs.is_empty(), "the copy window does not ask „endgültig löschen?“ for it");
    assert!(!v.dialog.as_ref().unwrap().answered);
}

/// The window closed while the trash job runs: the cancel is the answer, and the job's end sends no second one.
#[test]
fn a_close_during_the_trash_job_is_the_only_answer() {
    let p = PathBuf::from("/data/Bilder/Hafen.jpg");
    let (mut v, _) = dialog(RoomKind::Windows, req(Method::SaveFile, WIN_BILDER));
    v.dialog_checked(Purpose::Typed, vec![(p, Ok(Found::File))]);
    let Some(Cmd::Job(id, _)) = v.dialog_replace_answer(true).first().cloned() else { panic!("the trash job") };
    let a = sent(&v.dialog_cancel()).expect("the cancel goes");
    assert!(a.chosen.is_none(), "{a:?}");
    let after = v.dialog_replaced(id, &done()).expect("the dialog's job");
    assert!(sent(&after).is_none(), "answered once: {after:?}");
}

/// A folder dialog lists only folders and answers the selected one, or the open one when nothing is selected.
#[test]
fn a_folder_dialog_chooses_the_selected_folder_or_the_open_one() {
    let mut r = req(Method::OpenFile, WIN_BILDER);
    r.opts.directory = true;
    let (mut v, _) = dialog(RoomKind::Windows, r.clone());
    assert_eq!(shown(&v), ["Bildschirmfotos", "Urlaub 2026"], "only folders");
    assert_eq!(picked(&v.dialog_accept()).unwrap().paths, [path("/data/Bilder")]);
    let (mut v, _) = dialog(RoomKind::Windows, r);
    sel(&mut v, &["Urlaub 2026"]);
    v.dialog_mirror();
    assert_eq!(v.dialog.as_ref().unwrap().name.text(), "Urlaub 2026", "the field follows the selection");
    assert_eq!(picked(&v.dialog_accept()).unwrap().paths, [path("/data/Bilder/Urlaub 2026")]);
    assert_eq!(crate::files_dialog_words::accept(v.dialog.as_ref().unwrap()), "Ordner auswählen");
}

/// SaveFiles asks about each name that exists and answers one path per name, in the program's order.
#[test]
fn savefiles_asks_for_each_name_that_exists_and_answers_every_name_in_order() {
    let mut r = req(Method::SaveFiles, WIN_BILDER);
    r.opts.files = vec!["Hafen.jpg".into(), "neu.txt".into()];
    let (mut v, _) = dialog(RoomKind::Windows, r);
    let c = v.dialog_accept();
    let (a, b) = (PathBuf::from("/data/Bilder/Hafen.jpg"), PathBuf::from("/data/Bilder/neu.txt"));
    assert_eq!(c, vec![Cmd::Dialog(DialogCmd::Check(vec![a.clone(), b.clone()], Purpose::Targets))]);
    assert!(v.dialog_checked(Purpose::Targets, vec![(a.clone(), Ok(Found::File)), (b.clone(), Ok(Found::Nothing))]).is_empty());
    let Some(Cmd::Job(id, Op::Delete { paths })) = v.dialog_replace_answer(true).first().cloned() else { panic!("job") };
    assert_eq!(paths, [a]);
    let ans = picked(&v.dialog_replaced(id, &done()).unwrap()).unwrap();
    assert_eq!(ans.paths, [path("/data/Bilder/Hafen.jpg"), path("/data/Bilder/neu.txt")]);
    assert_eq!(ans.current_filter, None, "SaveFiles has no filter");
}

/// The answer carries the choices' values and the filter in use only when the program passed them.
#[test]
fn the_answer_carries_the_choices_and_the_filter_only_when_chosen() {
    let mut r = req(Method::SaveFile, WIN_BILDER);
    r.opts.filters = vec![glob("ODF", &["*.odt"]), glob("Word", &["*.docx"])];
    r.opts.current_filter = Some(glob("Word", &["*.docx"]));
    r.opts.choices = vec![
        Choice { id: "auto".into(), label: "Automatische Dateinamenserweiterung".into(), options: Vec::new(), initial: "true".into() },
        Choice { id: "enc".into(), label: "Kodierung".into(), options: vec![("utf8".into(), "UTF-8".into()), ("latin".into(), "Westlich".into())], initial: String::new() },
    ];
    let d = Dialog::new(r, RoomKind::Windows);
    assert_eq!(d.picks, ["true", "utf8"], "a list without an initial one: its first");
    let a = d.chosen(&[PathBuf::from("/data/x.docx")]).chosen.expect("a choice");
    assert_eq!(a.choices, [("auto".to_string(), "true".to_string()), ("enc".into(), "utf8".into())]);
    assert_eq!(a.current_filter, Some(glob("Word", &["*.docx"])));
    assert_eq!(d.cancelled(), Answer { id: 7, chosen: None }, "a cancel carries nothing");
    let none = Dialog::new(req(Method::OpenFile, WIN_BILDER), RoomKind::Windows).chosen(&[PathBuf::from("/a")]);
    assert_eq!(none.chosen.expect("a choice").current_filter, None, "no filters passed: none back");
}

/// The dialog begins in the program's folder, else the one last chosen for that program, else the person's own folder.
#[test]
fn it_begins_in_the_requests_folder_else_the_last_one_else_home() {
    let mut v = crate::files_test_fix::view();
    v.dialog_start(Dialog::new(req(Method::OpenFile, WIN_BILDER), RoomKind::Windows), Some(PathBuf::from("/data/Musik")));
    assert_eq!(v.folder(), Some(std::path::Path::new("/data/Bilder")));
    let mut v = crate::files_test_fix::view();
    v.dialog_start(Dialog::new(req(Method::OpenFile, ""), RoomKind::Windows), Some(PathBuf::from("/data/Musik")));
    assert_eq!(v.folder(), Some(std::path::Path::new("/data/Musik")));
    let mut v = crate::files_test_fix::view();
    let c = v.dialog_start(Dialog::new(req(Method::OpenFile, ""), RoomKind::Windows), None);
    assert_eq!(v.folder(), Some(std::path::Path::new("/home/1000")));
    assert!(c.iter().all(|c| !matches!(c, Cmd::Title(_))), "the program's title stays");
}

/// The room's kind decides the dialog's labels (Windows' or the BitsOS look's).
#[test]
fn the_room_decides_the_looks_words() {
    let mut r = req(Method::SaveFile, WIN_BILDER);
    r.opts.filters = vec![glob("Text", &["*.txt"])];
    let w = Dialog::new(r.clone(), RoomKind::Windows);
    let b = Dialog::new(r, RoomKind::BitsOs);
    use crate::files_dialog_words as words;
    assert_eq!((words::name_label(&w), words::filter_label(&w)), ("Dateiname:", "Dateityp:"));
    assert_eq!((words::name_label(&b), words::filter_label(&b)), ("Name:", "Filter:"));
    assert_eq!((words::accept(&w), words::accept(&b)), ("Speichern".to_string(), "Speichern".to_string()));
    let mut o = req(Method::OpenFile, WIN_BILDER);
    o.opts.accept_label = Some("_Hochladen".into());
    assert_eq!(words::accept(&Dialog::new(o, RoomKind::Windows)), "Hochladen", "the program's label, without its mnemonic");
    assert_eq!(unmnemonic("A__B_c"), "A_Bc");
    assert_eq!(crate::files_dialog_desk::argv(RoomKind::Windows)[2..], ["dateien".to_string(), "dialog".into()]);
    assert_eq!(crate::files_dialog_desk::argv(RoomKind::BitsOs)[2..], ["dateien".to_string(), "dialog".into(), "bitsos".into()]);
    let rest: Vec<String> = vec!["dialog".into(), "bitsos".into()];
    let after = crate::files_proc::dialog::dialog_of(&rest).expect("a dialog");
    assert_eq!(crate::files_page::look_of(after).0, RoomKind::BitsOs);
    assert_eq!(crate::files_page::look_of(crate::files_proc::dialog::dialog_of(&rest[..1]).unwrap()).0, RoomKind::Windows);
    assert!(crate::files_proc::dialog::dialog_of(&rest[1..]).is_none(), "a file view is no dialog");
}

/// The window's title is the program's; a blank one takes the word the looks title such a dialog with.
#[test]
fn a_blank_title_takes_the_looks_word() {
    use crate::files_dialog_words::title;
    let titled = |method, directory, t: &str| {
        let mut r = req(method, WIN_BILDER);
        r.opts.directory = directory;
        r.title = t.into();
        title(&Dialog::new(r, RoomKind::BitsOs))
    };
    assert_eq!(titled(Method::OpenFile, false, "Bild hochladen"), "Bild hochladen");
    assert_eq!(titled(Method::OpenFile, false, ""), "Öffnen");
    assert_eq!(titled(Method::OpenFile, true, "  "), "Ordner auswählen");
    assert_eq!(titled(Method::SaveFile, false, ""), "Speichern unter");
    assert_eq!(titled(Method::SaveFiles, false, "\t"), "Speichern unter");
}

/// A dialog request and its answer cross the link to the dialog's process whole, names that are no UTF-8 included.
#[test]
fn a_request_and_an_answer_cross_the_wire_whole() {
    use crate::files_wire::{Frames, ToDesk, ToView, frame};
    let mut r = req(Method::SaveFiles, WIN_BILDER);
    r.opts.files = vec![std::os::unix::ffi::OsStringExt::from_vec(vec![0xff, b'a'])];
    r.opts.current_filter = Some(Filter { name: "Bild".into(), rules: vec![(MIME, "image/*".into())] });
    let mut f = Frames::default();
    f.fill(&mut &frame(&ToView::Dialog(Box::new(r.clone())))[..]).unwrap();
    f.fill(&mut &frame(&ToView::Ended)[..]).unwrap();
    assert_eq!(f.next::<ToView>(), Some(Ok(ToView::Dialog(Box::new(r)))));
    assert_eq!(f.next::<ToView>(), Some(Ok(ToView::Ended)));
    let paths = vec![PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(vec![b'/', 0xfe]))];
    let a = Answer { id: 3, chosen: Some(Chosen { paths, choices: vec![("a".into(), "b".into())], current_filter: None }) };
    let (v, _) = dialog(RoomKind::BitsOs, req(Method::OpenFile, &bits_bilder()));
    let look = v.dialog_look().unwrap();
    let mut f = Frames::default();
    f.fill(&mut &frame(&ToDesk::Answer(a.clone()))[..]).unwrap();
    f.fill(&mut &frame(&ToDesk::Dialog(Box::new(look.clone())))[..]).unwrap();
    assert_eq!(f.next::<ToDesk>(), Some(Ok(ToDesk::Answer(a))));
    assert_eq!(f.next::<ToDesk>(), Some(Ok(ToDesk::Dialog(Box::new(look)))));
}

/// The last folder chosen is kept per program, by its app id.
#[test]
fn the_last_folder_is_kept_per_program() {
    let home = std::env::temp_dir().join(format!("dialog-last-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    use crate::files_dialog_last as last;
    assert_eq!(last::read(&home, "brave"), Ok(None), "nothing kept yet");
    last::write(&home, "brave", std::path::Path::new("/data/Bilder/Urlaub 2026")).unwrap();
    last::write(&home, "soffice", std::path::Path::new("/data/Dokumente")).unwrap();
    last::write(&home, "brave", std::path::Path::new("/data/Musik")).unwrap();
    assert_eq!(last::read(&home, "brave"), Ok(Some(PathBuf::from("/data/Musik"))));
    assert_eq!(last::read(&home, "soffice"), Ok(Some(PathBuf::from("/data/Dokumente"))));
    assert_eq!(last::read(&home, ""), Ok(None), "a program without a name keeps none");
    let text = std::fs::read_to_string(last::file_of(&home)).unwrap();
    assert_eq!(text.lines().count(), 2, "one line a program: {text}");
    assert_eq!(last::find("x\tfile:///a%09b\nkaputt\n", "x"), Some(PathBuf::from("/a\tb")), "a tab in a name travels in the URI");
    let _ = std::fs::remove_dir_all(&home);
}
