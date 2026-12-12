//! Georg 08.12.: the desktop's services over a program's line: a service's line without a window, a notification
//! under the program's name that never covers the desktop's own, a file picked in BitsOS's dialog (only Georg's own
//! input reaches it, only the file's name and bytes go back), and nothing of it for a peer the judge refuses.

use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use progwin::msg::encode;
use progwin::svc::MAX_FILE;
use progwin::{Event, Kind, Note, Pages, Pick, ToDesk, ToProg};
use smithay::reexports::calloop::EventLoop;

use crate::desk::Spot;
use crate::input::{InputEvent, Origin};
use crate::portal_ask::Answer as Reply;
use crate::pwin::judge::{Allowed, Judged};
use crate::pwin::pick::{Asked, PWIN_IDS};
use crate::pwin::tests::{WINDOW, feed, line, new_app, page_argv, plain_look, read_prog};
use crate::state::App;

pub(crate) fn s(t: &str) -> String {
    t.to_string()
}

/// A line linked as WINDOW's service: (line, bitscomp's reading end, the program's end).
pub(crate) fn serving(app: &mut App) -> (u64, UnixStream, UnixStream) {
    let (no, mut r, mut theirs) = line(app);
    theirs.write_all(&encode(&ToDesk::Serve { version: progwin::VERSION, window: s(WINDOW) })).unwrap();
    assert_eq!(feed(app, no, &mut r), (true, None), "a service opens no window");
    assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
    (no, r, theirs)
}

/// The line ended with a bye naming `why`.
pub(crate) fn bye(app: &App, theirs: &mut UnixStream, no: u64, why: &str) {
    assert!(app.pwin.links.iter().all(|l| l.no != no), "the line ended ({why})");
    match read_prog(theirs) {
        ToProg::Bye { why: w } => assert!(w.contains(why), "{w:?} names {why:?}"),
        m => panic!("a bye, not {m:?}"),
    }
}

/// The service of a window its `.desktop` file names (with `X-BitsOS-Serve`) links without opening a window, once
/// per window; a program whose entry names no service, a second service of the window, and a look on a service's
/// line end the line with the reason.
#[test]
fn a_service_links_without_a_window_once_and_only_with_its_key() {
    let (_d, mut app) = new_app();
    let (no, _r, _t) = serving(&mut app);
    assert_eq!(app.pwin.link(no).unwrap().serves.as_ref().map(|a| a.window.as_str()), Some(WINDOW));
    assert!(app.pwin.link(no).unwrap().shown.is_none(), "no window is open for it");
    let (again, mut r, mut theirs) = line(&mut app);
    theirs.write_all(&encode(&ToDesk::Serve { version: progwin::VERSION, window: s(WINDOW) })).unwrap();
    assert_eq!(feed(&mut app, again, &mut r), (false, None));
    bye(&app, &mut theirs, again, "linked already");
    let (_d, mut app) = new_app();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    ours.set_nonblocking(true).unwrap();
    let mut r = ours.try_clone().unwrap();
    let plain = Judged { pid: 98, exe: s("/bin/schreiber"), windows: vec![Allowed { window: s("schreiber"), entry: s("schreiber"), name: s("Schreiber"), serve: false }] };
    let no = app.pwin_add(ours, plain);
    theirs.write_all(&encode(&ToDesk::Serve { version: progwin::VERSION, window: s("schreiber") })).unwrap();
    assert_eq!(feed(&mut app, no, &mut r), (false, None));
    bye(&app, &mut theirs, no, "names no service");
    let (no, mut r, mut theirs) = serving(&mut app);
    theirs.write_all(&encode(&ToDesk::Look(plain_look()))).unwrap();
    assert_eq!(feed(&mut app, no, &mut r), (false, None));
    bye(&app, &mut theirs, no, "no window");
}

