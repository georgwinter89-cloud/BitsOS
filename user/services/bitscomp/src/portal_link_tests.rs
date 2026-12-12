//! Wave 62 (PB): bitscomp's end of the file dialog's line: who may ask, the request line as portald writes it,
//! the answer line, which window a request belongs to, and the queue the dialog takes from.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use super::*;
use crate::portal_ask::{Filter, parse, pick, x11_id};
use crate::xdg_foreign::tests::{Step, with_window};

const LINE: &str = r#"{"v":1,"id":7,"method":"save_files","caller":{"pid":4242,"uid":1000,"sender":":busd.9"},"parent_window":"x11:1a00003","title":"Speichern","options":{"accept_label":"_Sichern","modal":false,"choices":[["enc","Kodierung",[["utf8","UTF-8"]],"utf8"],["bom","BOM",[],"false"]],"current_name":"x","current_folder":[47,100,255],"files":[[97],[98,255]]}}"#;

/// Only /bin/portald of the session's own uid may ask: another uid, another program, a program the kernel cannot
/// name and a kernel without the record (Linux) are refused.
#[test]
fn only_portald_of_the_session_may_ask() {
    let here = |p: &str| (p == PORTALD).then_some((8, 42));
    let label = |path: &str| format!("bitsos:program:2:0:init:8:42:{path}").into_bytes();
    assert_eq!(judge(Some((77, 1000)), 1000, Some(&label(PORTALD)), here), Ok(77));
    assert!(judge(Some((77, 1001)), 1000, Some(&label(PORTALD)), here).unwrap_err().contains("uid 1001"));
    assert!(judge(Some((77, 1000)), 1000, Some(&label("/bin/sh")), |_| Some((8, 42))).unwrap_err().contains("not /bin/portald"));
    assert!(judge(Some((77, 1000)), 1000, Some(&label(PORTALD)), |_| Some((8, 43))).is_err(), "another file at portald's place");
    assert!(judge(Some((77, 1000)), 1000, Some(b"bitsos:program:2:0:own:8:42:/bin/portald"), here).is_err(), "a namespace of its own");
    assert!(judge(Some((77, 1000)), 1000, None, here).unwrap_err().contains("keeps no record"));
    assert!(judge(None, 1000, Some(&label(PORTALD)), here).is_err());
}

