//! FP-1: what a program's line carries beside the look: output that waits goes on when the program takes more (and
//! a program that takes nothing is ended), two windows keep their programs' input apart, a window has at most one
//! picture at the decoder (whether a part's source changes or its parts' ids), and a failed picture and a new size
//! reach the program.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use progwin::msg::{decode, encode};
use progwin::{Event, Look, Node, Source, ToDesk, ToProg};
use smithay::input::keyboard::{Keysym, ModifiersState};
use smithay::reexports::calloop::EventLoop;

use crate::layout::Rect;
use crate::page::Part;
use crate::pwin::image::{Done, Job, key_of};
use crate::pwin::judge::{Allowed, Judged};
use crate::pwin::lay::Hit;
use crate::pwin::lay_tests::{pictures, until_pictures};
use crate::pwin::tests::{PID, feed, hit_of, judged, new_app, opened, plain_look, read_prog};
use crate::state::App;

const PID2: u32 = 4712;
const CONTENT: Rect = Rect { x: 0, y: 0, w: 1600, h: 1000 };

/// Whether the program's end has nothing to read now.
fn quiet(s: &mut UnixStream) -> bool {
    s.set_nonblocking(true).unwrap();
    let r = s.read(&mut [0u8; 1]);
    s.set_nonblocking(false).unwrap();
    r.is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
}

/// Reads what the socket holds now into `buf` and takes the whole messages out of it.
fn drain(s: &mut UnixStream, buf: &mut Vec<u8>, got: &mut Vec<ToProg>) {
    s.set_nonblocking(true).unwrap();
    let mut chunk = [0u8; 65536];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("{e}"),
        }
    }
    while buf.len() >= 4 {
        let n = u32::from_le_bytes(buf[..4].try_into().unwrap()) as usize;
        if buf.len() < 4 + n {
            break;
        }
        got.push(decode(&buf[4..4 + n]).unwrap());
        buf.drain(..4 + n);
    }
}

/// A program busy for a while: what its socket did not take goes on when it reads again, without another event
/// from Georg (bitscomp watches the socket for taking more, as libwayland-server does a client).
#[test]
fn output_that_waits_goes_on_when_the_program_reads_again() {
    let (_d, mut app) = new_app();
    let mut ev: EventLoop<App> = EventLoop::try_new().unwrap();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let no = app.pwin_link(&ev.handle(), ours, Ok(judged())).unwrap();
    const N: usize = 300;
    for i in 0..N {
        app.pwin_send(no, Event::FieldChanged { id: "note".into(), text: format!("{i:04}{}", "x".repeat(4000)) });
    }
    let (mut buf, mut got) = (Vec::new(), Vec::new());
    drain(&mut theirs, &mut buf, &mut got);
    assert!(got.len() < N, "1.2 MB do not fit the socket: some must wait ({} arrived)", got.len());
    let end = Instant::now() + Duration::from_secs(20);
    while got.len() < N {
        assert!(Instant::now() < end, "the waiting output did not go on within 20 s ({} of {N})", got.len());
        ev.dispatch(Some(Duration::from_millis(10)), &mut app).unwrap();
        drain(&mut theirs, &mut buf, &mut got);
    }
    for (i, m) in got.iter().enumerate() {
        assert!(matches!(m, ToProg::Event(Event::FieldChanged { text, .. }) if text.starts_with(&format!("{i:04}"))), "in order: {i}");
    }
    assert!(app.pwin.link(no).is_some(), "the line stays");
}

/// A program that takes nothing while more than a frame's worth (16 MiB) waits for it is ended with a word: bitscomp
/// never holds a program's output without bound.
#[test]
fn a_program_that_takes_nothing_is_ended() {
    let (_d, mut app) = new_app();
    let (ours, _theirs) = UnixStream::pair().unwrap();
    ours.set_nonblocking(true).unwrap();
    let no = app.pwin_add(ours, judged());
    let mib = "x".repeat(1 << 20);
    for _ in 0..18 {
        app.pwin_send(no, Event::FieldChanged { id: "note".into(), text: mib.clone() });
    }
    assert!(app.pwin.link(no).is_none(), "the line ended");
    let notice = app.desk.notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert_eq!(notice, format!("„progwin-demo“ wurde geschlossen: {} (mehr als 16 MiB warten).", crate::pwin::link::STUCK));
}

