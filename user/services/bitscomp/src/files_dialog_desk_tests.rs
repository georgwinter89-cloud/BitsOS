//! Wave 62: the compositor's side of the file dialogs with a real Wayland client (`wl_test_client`): the dialog's
//! window floats centred over its program's window, takes the focus and holds it, a press on the program's
//! window raises the dialog and reaches nothing of the program; the dialog goes with that window (answered
//! "ended"); the session never restarts a dialog; the answers become the portal link's replies.

use crate::ClientState;
use crate::files_dialog::{Chosen, Method};
use crate::state::App;
use crate::win::Window;
use crate::wl_test_client::{Client, run_as};

use super::*;

fn open_and_map(c: &mut Client, tag: usize) -> crate::wl_test_client::Win {
    let w = c.window(tag, None);
    c.rt().expect("initial commit");
    c.map(&w);
    w
}

/// The probe's steps: (1) the program's window is there, a dialog for it is started (its process: this client's
/// pid); (2) the dialog's window came: where it lies, who has the keys, what a press on the program's window is;
/// (3) the program's window went.
fn probe() -> impl FnMut(&mut App) -> String {
    let mut step = 0;
    move |app: &mut App| {
        step += 1;
        let me = std::process::id();
        let all = app.all_windows();
        match step {
            1 => {
                let parent = all[0].clone();
                let req = crate::files_dialog_test_fix::req(Method::OpenFile, "/data");
                app.files.dialogs.push(Running { id: 5, pid: me, req, parent, room: app.desk.active, placed: false });
                format!("windows={}", all.len())
            }
            2 => {
                let (p, d) = (all.iter().find(|w| !is_dialog(w)).unwrap().clone(), all.iter().find(|w| is_dialog(w)).unwrap().clone());
                app.apply_layout();
                let pl = app.placements();
                let pf = pl.iter().find(|x| x.win == p).unwrap().frame;
                let df = pl.iter().find(|x| x.win == d).unwrap().frame;
                let floats = matches!(app.ws.find(&d), Some(crate::layout::Place::Floating { .. }));
                let centred = ((pf.x + pf.w / 2) - (df.x + df.w / 2)).abs() <= 1 && ((pf.y + pf.h / 2) - (df.y + df.h / 2)).abs() <= 1;
                let focused = app.ws.focused() == Some(&d);
                // A press anywhere on the program's window: the dialog's, raised.
                let pos = (pf.x as f64 + 10.0, pf.y as f64 + pf.h as f64 / 2.0).into();
                let modal = matches!(app.hit(pos), crate::wm::Hit::Deco(ref w, _, crate::zones::Part::Modal) if *w == p);
                // The keys back on the program's window: they go to the dialog.
                app.ws.focus_window(&p);
                app.sync_keyboard_focus();
                let keys = app.ws.focused() == Some(&d);
                let child = crate::habit_app::is_child(&d) && !crate::habit_app::is_child(&p);
                let parent = app.dialog_parent(&d) == Some(p.clone()) && app.dialog_over(&p) == Some(d.clone());
                format!("floats={floats} centred={centred} focused={focused} modal={modal} keys={keys} child={child} parent={parent}")
            }
            _ => {
                let p = all.iter().find(|w| !is_dialog(w)).cloned();
                if let Some(p) = p {
                    app.forget_window(&p);
                }
                format!("running={}", app.files.dialogs.len())
            }
        }
    }
}

/// The dialog floats centred over its program's window, holds its keys and presses, and ends when that window goes.
#[test]
fn the_dialog_floats_over_its_program_and_holds_its_input_until_that_window_goes() {
    let journal = crate::report::tests::capture();
    let seen = run_as(ClientState { pid: std::process::id() as i32, ..Default::default() }, |_| {}, probe(), |c| {
        let _program = open_and_map(c, 0);
        let mut v = vec![c.ask()];
        let _dialog = open_and_map(c, 1);
        v.push(c.ask());
        v.push(c.ask());
        v
    });
    assert_eq!(seen[0], "windows=1");
    assert_eq!(seen[1], "floats=true centred=true focused=true modal=true keys=true child=true parent=true");
    assert_eq!(seen[2], "running=0", "ended with its window");
    let lines = crate::report::tests::lines(&journal);
    assert!(lines.iter().any(|l| l.contains("files.dialog_ended") && l.contains("id=5") && l.contains("Das Fenster des Programms ist zu.")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("dialog.answer_gone") && l.contains("id=5")), "the answer went to the portal link: {lines:?}");
}

