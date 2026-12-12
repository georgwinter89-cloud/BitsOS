//! FP-1: how a line begins and ends, what Georg's clicks and keys send and how a program's question is answered.
//! The peer's judgement is fed in (`pwin_link`'s verdict): a Linux host's kernel keeps no record of programs, so the
//! judge itself is tested on its inputs (entry_tests.rs, the label as BitsOS's kernel writes it).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use progwin::msg::{decode, encode};
use progwin::{Event, Look, Node, ToDesk, ToProg};
use smithay::input::keyboard::{Keysym, ModifiersState};
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::Display;

use crate::page::Part;
use crate::pwin::judge::{Allowed, Judged};
use crate::pwin::lay::Hit;
use crate::state::App;

pub(crate) const WINDOW: &str = "progwin-demo";
pub(crate) const PID: u32 = 4711;

pub(crate) fn new_app() -> (Display<App>, App) {
    let d = Display::<App>::new().expect("display");
    let app = App::new(d.handle(), "wl-prog-test".into(), (2560, 1440));
    (d, app)
}

pub(crate) fn judged() -> Judged {
    Judged { pid: 99, exe: "/bin/progwin-demo".into(), windows: vec![Allowed { window: WINDOW.into(), entry: "progwin-demo".into(), name: "Probe".into(), serve: true }] }
}

/// The page argv bitscomp runs for the window (as installed: /boot/.../bitscomp).
pub(crate) fn page_argv() -> Vec<&'static str> {
    vec!["/boot/BITSOS2/bin/bitscomp", "page", "program", WINDOW, "progwin-demo", "Probe"]
}

/// The program's next message (blocking up to a second).
pub(crate) fn read_prog(s: &mut UnixStream) -> ToProg {
    s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let mut len = [0u8; 4];
    s.read_exact(&mut len).expect("a frame for the program");
    let mut body = vec![0u8; u32::from_le_bytes(len) as usize];
    s.read_exact(&mut body).unwrap();
    decode(&body).unwrap()
}

/// A line of an accepted program: (line, bitscomp's reading end, the program's end).
pub(crate) fn line(app: &mut App) -> (u64, UnixStream, UnixStream) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    ours.set_nonblocking(true).unwrap();
    let read = ours.try_clone().unwrap();
    (app.pwin_add(ours, judged()), read, theirs)
}

pub(crate) fn feed(app: &mut App, no: u64, r: &mut UnixStream) -> (bool, Option<Vec<String>>) {
    app.pwin_feed(no, r)
}

/// Takes the part `id` out of the tree `n` (not `n` itself); whether it was there.
pub(crate) fn remove(n: &mut Node, id: &str) -> bool {
    let Some(children) = n.children_mut() else { return false };
    if let Some(i) = children.iter().position(|c| c.id() == id) {
        children.remove(i);
        return true;
    }
    children.iter_mut().any(|c| remove(c, id))
}

/// The sample without its picture and its question: a look whose events are Georg's alone (a picture's failure
/// would be one more message for the program, a question a dialog over the window).
pub(crate) fn plain_look() -> Look {
    let mut look = progwin::sample::look("");
    assert!(remove(&mut look.root, "pixel") && remove(&mut look.root, "ask"));
    look
}

/// Reads line `no` until it ends (calloop calls again while the socket is readable: a short read stops a fill).
pub(crate) fn feed_to_end(app: &mut App, no: u64, r: &mut UnixStream) {
    for _ in 0..100_000 {
        if !feed(app, no, r).0 {
            return;
        }
    }
    panic!("the line did not end");
}

/// A line whose window is open as page `PID`, the look `look` shown.
pub(crate) fn opened(app: &mut App, look: &Look) -> (u64, UnixStream, UnixStream) {
    let (no, mut r, mut theirs) = line(app);
    theirs.write_all(&encode(&ToDesk::Hello { version: progwin::VERSION, window: WINDOW.into() })).unwrap();
    theirs.write_all(&encode(&ToDesk::Look(look.clone()))).unwrap();
    let (open, argv) = feed(app, no, &mut r);
    assert!(open);
    let argv = argv.expect("the hello opens the window");
    assert_eq!(argv[argv.len() - 3..], [WINDOW, "progwin-demo", "Probe"]);
    assert_eq!(read_prog(&mut theirs), ToProg::Hello { version: progwin::VERSION });
    app.page_spawned(PID, &page_argv());
    (no, r, theirs)
}