/// portald's request line reads whole: method, caller, parent, title and every option, bytes that are no UTF-8
/// included; a line of another version or method is refused, absent options are the portal's defaults.
#[test]
fn the_request_line_reads_whole() {
    let r = parse(LINE).unwrap();
    assert_eq!((r.method, r.pid, r.parent.as_str(), r.title.as_str()), (Method::SaveFiles, 4242, "x11:1a00003", "Speichern"));
    let o = &r.opts;
    assert_eq!((o.accept_label.as_deref(), o.modal, o.multiple, o.directory), (Some("_Sichern"), false, false, false));
    assert_eq!(o.choices.len(), 2);
    assert_eq!((o.choices[1].id.as_str(), o.choices[1].options.len(), o.choices[1].initial.as_str()), ("bom", 0, "false"));
    assert_eq!(o.current_folder, Some(PathBuf::from(OsString::from_vec(b"/d\xff".to_vec()))));
    assert_eq!(o.files, [OsString::from("a"), OsString::from_vec(b"b\xff".to_vec())]);
    let plain = parse(r#"{"v":1,"id":1,"method":"open_file","caller":{"pid":5},"parent_window":"","title":"T","options":{"filters":[["Bilder",[[0,"*.png"],[1,"image/jpeg"]]]]}}"#).unwrap();
    assert_eq!((plain.opts.modal, plain.opts.multiple, plain.opts.directory), (true, false, false), "the portal's defaults");
    assert_eq!(plain.opts.filters, [Filter { name: "Bilder".into(), rules: vec![(0, "*.png".into()), (1, "image/jpeg".into())] }]);
    assert!(parse(&LINE.replace(r#""v":1"#, r#""v":2"#)).unwrap_err().contains("version"));
    assert!(parse(&LINE.replace("save_files", "print")).is_err());
    assert!(parse(&LINE.replace("[47,100,255]", "[47,100,256]")).is_err(), "256 is no byte");
    assert!(parse("{").is_err());
}

/// The answer's paths become percent-encoded file URIs (a name that is no UTF-8 too), with the choices (only when
/// there are some) and the filter; cancel is 1, any other end 2 with its reason.
#[test]
fn the_answer_line() {
    let a = Answer::Chosen {
        paths: vec![PathBuf::from("/data/home/1000/Bilder/a b.png"), PathBuf::from(OsString::from_vec(b"/tmp/\xff".to_vec()))],
        choices: vec![("enc".into(), "utf8".into())],
        filter: Some(Filter { name: "Bilder".into(), rules: vec![(0, "*.png".into())] }),
    };
    let v: serde_json::Value = serde_json::from_str(&portal_ask::answer_line(&a)).unwrap();
    assert_eq!(v["response"], 0);
    assert_eq!(v["uris"], serde_json::json!(["file:///data/home/1000/Bilder/a%20b.png", "file:///tmp/%FF"]));
    assert_eq!(v["choices"], serde_json::json!([["enc", "utf8"]]));
    assert_eq!(v["current_filter"], serde_json::json!(["Bilder", [[0, "*.png"]]]));
    let plain = Answer::Chosen { paths: vec![PathBuf::from("/a")], choices: Vec::new(), filter: None };
    assert_eq!(portal_ask::answer_line(&plain), r#"{"response":0,"uris":["file:///a"]}"#, "no choices, no key");
    assert_eq!(portal_ask::answer_line(&Answer::Cancelled), r#"{"response":1}"#);
    let f: serde_json::Value = serde_json::from_str(&portal_ask::answer_line(&Answer::Failed("Kein Fenster".into()))).unwrap();
    assert_eq!((f["response"].clone(), f["reason"].clone()), (serde_json::json!(2), serde_json::json!("Kein Fenster")));
}

/// A caller's window: its own, else its process group's, else its nearest ancestor's; none at all is none.
#[test]
fn the_callers_window_by_pid_group_and_ancestors() {
    let group = |p: u32| match p {
        10 | 11 => 10,
        20 | 21 => 20,
        p => p,
    };
    let parent = |p: u32| match p {
        31 => Some(30),
        30 => Some(3),
        _ => Some(1),
    };
    let pids = [0, 20, 11, 3];
    assert_eq!(pick(11, &pids, group, parent), Some(2), "the caller's own window");
    assert_eq!(pick(10, &pids, group, parent), Some(2), "a window of its process group");
    assert_eq!(pick(31, &pids, group, parent), Some(3), "the nearest ancestor with a window");
    assert_eq!(pick(99, &pids, group, parent), None, "no window: none (stop instead of guess)");
    assert_eq!(pick(5, &[0], |p| if p == 0 { 5 } else { p }, |_| None), None, "a window without a pid is nobody's group");
    assert_eq!((x11_id("x11:1a00003"), x11_id("x11:0x1A00003"), x11_id("x11:"), x11_id("wayland:1a")), (Some(0x1a00003), Some(0x1a00003), None, None));
}

/// A request for a program with a window is queued with that window, its room and the room's kind; one for a
/// program without any is ended at once.
#[test]
fn a_request_is_queued_with_its_window_and_room() {
    let me = std::process::id();
    let mut done = false;
    let app = with_window("wl-portal-link", |app, _| {
        if std::mem::replace(&mut done, true) {
            return Some(Step::End);
        }
        let req = |pid: u32| portal_ask::Request { pid, ..parse(LINE).unwrap() };
        let w = app.all_windows()[0].clone();
        assert!(app.dialog_ask(1, req(me)), "the test's own window");
        let a = app.dialogs.asks.pop_front().expect("queued");
        assert_eq!((a.id, a.window.clone(), a.parented, a.room, a.kind), (1, w.clone(), false, app.desk.active, app.room()));
        assert_eq!((a.method, a.title.as_str(), a.opts.current_name.as_deref()), (Method::SaveFiles, "Speichern", Some("x")));
        assert!(!app.dialog_ask(2, req(u32::MAX - 1)), "a program without a window");
        assert!(app.dialogs.asks.is_empty());
        None
    });
    assert!(done);
    drop(app);
}

/// An accepted connection of portald's: its line becomes an Ask, its end after the dialog took the Ask lands in
/// `closed`, its end while the Ask still waits takes the Ask back, and the dialog's answer goes out as one line that
/// ends the connection.
#[test]
fn a_connection_is_queued_closed_and_answered() {
    use smithay::reexports::calloop::EventLoop;
    use std::io::{Read, Write};
    let mut ev: EventLoop<'static, App> = EventLoop::try_new().unwrap();
    let h = ev.handle();
    let line = format!("{}\n", LINE.replace("4242", &std::process::id().to_string()));
    let mut done = false;
    let app = with_window("wl-portal-conn", |app, _| {
        if std::mem::replace(&mut done, true) {
            return Some(Step::End);
        }
        app.dialogs.handle = Some(h.clone());
        let mut turn = |app: &mut App, until: &dyn Fn(&App) -> bool| {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !until(app) {
                assert!(std::time::Instant::now() < end, "the loop did not get there");
                ev.dispatch(Some(std::time::Duration::from_millis(20)), app).unwrap();
            }
        };
        let open = |app: &mut App| {
            let (ours, mut theirs) = UnixStream::pair().unwrap();
            app.dialog_link(&h, ours);
            theirs.write_all(line.as_bytes()).unwrap();
            theirs
        };
        // Taken by the dialog, then portald closes: the id is the dialog's to end.
        let first = open(app);
        turn(app, &|a| !a.dialogs.asks.is_empty());
        let a = app.dialogs.asks.pop_front().unwrap();
        assert_eq!((a.method, a.parented), (Method::SaveFiles, false), "x11:1a00003 names no window: the caller's own");
        drop(first);
        turn(app, &|a| !a.dialogs.closed.is_empty());
        assert_eq!(app.dialogs.closed, [a.id]);
        // Closed while still queued: it never showed, so it is just gone.
        let second = open(app);
        turn(app, &|a| !a.dialogs.asks.is_empty());
        drop(second);
        turn(app, &|a| a.dialogs.asks.is_empty());
        assert_eq!(app.dialogs.closed, [a.id], "nothing for the dialog to end");
        // Answered: one line, then the connection ends.
        let mut third = open(app);
        turn(app, &|a| !a.dialogs.asks.is_empty());
        let id = app.dialogs.asks[0].id;
        app.dialog_answer(id, Answer::Cancelled);
        assert!(app.dialogs.asks.is_empty() && !app.dialogs.conns.contains_key(&id));
        let mut got = String::new();
        third.read_to_string(&mut got).unwrap();
        assert_eq!(got, "{\"response\":1}\n");
        None
    });
    assert!(done);
    drop(app);
}
