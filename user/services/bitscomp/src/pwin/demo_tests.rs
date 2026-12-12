//! FP-1: the test program (user/tools/progwin-demo) against bitscomp's end: its window shows what
//! host/tests/wy/progwin-demo.expected lists (`ctl prog` without the rectangles), a click comes back as its echo,
//! and closing the window ends it cleanly. In-process here; the built program itself in the scenario
//! host/tests/wy/10-progwin-demo.sh, which runs `the_built_demo_program_draws_its_window`.

use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

use crate::layout::Rect;
use crate::pwin::lay::Hit;
use crate::pwin::lay_tests::{pictures, until_pictures};
use crate::pwin::tests::{PID, judged, new_app, page_argv};
use crate::state::App;

type Loop = smithay::reexports::calloop::EventLoop<'static, App>;

const EXPECTED: &str = include_str!("../../../../../host/tests/wy/progwin-demo.expected");
const CONTENT: Rect = Rect { x: 0, y: 0, w: 1600, h: 4000 };

/// `ctl prog`'s lines without the rectangles and the line's numbers (they differ by run, not by what shows).
fn dump(app: &mut App) -> String {
    let out = crate::pwin::ctl::ctl(app, &["prog"]).unwrap().unwrap();
    out.lines().map(|l| l.split(" at=").next().unwrap_or(l)).filter(|l| !l.starts_with("prog ")).collect::<Vec<_>>().join("\n")
}

/// Reads line `no` until `done` holds (the program runs on its own thread or process; a guard, not a wait); the
/// loop turns too, for the pictures.
fn until(app: &mut App, ev: &mut Loop, no: u64, r: &mut UnixStream, what: &str, done: impl Fn(&App) -> bool) {
    r.set_nonblocking(false).unwrap();
    r.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while !done(app) {
        assert!(Instant::now() < end, "{what}: not within 20 s");
        let (open, argv) = app.pwin_feed(no, r);
        assert!(open, "{what}: the line ended");
        if argv.is_some() {
            app.page_spawned(PID, &page_argv());
        }
        ev.dispatch(Some(Duration::ZERO), app).unwrap();
    }
}

fn shows(app: &App, id: &str, text: &str) -> bool {
    app.pwin.links.first().and_then(|l| l.line.look()).and_then(|l| l.root.find(id)).is_some_and(|n| matches!(n, progwin::Node::Text { text: t, .. } if t == text))
}

/// Drives a linked demo: its window as expected, a click echoed, the window closed.
fn drive(app: &mut App, no: u64, r: &mut UnixStream) {
    let mut ev = pictures(app);
    until(app, &mut ev, no, r, "the first look", |a| a.pwin_no_of(PID).is_some() && a.pwin.links[0].line.look().is_some());
    until_pictures(app, &mut ev, no);
    app.pwin_lay(no, CONTENT).unwrap();
    let got = dump(app);
    assert_eq!(got.trim_end(), EXPECTED.trim_end(), "the demo's window (host/tests/wy/progwin-demo.expected):\n{got}");
    let i = app.pwin.links[0].win.laid.as_ref().unwrap().3.hits.iter().position(|(h, _)| *h == Hit::Press("add".into())).unwrap();
    app.pwin_act(PID, crate::page::Part::Win(i));
    until(app, &mut ev, no, r, "the echo", |a| shows(a, "echo", "gedrückt: add"));
    app.pages.by_pid.remove(&PID);
    app.pwin_pages_gone();
}

/// The test program's window shows every part as expected, echoes a click and ends cleanly when it is closed.
#[test]
fn the_demo_window_draws_and_echoes() {
    let (_d, mut app) = new_app();
    let (ours, theirs) = UnixStream::pair().unwrap();
    let mut r = ours.try_clone().unwrap();
    let no = app.pwin_add(ours, judged());
    let t = std::thread::spawn(move || {
        let mut c = progwin::Client::over(theirs, progwin_demo::WINDOW)?;
        let mut out = Vec::new();
        progwin_demo::run(&mut c, &mut out).map(|()| String::from_utf8_lossy(&out).into_owned())
    });
    drive(&mut app, no, &mut r);
    let echoed = t.join().unwrap().expect("closing ends it cleanly");
    assert!(echoed.lines().any(|l| l == "gedrückt: add") && echoed.ends_with("geschlossen\n"), "{echoed}");
}

/// The built test program (path in PROGWIN_DEMO, which host/tests/wy/10-progwin-demo.sh sets) finds the socket
/// where bitscomp puts it (link::socket_path in the run folder) by the session's environment, draws the expected
/// window, echoes a click and exits 0 when closed. The peer is not judged here (a Linux host's kernel keeps no
/// record of programs: entry_tests.rs judges the label as BitsOS's kernel writes it).
#[test]
#[ignore = "fed by the scenario host/tests/wy/10-progwin-demo.sh (the built musl program)"]
fn the_built_demo_program_draws_its_window() {
    let exe = std::env::var("PROGWIN_DEMO").expect("PROGWIN_DEMO names the built progwin-demo (the scenario sets it)");
    let dir = crate::library::tests::scratch("pwin-demo-run");
    let listener = UnixListener::bind(crate::pwin::link::socket_path(&dir, "wl-demo")).unwrap();
    let mut child = std::process::Command::new(&exe)
        .env("XDG_RUNTIME_DIR", &dir)
        .env("WAYLAND_DISPLAY", "wl-demo")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("{exe}: {e}"));
    listener.set_nonblocking(true).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    let ours = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(child.try_wait().unwrap().is_none(), "{exe} ended before it connected");
                assert!(Instant::now() < end, "{exe} did not connect within 20 s");
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("accept: {e}"),
        }
    };
    let (_d, mut app) = new_app();
    let mut r = ours.try_clone().unwrap();
    let no = app.pwin_add(ours, judged());
    drive(&mut app, no, &mut r);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{exe}: {:?}", out.status);
    let echoed = String::from_utf8_lossy(&out.stdout);
    assert!(echoed.lines().any(|l| l == "gedrückt: add") && echoed.ends_with("geschlossen\n"), "{echoed}");
}