fn ended_with(app: &App, theirs: &mut UnixStream, no: u64, part: &str) {
    assert!(app.pwin.links.iter().all(|l| l.no != no), "the line ended");
    match read_prog(theirs) {
        ToProg::Bye { why } => assert!(why.contains(part), "{why:?} names {part:?}"),
        m => panic!("a bye, not {m:?}"),
    }
    let notice = app.desk.notice.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(notice.starts_with("„") && notice.ends_with(&format!("“ wurde geschlossen: {}.", crate::pwin::link::RULE)), "Georg reads what happened in his words: {notice:?}");
}

/// A refused peer gets one bye with the reason and its line ends; nothing it sent is read.
#[test]
fn a_refused_peer_gets_the_reason_and_nothing_is_read() {
    let (_d, mut app) = new_app();
    let ev: EventLoop<App> = EventLoop::try_new().unwrap();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    theirs.write_all(b"\xff\xff\xff\xffno frame at all").unwrap();
    assert_eq!(app.pwin_link(&ev.handle(), ours, Err("pid 5 runs as uid 0".into())), None);
    assert!(app.pwin.links.is_empty());
    assert_eq!(read_prog(&mut theirs), ToProg::Bye { why: "pid 5 runs as uid 0".into() });
    // Then the line is closed: its end, or the reset of a socket closed with the peer's bytes unread; a line kept
    // open would leave the read waiting (WouldBlock after the timeout).
    let r = theirs.read(&mut [0u8; 1]);
    assert!(matches!(r, Ok(0)) || r.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionReset), "then the line is closed: {r:?}");
    assert_eq!(app.desk.notice, None, "a refusal is the log's, not Georg's");
    let (ours, _theirs) = UnixStream::pair().unwrap();
    assert!(app.pwin_link(&ev.handle(), ours, Ok(judged())).is_some(), "an accepted peer gets its line");
}

/// The hello opens only a window the program's .desktop file allows, and each window once.
#[test]
fn the_hello_opens_only_an_allowed_window_and_each_once() {
    let (_d, mut app) = new_app();
    let (no, mut r, mut theirs) = line(&mut app);
    theirs.write_all(&encode(&ToDesk::Hello { version: progwin::VERSION, window: "andere".into() })).unwrap();
    assert_eq!(feed(&mut app, no, &mut r), (false, None));
    ended_with(&app, &mut theirs, no, "names no window \"andere\"");
    let (first, _r1, _t1) = opened(&mut app, &plain_look());
    let (no, mut r, mut theirs) = line(&mut app);
    theirs.write_all(&encode(&ToDesk::Hello { version: progwin::VERSION, window: WINDOW.into() })).unwrap();
    assert_eq!(feed(&mut app, no, &mut r), (false, None));
    ended_with(&app, &mut theirs, no, "is open already");
    assert!(app.pwin.links.iter().any(|l| l.no == first), "the first window stays");
}

/// What does not hold ends the line with its reason: another version, a broken message, a look before the hello,
/// a frame over 16 MiB (refused by its length), a patch for a part the look lacks, a look over the limits.
#[test]
fn what_does_not_hold_ends_the_line_with_its_reason() {
    let hello = encode(&ToDesk::Hello { version: progwin::VERSION, window: WINDOW.into() });
    let look = encode(&ToDesk::Look(plain_look()));
    let mut many = plain_look();
    if let Node::Side { children, .. } = &mut many.root {
        children.push(Node::List { id: "huge".into(), rows: vec![Default::default(); progwin::check::MAX_ROWS + 1], selected: None });
    }
    let cases: Vec<(Vec<Vec<u8>>, &str)> = vec![
        (vec![encode(&ToDesk::Hello { version: 2, window: WINDOW.into() })], "version"),
        (vec![[&9u32.to_le_bytes()[..], b"{\"hello\":"].concat()], "a broken message"),
        (vec![look.clone()], "the first message is no hello"),
        (vec![hello.clone(), (17u32 << 20).to_le_bytes().to_vec()], "a frame of"),
        (vec![hello.clone(), look.clone(), encode(&ToDesk::Patch(Node::Heading { id: "nirgends".into(), text: "x".into() }))], "nirgends"),
        (vec![hello.clone(), encode(&ToDesk::Look(many))], "rows"),
    ];
    for (frames, why) in cases {
        let (_d, mut app) = new_app();
        let (no, mut r, mut theirs) = line(&mut app);
        // A look of 5 MiB fills the socket: the program writes on its own thread while bitscomp reads.
        let mut w = theirs.try_clone().unwrap();
        let writer = std::thread::spawn(move || frames.iter().try_for_each(|f| w.write_all(f)));
        feed_to_end(&mut app, no, &mut r);
        // bitscomp may end the line before the program wrote everything: then the write fails, and only so.
        if let Err(e) = writer.join().unwrap() {
            assert!(matches!(e.kind(), std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset), "{why}: {e}");
        }
        if why != "the first message is no hello" && why != "version" && why != "a broken message" {
            assert!(matches!(read_prog(&mut theirs), ToProg::Hello { .. }));
        }
        ended_with(&app, &mut theirs, no, why);
    }
}