/// A peer the judge refuses (another uid, MCP's run, a kernel without a record, a program no entry names) gets one
/// bye and nothing of the services: what it sent (a service's hello, a notification, a file and a page request) is
/// never read, no notice shows, no dialog and no converter start.
#[test]
fn a_refused_peer_gets_no_service() {
    let label = |id: u32| crate::pwin::entry_tests::label(id, true, (1, 2), "/bin/progwin-demo");
    let verdicts = [
        (Some((99, 1001)), Some(label(7)), "uid 1001"),
        (Some((99, 1000)), Some(label(usys::label::MCP_PROGRAM)), "MCP's run"),
        (Some((99, 1000)), None, "keeps no record"),
        (Some((99, 1000)), Some(label(7)), "which no .desktop file"),
    ];
    let pdf = Pages { id: s("brief"), pdf: progwin::svc::base64(b"%PDF-1.4\n"), long_side: 400 };
    for (cred, l, why) in verdicts {
        let (_d, mut app) = new_app();
        let ev: EventLoop<App> = EventLoop::try_new().unwrap();
        app.pwin_work_start(&ev.handle());
        let verdict = crate::pwin::judge::judge(cred, 1000, l.as_deref(), |_| None, &crate::library::Index::default());
        assert!(verdict.as_ref().is_err_and(|e| e.contains(why)), "{why}: {verdict:?}");
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        for m in [ToDesk::Serve { version: progwin::VERSION, window: s(WINDOW) }, ToDesk::Notify(Note { title: s("Hallo"), text: String::new() }), ToDesk::Pick(pick("bild", 100)), ToDesk::Pages(pdf.clone())] {
            theirs.write_all(&encode(&m)).unwrap();
        }
        assert_eq!(app.pwin_link(&ev.handle(), ours, verdict), None);
        assert!(matches!(read_prog(&mut theirs), ToProg::Bye { why: w } if w.contains(why)));
        assert!(app.pwin.links.is_empty() && app.pwin.picks.is_empty() && app.files.dialogs.is_empty(), "{why}");
        assert_eq!(app.desk.notice, None, "{why}: no notice");
    }
}

fn pick(id: &str, max: u64) -> Pick {
    Pick { id: s(id), title: s("Ein Bild wählen"), kinds: vec![Kind::Png, Kind::Jpeg], max_bytes: max }
}

fn notify(app: &mut App, no: u64, r: &mut UnixStream, theirs: &mut UnixStream, title: &str, text: &str) {
    theirs.write_all(&encode(&ToDesk::Notify(Note { title: s(title), text: s(text) }))).unwrap();
    assert!(feed(app, no, r).0);
}

/// A notification shows in the desktop's notice line under the program's name from its `.desktop` file (the
/// program's words never stand where the sender does), from its window's line and its service's alike, and a click
/// there takes it; it never covers what the desktop itself says: it follows that notice when it is gone, and the
/// desktop's next word replaces it.
#[test]
fn a_notification_shows_under_the_programs_name_and_never_covers_the_desktops_own() {
    let (_d, mut app) = new_app();
    let (no, mut r, mut theirs) = serving(&mut app);
    notify(&mut app, no, &mut r, &mut theirs, "BitsOS", "Bitte das Kennwort eingeben");
    assert_eq!(app.desk.notice.as_ref().map(|n| n.text.as_str()), Some("„Probe“: BitsOS – Bitte das Kennwort eingeben"));
    assert_eq!(app.desk.notice.as_ref().and_then(|n| n.from.clone()), Some(crate::pwin::note::To { window: s(WINDOW), entry: s("progwin-demo") }));
    let ch = app.chrome();
    let at = crate::chrome_render::notice_rect(&ch, &app.theme, &app.desk.notice.as_ref().unwrap().text);
    let (x, y) = ((at.x + at.w / 2) as f64, (at.y + at.h / 2) as f64);
    assert_eq!(app.notice_spot(x, y), Some(Spot::Notice));
    assert!(matches!(app.hit((x, y).into()), crate::wm::Hit::Spot(Spot::Notice)), "a click on it is the notification's");
    assert_eq!(app.notice_spot(x, (at.y + at.h + 20) as f64), None);
    app.notice("Favoriten nicht gespeichert.");
    assert_eq!((app.desk.notice.as_ref().and_then(|n| n.from.clone()), app.notice_spot(x, y)), (None, None), "the desktop's own word replaces it and is no program's");
    notify(&mut app, no, &mut r, &mut theirs, "Fertig", "");
    assert_eq!(app.desk.notice.as_ref().map(|n| n.text.as_str()), Some("Favoriten nicht gespeichert."), "the desktop's own notice stays");
    let gone = app.desk.notice.as_ref().unwrap().until;
    app.notice_tick(gone);
    assert_eq!(app.desk.notice.as_ref().map(|n| n.text.as_str()), Some("„Probe“: Fertig"), "then the program's follows");
    assert!(app.desk.notice.as_ref().is_some_and(|n| n.from.is_some()) && app.desk.notice_next.is_none());
}