/// A program's window (app id `org.example.Brief`) and a dialog's window over it (app id `bitscomp`; this client's
/// pid stands for the dialog's process): `then` looks at the app once both are mapped, given the program's
/// window and the dialog's.
pub(crate) fn over_its_program(mut then: impl FnMut(&mut App, &Window, &Window) -> String) -> String {
    let mut first = true;
    let probe = move |app: &mut App| {
        let all = app.all_windows();
        if std::mem::take(&mut first) {
            let req = crate::files_dialog_test_fix::req(Method::OpenFile, "/data");
            app.files.dialogs.push(Running { id: 5, pid: std::process::id(), req, parent: all[0].clone(), room: app.desk.active, placed: false });
            return format!("windows={}", all.len());
        }
        let p = all.iter().find(|w| !is_dialog(w)).expect("the program's window").clone();
        let d = all.iter().find(|w| is_dialog(w)).expect("the dialog's window").clone();
        then(app, &p, &d)
    };
    let seen = run_as(ClientState { pid: std::process::id() as i32, ..Default::default() }, |_| {}, probe, |c| {
        let program = c.window(0, None);
        program.top.as_ref().expect("a toplevel").set_app_id("org.example.Brief".into());
        c.rt().expect("initial commit");
        c.map(&program);
        let mut v = vec![c.ask()];
        let dialog = c.window(1, None);
        dialog.top.as_ref().expect("a toplevel").set_app_id("bitscomp".into());
        c.rt().expect("initial commit");
        c.map(&dialog);
        v.push(c.ask());
        v
    });
    assert_eq!(seen[0], "windows=1");
    seen[1].clone()
}

/// The dialog minimises with its program's window, and restoring the dialog (Alt+Tab onto it) brings the
/// program's window back under it.
#[test]
fn the_dialog_minimises_and_comes_back_with_its_program() {
    let seen = over_its_program(|app, p, d| {
        let min = app.minimize(p, "test");
        let both = app.ws.is_minimized(p) && app.ws.is_minimized(d);
        let back = app.unminimize(d, "test");
        let neither = !app.ws.is_minimized(p) && !app.ws.is_minimized(d);
        let keys = app.ws.focused() == Some(d);
        format!("min={min} both={both} back={back} neither={neither} keys={keys}")
    });
    assert_eq!(seen, "min=true both=true back=true neither=true keys=true");
}

/// "Recently used" keeps the program, never its file dialog.
#[test]
fn a_dialog_never_goes_into_the_recent_list() {
    let seen = over_its_program(|app, p, d| {
        let recent = app.session.recent_addresses();
        let (pa, da) = (app.address_of(p), app.address_of(d));
        format!("program={} dialog={} differ={}", recent.contains(&pa), recent.contains(&da), pa != da)
    });
    assert_eq!(seen, "program=true dialog=false differ=true");
}

/// A dialog whose process ends without answering (its link went, or bitscomp reaped it) ends "otherwise".
#[test]
fn a_dialog_whose_process_ends_unanswered_ends_otherwise() {
    let journal = crate::report::tests::capture();
    // No page process of bitscomp's has these pids.
    let (reaped, dropped) = (4_000_000_001, 4_000_000_002);
    let seen = over_its_program(|app, p, _| {
        app.files.dialogs.clear();
        let room = app.desk.active;
        let gone = |id, pid| Running { id, pid, req: crate::files_dialog_test_fix::req(Method::OpenFile, "/data"), parent: p.clone(), room, placed: true };
        app.files.dialogs.push(gone(6, reaped));
        app.files_reap();
        let after_reap = app.files.dialogs.len();
        app.files.dialogs.push(gone(7, dropped));
        app.dialog_gone(dropped);
        format!("reaped={after_reap} dropped={}", app.files.dialogs.len())
    });
    assert_eq!(seen, "reaped=0 dropped=0");
    let lines = crate::report::tests::lines(&journal);
    for id in [6, 7] {
        let ended = format!("id={id} ");
        assert!(lines.iter().any(|l| l.contains("files.dialog_ended") && l.contains(&ended) && l.contains("ohne Antwort")), "{id}: {lines:?}");
    }
}