/// A program that dies in the middle of a message: its line ends, Georg reads that it ended mid-message, its
/// window is asked to close; one that ends between messages goes without a word.
#[test]
fn a_program_dying_mid_frame_closes_its_window_with_a_word() {
    let (_d, mut app) = new_app();
    let (no, mut r, mut theirs) = opened(&mut app, &plain_look());
    let half = encode(&ToDesk::Patch(Node::Heading { id: "title".into(), text: "Neu".into() }));
    theirs.write_all(&half[..half.len() / 2]).unwrap();
    drop(theirs);
    feed_to_end(&mut app, no, &mut r);
    assert!(app.pwin.links.is_empty());
    let notice = app.desk.notice.as_ref().map(|n| n.text.clone()).unwrap();
    assert_eq!(notice, "„Probe“ wurde geschlossen: es endete mitten in einer Nachricht.");
    assert_eq!(app.pwin_no_of(PID), None, "the page has no line: its window closes");
    let (_d, mut app) = new_app();
    let (no, mut r, theirs) = opened(&mut app, &plain_look());
    drop(theirs);
    feed_to_end(&mut app, no, &mut r);
    assert_eq!(app.desk.notice, None, "a clean end says nothing");
    assert!(app.pwin.links.is_empty());
}

/// A window Georg closed: the program gets "closed" and its line ends.
#[test]
fn a_closed_window_tells_its_program() {
    let (_d, mut app) = new_app();
    let (_, _r, mut theirs) = opened(&mut app, &plain_look());
    app.pages.by_pid.remove(&PID);
    app.pwin_pages_gone();
    assert!(app.pwin.links.is_empty());
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::Closed));
}

pub(crate) fn hit_of(app: &App, no: u64, want: impl Fn(&Hit) -> bool) -> usize {
    let l = app.pwin.link(no).unwrap();
    l.win.laid.as_ref().unwrap().3.hits.iter().position(|(h, _)| want(h)).expect("the part is on screen")
}

/// A click sends what was clicked, by the layout Georg saw: a button, a row, a tab, a toggle, never a disabled
/// button; a field takes the keys while edited and sends its text as typed and on Enter; a key's name is
/// xkbcommon's own, vendor and Unicode keys too.
#[test]
fn clicks_fields_and_keys_become_the_programs_events() {
    let (_d, mut app) = new_app();
    let (no, _r, mut theirs) = opened(&mut app, &plain_look());
    let content = crate::layout::Rect { x: 0, y: 0, w: 1600, h: 1000 };
    app.pwin_lay(no, content).unwrap();
    let cases: Vec<(Box<dyn Fn(&Hit) -> bool>, Event)> = vec![
        (Box::new(|h| *h == Hit::Press("add".into())), Event::Pressed { id: "add".into() }),
        (Box::new(|h| *h == Hit::Row("notes".into(), 3)), Event::RowChosen { id: "notes".into(), row: 3 }),
        (Box::new(|h| *h == Hit::Tab("tabs".into(), 2)), Event::TabChosen { id: "tabs".into(), index: 2 }),
        (Box::new(|h| *h == Hit::Tab("side".into(), 1)), Event::TabChosen { id: "side".into(), index: 1 }),
        (Box::new(|h| matches!(h, Hit::Toggle(id, true) if id == "pinned")), Event::Toggled { id: "pinned".into(), on: true }),
    ];
    for (want, e) in cases {
        let i = hit_of(&app, no, want);
        app.pwin_act(PID, Part::Win(i));
        assert_eq!(read_prog(&mut theirs), ToProg::Event(e));
    }
    assert!(!app.pwin.links[0].win.laid.as_ref().unwrap().3.hits.iter().any(|(h, _)| *h == Hit::Press("later".into())), "a disabled button takes no click");
    let i = hit_of(&app, no, |h| *h == Hit::Field("note".into()));
    app.pwin_act(PID, Part::Win(i));
    assert!(matches!(app.pages.by_pid[&PID].edit, Some((Part::WinField, _))));
    let none = ModifiersState::default();
    app.page_key(PID, Keysym::B, &none);
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::FieldChanged { id: "note".into(), text: "B".into() }));
    app.page_key(PID, Keysym::Return, &none);
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::FieldSubmitted { id: "note".into(), text: "B".into() }));
    assert_eq!(app.pages.by_pid[&PID].edit, None);
    for (sym, name) in [(Keysym::F5, "F5"), (Keysym::a, "a"), (Keysym::Return, "Return"), (Keysym::XF86_Back, "XF86Back"), (Keysym::from(0x101f600), "U1F600")] {
        assert_eq!(crate::pwin::act::key_name(sym), name);
    }
}