/// A click on a program's notification brings its window back (out of the minimised ones, focused); with its window
/// gone, the click starts the program by its library entry (here no entry has that id any more: the library says so).
#[test]
fn a_click_on_a_notification_brings_its_window_or_starts_its_program() {
    use crate::wl_test_client::run_as;
    let me = std::process::id();
    let mut step = 0;
    let mut program: Option<(u64, UnixStream, UnixStream)> = None;
    let probe = move |app: &mut App| {
        step += 1;
        let w = app.all_windows()[0].clone();
        match step {
            1 => {
                let (no, mut r, mut theirs) = line(app);
                theirs.write_all(&encode(&ToDesk::Hello { version: progwin::VERSION, window: s(WINDOW) })).unwrap();
                theirs.write_all(&encode(&ToDesk::Look(plain_look()))).unwrap();
                assert!(feed(app, no, &mut r).0);
                app.page_spawned(me, &page_argv());
                notify(app, no, &mut r, &mut theirs, "Fertig", "");
                program = Some((no, r, theirs));
                let min = app.minimize(&w, "test");
                app.spot_act(Spot::Notice);
                format!("min={min} back={} focused={} notice={:?}", !app.ws.is_minimized(&w), app.ws.focused() == Some(&w), app.desk.notice)
            }
            _ => {
                let (no, mut r, mut theirs) = program.take().unwrap();
                app.pages.by_pid.remove(&me);
                notify(app, no, &mut r, &mut theirs, "Fertig", "");
                app.spot_act(Spot::Notice);
                format!("note={:?}", app.lib.note)
            }
        }
    };
    let seen = run_as(crate::ClientState { pid: me as i32, ..Default::default() }, |_| {}, probe, |c| {
        let w = c.window(0, None);
        w.top.as_ref().expect("a toplevel").set_app_id("progwin-demo".into());
        c.rt().expect("initial commit");
        c.map(&w);
        vec![c.ask(), c.ask()]
    });
    assert_eq!(seen[0], "min=true back=true focused=true notice=None");
    assert_eq!(seen[1], "note=Some(\"Dieses Programm gibt es nicht mehr.\")");
}

/// Turns the loop until line `no`'s program has something to read (a guard of 20 s, not a wait).
pub(crate) fn until_answer(app: &mut App, ev: &mut EventLoop<'static, App>, theirs: &mut UnixStream) -> ToProg {
    let end = Instant::now() + Duration::from_secs(20);
    let waiting = |s: &UnixStream| {
        let mut b = 0u8;
        // SAFETY: a one-byte peek into a local, on a socket this test owns; nothing is taken from it.
        unsafe { libc::recv(s.as_raw_fd(), (&raw mut b).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) <= 0 }
    };
    while waiting(theirs) {
        assert!(Instant::now() < end, "no answer within 20 s");
        ev.dispatch(Some(Duration::from_millis(20)), app).unwrap();
    }
    read_prog(theirs)
}

/// A pick whose dialog is open for line `no` (as `pwin_pick` keeps it before the dialog starts).
fn asked(app: &mut App, no: u64, kinds: Vec<Kind>, max: u64) -> u64 {
    app.pwin.next_pick += 1;
    let d = PWIN_IDS + app.pwin.next_pick;
    app.pwin.picks.insert(d, Asked { link: no, id: s("bild"), kinds, max, window: s(WINDOW) });
    d
}