/// A second program's window `zweit` open as page PID2.
fn second(app: &mut App) -> (u64, UnixStream, UnixStream) {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    ours.set_nonblocking(true).unwrap();
    let mut r = ours.try_clone().unwrap();
    let j = Judged { pid: 98, exe: "/bin/zweit".into(), windows: vec![Allowed { window: "zweit".into(), entry: "zweit".into(), name: "Zweit".into(), serve: false }] };
    let no = app.pwin_add(ours, j);
    theirs.write_all(&encode(&ToDesk::Hello { version: progwin::VERSION, window: "zweit".into() })).unwrap();
    theirs.write_all(&encode(&ToDesk::Look(plain_look()))).unwrap();
    assert!(feed(app, no, &mut r).1.is_some(), "the hello opens the window");
    assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
    app.page_spawned(PID2, &["/boot/BITSOS2/bin/bitscomp", "page", "program", "zweit", "zweit", "Zweit"]);
    (no, r, theirs)
}

/// Two program windows open: a click goes to the program of the window clicked only, a field's keys to its own
/// program only, a key to the program of the window it is for only, and a key with no program window focused to
/// no program.
#[test]
fn two_windows_keep_their_programs_input_apart() {
    let (_d, mut app) = new_app();
    let (one, _r1, mut first) = opened(&mut app, &plain_look());
    let (two, _r2, mut other) = second(&mut app);
    app.pwin_lay(one, CONTENT).unwrap();
    app.pwin_lay(two, CONTENT).unwrap();
    let i = hit_of(&app, two, |h| *h == Hit::Press("add".into()));
    app.pwin_act(PID2, Part::Win(i));
    assert_eq!(read_prog(&mut other), ToProg::Event(Event::Pressed { id: "add".into() }));
    assert!(quiet(&mut first), "the first program got nothing of the second window's click");
    let i = hit_of(&app, one, |h| *h == Hit::Field("note".into()));
    app.pwin_act(PID, Part::Win(i));
    let none = ModifiersState::default();
    app.page_key(PID, Keysym::B, &none);
    assert_eq!(read_prog(&mut first), ToProg::Event(Event::FieldChanged { id: "note".into(), text: "B".into() }));
    assert!(quiet(&mut other), "the second program got nothing of the first window's field");
    assert!(app.pwin_key_to(PID2, Keysym::F5, &none));
    assert_eq!(read_prog(&mut other), ToProg::Event(Event::Key { key: "F5".into(), text: String::new(), ctrl: false, alt: false, shift: false }));
    assert!(quiet(&mut first), "the first program got nothing of the second window's key");
    assert!(app.ws.focused().is_none());
    assert!(!app.pwin_key(Keysym::F5, &none), "no program window has the focus: no program gets the key");
    assert!(!app.pwin_key_to(1234, Keysym::F5, &none), "a page that is no program window");
    assert!(quiet(&mut first) && quiet(&mut other));
}

fn picture(n: u8) -> Node {
    Node::Image { id: "bild".into(), source: Source::bytes(&[progwin::sample::PIXEL_PNG, &[n]].concat()), alt: "Bild".into() }
}

/// A part whose picture changes faster than it is decoded has one source at the decoder at a time: the 50 between
/// are never decoded, the newest goes when the one there is done, and the stale result is not shown or sent.
#[test]
fn a_part_has_at_most_one_picture_at_the_decoder() {
    let (_d, mut app) = new_app();
    let (tx, jobs) = std::sync::mpsc::channel::<Job>();
    app.pwin.images.tx = Some(tx);
    let look = Look { root: Node::Column { id: "page".into(), children: vec![picture(0)] } };
    let (no, mut r, mut theirs) = opened(&mut app, &look);
    let first: Vec<Job> = jobs.try_iter().collect();
    assert_eq!(first.len(), 1);
    for n in 1..=50 {
        theirs.write_all(&encode(&ToDesk::Patch(picture(n)))).unwrap();
    }
    assert!(feed(&mut app, no, &mut r).0);
    assert_eq!(app.pwin.link(no).unwrap().line.look().unwrap().root.find("bild"), Some(&picture(50)), "all 50 patches were read");
    assert_eq!(jobs.try_iter().count(), 0, "none while one is at the decoder");
    app.pwin_image_done(Done { link: no, id: "bild".into(), key: first[0].key, result: Err("veraltet".into()) });
    let next: Vec<Job> = jobs.try_iter().collect();
    let Node::Image { source, .. } = picture(50) else { unreachable!() };
    assert_eq!(next.iter().map(|j| j.key).collect::<Vec<_>>(), [key_of(&source)], "the newest goes next");
    assert!(quiet(&mut theirs), "a stale result is not the program's");
    let px = crate::pwin::image::pixels(progwin::sample::PIXEL_PNG).unwrap();
    app.pwin_image_done(Done { link: no, id: "bild".into(), key: next[0].key, result: Ok(px) });
    assert!(matches!(app.pwin.link(no).unwrap().win.pics.get("bild"), Some(crate::pwin::image::Pic::Ready(..))));
    assert_eq!(jobs.try_iter().count(), 0);
}