/// The look's question shows as the desktop's own dialog with the program named under it; its answer goes to
/// the program and nowhere else (settingsd gets nothing); a yes right after it appeared does not count, an
/// injected Tab cannot put the pick on its yes, and a yes that is not Georg's own (a click or key of MCP or
/// ui_act) is refused with the question kept and its yes armed anew (Georg 08.12.).
#[test]
fn a_question_is_answered_to_its_program_only() {
    let (_d, mut app) = new_app();
    let mut look = progwin::sample::look("");
    assert!(remove(&mut look.root, "pixel"));
    let (no, mut r, mut theirs) = opened(&mut app, &look);
    let d = app.pages.by_pid[&PID].confirm.clone().expect("the look's question shows");
    assert_eq!(d.title, "Alle Notizen löschen?");
    assert_eq!(d.lines.last().unwrap(), "Eine Frage des Programms „Probe“.");
    app.page_dialog_close(PID, true);
    assert!(app.pages.by_pid[&PID].confirm.is_some(), "a yes too soon after the question appeared does not count");
    app.pages.real = false;
    app.input_origin = crate::input::Origin::Injected;
    app.page_dialog_key(PID, Keysym::Tab);
    assert!(!app.pages.by_pid[&PID].confirm.as_ref().unwrap().on_ok, "an injected Tab leaves the pick on Abbrechen");
    let long_ago = || crate::pacer::now().saturating_sub(crate::assist::ARM * 2);
    app.pwin.link_mut(no).unwrap().win.asked.as_mut().unwrap().1 = long_ago();
    // An injected click on its yes (MCP's or ui_act's pointer), once armed: refused, the question stays.
    (app.desk.press_origin, app.pointer_origin) = (crate::input::Origin::Injected, crate::input::Origin::Injected);
    app.page_act(PID, Part::DialogOk);
    assert!(app.pages.by_pid[&PID].confirm.is_some(), "an injected yes leaves the question");
    assert_eq!(app.desk.notice.as_ref().map(|n| n.text.as_str()), Some(crate::ki_ask::REAL_INPUT));
    theirs.set_nonblocking(true).unwrap();
    assert!(theirs.read(&mut [0u8; 1]).is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock), "the program got no answer");
    theirs.set_nonblocking(false).unwrap();
    // Georg's own yes right after it: too soon, its yes was armed anew.
    app.pages.real = true;
    app.page_dialog_close(PID, true);
    assert!(app.pages.by_pid[&PID].confirm.is_some(), "the injected yes armed it anew");
    app.pwin.link_mut(no).unwrap().win.asked.as_mut().unwrap().1 = long_ago();
    app.page_dialog_close(PID, true);
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::Answered { id: "ask".into(), ok: true }));
    assert_eq!(app.pages.by_pid[&PID].confirm, None, "answered, it stays closed");
    assert_eq!((app.pages.busy, app.pages.by_pid[&PID].msg.clone()), (0, None), "nothing went to settingsd");
    theirs.write_all(&encode(&ToDesk::Patch(Node::Confirm { id: "ask".into(), title: "Wirklich?".into(), lines: vec![], ok: "Ja".into() }))).unwrap();
    assert!(feed(&mut app, no, &mut r).0);
    assert_eq!(app.pages.by_pid[&PID].confirm.as_ref().map(|d| d.title.as_str()), Some("Wirklich?"), "a patch of the question asks again");
    // A no counts from anywhere: an injected Esc answers it.
    app.pages.real = false;
    app.page_dialog_key(PID, Keysym::Escape);
    assert_eq!(read_prog(&mut theirs), ToProg::Event(Event::Answered { id: "ask".into(), ok: false }));
}