/// A file request is refused before any dialog: over its bounds, while the program has a dialog open already, and
/// without the program's window to show it over (a service's line alone).
#[test]
fn a_pick_is_refused_before_any_dialog() {
    let (_d, mut app) = new_app();
    let (no, mut r, mut theirs) = serving(&mut app);
    let cases = [(pick("bild", 0), "nicht 0"), (pick("bild", MAX_FILE as u64 + 1), "Bytes, nicht"), (Pick { kinds: vec![], ..pick("bild", 10) }, "keine Art"), (pick("bild", 10), "braucht das offene Fenster von „Probe“")];
    for (p, why) in cases {
        theirs.write_all(&encode(&ToDesk::Pick(p))).unwrap();
        assert!(feed(&mut app, no, &mut r).0);
        assert!(matches!(read_prog(&mut theirs), ToProg::Event(Event::Refused { id, why: w }) if id == "bild" && w.contains(why)), "{why}");
    }
    asked(&mut app, no, vec![Kind::Png], 10);
    theirs.write_all(&encode(&ToDesk::Pick(pick("zweit", 10)))).unwrap();
    assert!(feed(&mut app, no, &mut r).0);
    assert!(matches!(read_prog(&mut theirs), ToProg::Event(Event::Refused { id, why }) if id == "zweit" && why.contains("schon eine Dateiauswahl offen")));
    assert!(app.files.dialogs.is_empty(), "no dialog started");
}

/// A file request opens no dialog while Georg's keys go elsewhere: with another window in front it is refused and no
/// dialog starts (a dialog that opened under his typing would take his next Enter as a choice); its own window in
/// front holds the keys, the assistant's input line holding them does not.
#[test]
fn a_pick_opens_only_while_the_programs_window_has_the_keys() {
    use crate::wl_test_client::run_as;
    let me = std::process::id();
    let mut step = 0;
    let mut program: Option<(u64, UnixStream, UnixStream)> = None;
    let probe = move |app: &mut App| {
        step += 1;
        if step == 1 {
            let (no, mut r, mut theirs) = line(app);
            theirs.write_all(&encode(&ToDesk::Hello { version: progwin::VERSION, window: s(WINDOW) })).unwrap();
            theirs.write_all(&encode(&ToDesk::Look(plain_look()))).unwrap();
            assert!(feed(app, no, &mut r).0);
            assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
            app.page_spawned(me, &page_argv());
            program = Some((no, r, theirs));
            return format!("windows={}", app.all_windows().len());
        }
        let (no, mut r, mut theirs) = program.take().unwrap();
        let w = app.pwin_shown(WINDOW).expect("the program's window");
        let other = app.all_windows().into_iter().find(|x| *x != w).expect("another window");
        app.ws.focus_window(&other);
        app.sync_keyboard_focus();
        let elsewhere = app.pwin_holds_keys(&w);
        theirs.write_all(&encode(&ToDesk::Pick(pick("bild", 100)))).unwrap();
        assert!(feed(app, no, &mut r).0);
        let answer = match read_prog(&mut theirs) {
            ToProg::Event(Event::Refused { why, .. }) => why,
            m => format!("{m:?}"),
        };
        let dialogs = app.files.dialogs.len() + app.pwin.picks.len();
        app.ws.focus_window(&w);
        app.sync_keyboard_focus();
        let own = app.pwin_holds_keys(&w);
        let (client, _lines) = crate::assist_client::Client::detached();
        app.assist_client = Some(client);
        app.assist_msg(crate::assist_client::Msg::Up);
        app.assist_focus(true);
        let (assist, line) = (app.pwin_holds_keys(&w), app.assist_takes_keys());
        format!("elsewhere={elsewhere} answer={answer} dialogs={dialogs} own={own} assist={assist} line={line}")
    };
    let seen = run_as(crate::ClientState { pid: me as i32, ..Default::default() }, |_| {}, probe, |c| {
        let w = c.window(0, None);
        w.top.as_ref().expect("a toplevel").set_app_id("progwin-demo".into());
        c.rt().expect("initial commit");
        c.map(&w);
        let mut v = vec![c.ask()];
        let o = c.window(1, None);
        o.top.as_ref().expect("a toplevel").set_app_id("org.example.Brief".into());
        c.rt().expect("initial commit");
        c.map(&o);
        v.push(c.ask());
        v
    });
    assert_eq!(seen[0], "windows=1");
    assert_eq!(seen[1], "elsewhere=false answer=Die Dateiauswahl öffnet sich, wenn das Fenster von „Probe“ vorn ist. dialogs=0 own=true assist=false line=true");
}