/// Looks whose pictures come under new part ids each time (a list paging) put one picture at a time at the decoder,
/// not one per id: 10 looks of 32 new pictures leave one job, the next is one the newest look names, and the
/// pictures of the looks between are never decoded.
#[test]
fn new_picture_ids_do_not_pile_up_at_the_decoder() {
    let (_d, mut app) = new_app();
    let (tx, jobs) = std::sync::mpsc::channel::<Job>();
    app.pwin.images.tx = Some(tx);
    let page = |round: u8| Look {
        root: Node::Column {
            id: "page".into(),
            children: (0..32u8)
                .map(|i| Node::Image { id: format!("r{round}i{i}"), source: Source::bytes(&[progwin::sample::PIXEL_PNG, &[round, i]].concat()), alt: "Bild".into() })
                .collect(),
        },
    };
    let (no, mut r, mut theirs) = opened(&mut app, &page(0));
    for round in 1..10 {
        theirs.write_all(&encode(&ToDesk::Look(page(round)))).unwrap();
    }
    assert!(feed(&mut app, no, &mut r).0);
    let first: Vec<Job> = jobs.try_iter().collect();
    assert_eq!(first.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["r0i0"], "one job for the window, not 320");
    app.pwin_image_done(Done { link: no, id: first[0].id.clone(), key: first[0].key, result: Err("veraltet".into()) });
    let next: Vec<Job> = jobs.try_iter().collect();
    assert_eq!(next.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["r9i0"], "the next is the newest look's");
    assert!(quiet(&mut theirs), "a stale result is not the program's");
    let pics = &app.pwin.link(no).unwrap().win.pics;
    assert!(pics.len() == 32 && pics.keys().all(|id| id.starts_with("r9")), "only the newest look's pictures are kept");
}

/// A picture that cannot be shown: the program learns which and why, and `ctl prog` shows its placeholder. The
/// window's size and theme reach the program once, and again when one of them changes.
#[test]
fn a_failed_picture_and_a_new_size_reach_the_program() {
    let (_d, mut app) = new_app();
    let mut ev = pictures(&mut app);
    let look = Look { root: Node::Column { id: "page".into(), children: vec![Node::Image { id: "bild".into(), source: Source::bytes(b"kein Bild"), alt: "Ein Bild".into() }] } };
    let (no, _r, mut theirs) = opened(&mut app, &look);
    until_pictures(&mut app, &mut ev, no);
    match read_prog(&mut theirs) {
        ToProg::Event(Event::ImageFailed { id, why }) => assert!(id == "bild" && !why.is_empty(), "{id}: {why}"),
        m => panic!("ImageFailed, not {m:?}"),
    }
    app.pwin_lay(no, CONTENT).unwrap();
    let out = crate::pwin::ctl::ctl(&mut app, &["prog"]).unwrap().unwrap();
    assert!(out.contains("item id=bild kind=image alt=\"Ein Bild\" pic=failed"), "{out}");
    let c = Rect { x: 0, y: 0, w: 900, h: 600 };
    let (pct, dark) = ((app.theme.scale * 100.0).round() as u32, app.theme.dark);
    app.pwin_tell(no, c);
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::Geometry { width: 900, height: 600, scale_percent: pct, dark }));
    app.pwin_tell(no, c);
    assert!(quiet(&mut theirs), "the same size is not told again");
    app.theme = std::rc::Rc::new(crate::theme::Theme { scale: 1.5, ..(*app.theme).clone() });
    app.pwin_tell(no, c);
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::Geometry { width: 900, height: 600, scale_percent: 150, dark }));
    app.pwin_tell(no, Rect { w: 1000, ..c });
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::Geometry { width: 1000, height: 600, scale_percent: 150, dark }));
}