/// A dialog that answers and ends at once: bitscomp may see its end before it read the link. The answer that waits
/// there is still the dialog's answer, not an end "otherwise" (Mini-PC 09.12.: Brave dropped every download).
#[test]
fn a_dialog_that_ends_right_after_its_answer_is_answered() {
    use std::io::Write;
    let journal = crate::report::tests::capture();
    let pid = 4_000_000_003;
    let seen = over_its_program(|app, p, _| {
        app.files.dialogs.clear();
        let req = crate::files_dialog_test_fix::req(Method::SaveFile, "/data");
        app.files.dialogs.push(Running { id: 8, pid, req, parent: p.clone(), room: app.desk.active, placed: true });
        let (proc_end, desk_end) = std::os::unix::net::UnixStream::pair().unwrap();
        desk_end.set_nonblocking(true).unwrap();
        app.files.conns.insert(pid, crate::files_page::Conn::for_test(desk_end));
        let chosen = Chosen { paths: vec!["/data/home/1000/Downloads/a.zst".into()], choices: Vec::new(), current_filter: None };
        (&proc_end).write_all(&crate::files_wire::frame(&crate::files_wire::ToDesk::Answer(Answer { id: 8, chosen: Some(chosen) }))).unwrap();
        drop(proc_end);
        // Its end seen first: no page process of bitscomp's has this pid.
        app.files_reap();
        format!("running={} conn={}", app.files.dialogs.len(), app.files.conns.contains_key(&pid))
    });
    assert_eq!(seen, "running=0 conn=false");
    let lines = crate::report::tests::lines(&journal);
    assert!(!lines.iter().any(|l| l.contains("files.dialog_ended") && l.contains("id=8 ")), "ended otherwise: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("dialog.answer_gone") && l.contains("id=8")), "the answer went to the portal link: {lines:?}");
}

/// The dialog's frame is 4/5 of its program's, at least 960x600, centred over it and inside the screen.
#[test]
fn the_dialog_frame_lies_over_its_program_inside_the_screen() {
    let area = Rect { x: 0, y: 40, w: 2048, h: 1112 };
    let p = Rect { x: 100, y: 100, w: 1600, h: 900 };
    let f = frame_over(p, area, 44);
    assert_eq!((f.w, f.h), (1280, 720), "4/5 of the program");
    assert_eq!((f.x + f.w / 2, f.y + f.h / 2), (p.x + p.w / 2, p.y + p.h / 2), "centred over it");
    let small = frame_over(Rect { x: 0, y: 40, w: 400, h: 300 }, area, 44);
    assert_eq!((small.w, small.h), (960, 600), "a small program: the smallest dialog");
    assert!(small.x + small.w > 48 && small.y >= area.y, "kept on the screen: {small:?}");
    let tiny = frame_over(p, Rect { x: 0, y: 0, w: 800, h: 500 }, 44);
    assert_eq!((tiny.w, tiny.h), (736, 436), "never larger than the screen less its margin");
}

/// A dialog's process is never restarted by a session, and its answers become the portal link's replies.
#[test]
fn a_dialog_is_never_restarted_and_its_answers_become_replies() {
    let a = argv(crate::room::RoomKind::BitsOs);
    assert!(is_dialog_argv(&a) && !crate::room::restartable(&a), "a session does not start a dialog again");
    let view = crate::files_page::argv(crate::room::RoomKind::BitsOs, None);
    assert!(!is_dialog_argv(&view) && crate::room::restartable(&view), "the file view does");
    let chosen = Chosen { paths: vec!["/data/a".into()], choices: vec![("k".into(), "v".into())], current_filter: Some(crate::files_dialog_test_fix::glob("Text", &["*.txt"])) };
    let filter = chosen.current_filter.clone();
    assert_eq!(reply_of(Answer { id: 5, chosen: Some(chosen) }), Reply::Chosen { paths: vec!["/data/a".into()], choices: vec![("k".into(), "v".into())], filter });
    assert_eq!(reply_of(Answer { id: 5, chosen: None }), Reply::Cancelled);
}