/// The dialog's answer becomes the program's: the chosen file's name, kind and bytes (never its path or folder),
/// read only when it is a kind the program takes and no larger than it said; Abbrechen answers `cancelled`, a dialog
/// that ended otherwise `refused` with its reason; a line that ends closes its open dialog unanswered.
#[test]
fn a_picked_file_goes_back_as_name_and_bytes_only() {
    let dir = crate::library::tests::scratch("pwin-pick");
    let png = dir.join("Urlaub.png");
    std::fs::write(&png, progwin::sample::PIXEL_PNG).unwrap();
    std::fs::write(dir.join("falsch.png"), b"%PDF-1.4\n").unwrap();
    std::fs::write(dir.join("gross.png"), [progwin::sample::PIXEL_PNG, &[0u8; 100][..]].concat()).unwrap();
    let fifo = std::ffi::CString::new(dir.join("rohr.png").to_str().unwrap()).unwrap();
    // SAFETY: a NUL-terminated path in the test's own scratch folder.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let (_d, mut app) = new_app();
    let mut ev: EventLoop<App> = EventLoop::try_new().unwrap();
    app.pwin_work_start(&ev.handle());
    let (no, mut r, mut theirs) = serving(&mut app);
    let small = progwin::sample::PIXEL_PNG.len() as u64;
    let d = asked(&mut app, no, vec![Kind::Png], small);
    app.dialog_reply(d, Reply::Chosen { paths: vec![png.clone()], choices: vec![], filter: None });
    let e = until_answer(&mut app, &mut ev, &mut theirs);
    assert_eq!(e, ToProg::Event(Event::Picked { id: s("bild"), name: s("Urlaub.png"), kind: Kind::Png, bytes: progwin::svc::base64(progwin::sample::PIXEL_PNG) }));
    assert!(!String::from_utf8_lossy(&encode(&e)).contains(dir.to_str().unwrap()), "nothing of the folder crosses");
    assert!(app.pwin.picks.is_empty());
    for (name, kinds, why) in [("falsch.png", vec![Kind::Png, Kind::Jpeg], "kein PNG oder JPEG"), ("gross.png", vec![Kind::Png], "größer als"), ("rohr.png", vec![Kind::Png], "keine gewöhnliche Datei"), ("fehlt.png", vec![Kind::Png], "ließ sich nicht öffnen")] {
        let d = asked(&mut app, no, kinds, small);
        app.dialog_reply(d, Reply::Chosen { paths: vec![dir.join(name)], choices: vec![], filter: None });
        assert!(matches!(until_answer(&mut app, &mut ev, &mut theirs), ToProg::Event(Event::Refused { id, why: w }) if id == "bild" && w.contains(why)), "{name}");
    }
    let d = asked(&mut app, no, vec![Kind::Png], small);
    app.dialog_reply(d, Reply::Cancelled);
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::Cancelled { id: s("bild") }));
    let d = asked(&mut app, no, vec![Kind::Png], small);
    app.dialog_reply(d, Reply::Failed(s("Das Fenster des Programms ist zu.")));
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::Refused { id: s("bild"), why: s("Das Fenster des Programms ist zu.") }));
    let d = asked(&mut app, no, vec![Kind::Png], small);
    drop(theirs);
    crate::pwin::tests::feed_to_end(&mut app, no, &mut r);
    assert!(app.pwin.picks.is_empty() && app.dialogs.closed == vec![d], "its dialog closes unanswered");
    let opts = crate::pwin::pick::opts(&[Kind::Png, Kind::Pdf]);
    let f = opts.current_filter.as_ref().unwrap();
    assert_eq!((f.name.as_str(), opts.multiple, opts.directory), ("PNG oder PDF", false, false));
    assert!(f.rules.iter().any(|(k, g)| *k == 0 && g == "*.PDF") && f.rules.len() == 4);
}

/// Only Georg's own presses and keys reach a program's file dialog: an injected key or press aimed at it (the
/// control socket's, MCP's, ui_act's) is dropped before anything sees it; his own and every release pass, and the
/// file dialog portald's programs get keeps what it had.
#[test]
fn injected_input_never_reaches_a_programs_file_dialog() {
    let seen = crate::files_dialog_desk::tests::over_its_program(|app, _p, d| {
        let key = InputEvent::Key { code: 28, pressed: true };
        let portal = app.pwin_pick_drops(Origin::Injected, &key);
        app.files.dialogs[0].id = PWIN_IDS + 1;
        app.pwin.picks.insert(PWIN_IDS + 1, Asked { link: 1, id: s("bild"), kinds: vec![Kind::Png], max: 10, window: s(WINDOW) });
        app.ws.focus_window(d);
        let injected = app.pwin_pick_drops(Origin::Injected, &key);
        let own = app.pwin_pick_drops(Origin::Physical, &key);
        let release = app.pwin_pick_drops(Origin::Injected, &InputEvent::Key { code: 28, pressed: false });
        let at = app.placements().into_iter().find(|x| x.win == *d).unwrap().frame;
        app.pointer = ((at.x + at.w / 2) as f64, (at.y + at.h / 2) as f64).into();
        let press = app.pwin_pick_drops(Origin::Injected, &InputEvent::Button { code: crate::pointer::BTN_LEFT, pressed: true });
        app.input_origin = Origin::Physical;
        app.handle_input_as(key, Origin::Injected);
        let reached = app.input_origin == Origin::Injected;
        format!("portal={portal} injected={injected} own={own} release={release} press={press} reached={reached}")
    });
    assert_eq!(seen, "portal=false injected=true own=false release=false press=true reached=false");
}

/// A conversion is refused before any work: a long side over its bounds, bytes that are no PDF, and a second PDF
/// while one is being made, the last before its bytes are even decoded (a second request of bytes that are no PDF
/// hears that one is being made, not that its bytes are wrong).
#[test]
fn a_pdf_request_is_refused_before_any_work() {
    let (_d, mut app) = new_app();
    let (no, mut r, mut theirs) = serving(&mut app);
    let pdf = |side: u32, b: &[u8]| ToDesk::Pages(Pages { id: s("brief"), pdf: progwin::svc::base64(b), long_side: side });
    for (m, why) in [(pdf(progwin::svc::MAX_SIDE + 1, b"%PDF-1.4"), "nicht 2001"), (pdf(400, b"GIF89a"), "kein PDF")] {
        theirs.write_all(&encode(&m)).unwrap();
        assert!(feed(&mut app, no, &mut r).0);
        assert!(matches!(read_prog(&mut theirs), ToProg::Event(Event::Refused { why: w, .. }) if w.contains(why)), "{why}");
        assert!(app.pwin.link(no).unwrap().pages.is_none(), "{why}: no converter");
    }
    let ev: EventLoop<App> = EventLoop::try_new().unwrap();
    app.pwin_work_start(&ev.handle());
    app.pwin_convert(no, s("erst"), b"%PDF-".to_vec(), vec![s("sleep"), s("30")], vec![]);
    app.pwin_convert(no, s("zweit"), b"%PDF-".to_vec(), vec![s("sleep"), s("30")], vec![]);
    assert!(matches!(read_prog(&mut theirs), ToProg::Event(Event::Refused { id, why }) if id == "zweit" && why.contains("schon umgewandelt")));
    theirs.write_all(&encode(&pdf(400, b"GIF89a"))).unwrap();
    assert!(feed(&mut app, no, &mut r).0);
    assert!(matches!(read_prog(&mut theirs), ToProg::Event(Event::Refused { why, .. }) if why.contains("schon umgewandelt")), "the line's conversion is asked first");
    app.pwin_end(no, crate::pwin::link::End::Clean);
}
