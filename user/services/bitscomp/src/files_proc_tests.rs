//! Wave 60: the file view's process as it runs, against bitscomp's App in this test program: its window on a
//! Wayland connection, its link to bitscomp, the engine's threads reading a real folder (as this user), the look
//! it sends, a key it gets through Wayland, and its end when its window is closed. Nothing of it runs on
//! bitscomp's side but the drawing's input (the look) and the window. Wave 61: the BitsOS look's process the same
//! way, with its two panes.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::Display;
use wayland_client::Connection;

use crate::files_look::Content;
use crate::input::InputEvent;
use crate::input::Origin::Physical;
use crate::page_app::PageState;
use crate::files_model::View;
use crate::room::RoomKind;
use crate::state::App;

const KEY_DOWN: u32 = 108;
const KEY_ENTER: u32 = 28;
const KEY_TAB: u32 = 15;
const KEY_F3: u32 = 61;

/// A new folder of this test program's own under the build folder.
pub(crate) fn folder(name: &str) -> PathBuf {
    let target = option_env!("CARGO_TARGET_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"), PathBuf::from);
    let dir = target.join("files-tests").join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// bitscomp's App with one file view's process on its two links (Wayland and bitscomp's own), in `look`'s room.
/// Wave 62's end-to-end test of the portal (portal_e2e_tests.rs) runs its dialog on it too.
pub(crate) struct Rig {
    pub(crate) d: Display<App>,
    pub(crate) ev: EventLoop<'static, App>,
    pub(crate) app: App,
    pub(crate) me: u32,
    pub(crate) view: JoinHandle<Result<(), String>>,
    pub(crate) end: Instant,
}

impl Rig {
    fn start(look: RoomKind, start: String, home: &Path) -> Rig {
        Rig::start_as(look, start, home, false)
    }

    /// The process as a file dialog's (wave 62): it waits for its request.
    pub(crate) fn start_as(look: RoomKind, start: String, home: &Path, dialog: bool) -> Rig {
        let (wl_ours, wl_theirs) = UnixStream::pair().unwrap();
        let (desk_ours, desk_theirs) = UnixStream::pair().unwrap();
        let d = Display::<App>::new().unwrap();
        let ev: EventLoop<App> = EventLoop::try_new().unwrap();
        let mut app = App::new(d.handle(), "wl-files-proc".into(), (2560, 1440));
        let me = std::process::id();
        app.pages.by_pid.insert(me, PageState::new(crate::page_kind::FILES));
        d.handle().insert_client(wl_ours, Arc::new(crate::ClientState { pid: me as i32, ..Default::default() })).unwrap();
        app.files_accept(&ev.handle(), desk_ours);
        let home = home.to_path_buf();
        let view = std::thread::spawn(move || {
            crate::files_proc::serve_on(look, &start, home, desk_theirs, Connection::from_socket(wl_theirs).unwrap(), dialog)
        });
        Rig { d, ev, app, me, view, end: Instant::now() + Duration::from_secs(20) }
    }

    pub(crate) fn turn(&mut self) {
        self.d.dispatch_clients(&mut self.app).unwrap();
        if self.app.layout_dirty {
            self.app.apply_layout();
        }
        self.d.flush_clients().unwrap();
        self.ev.dispatch(Some(Duration::from_millis(2)), &mut self.app).unwrap();
    }

    /// Turns until `ok` holds of what `seen` reads; `what` says what did not come.
    pub(crate) fn until<T: std::fmt::Debug>(&mut self, what: &str, seen: impl Fn(&App, u32) -> T, ok: impl Fn(&T) -> bool) {
        loop {
            let s = seen(&self.app, self.me);
            if ok(&s) {
                return;
            }
            assert!(Instant::now() < self.end && !self.view.is_finished(), "{what} did not come: {s:?}");
            self.turn();
        }
    }

    /// The view's window gets the keyboard, and a beat for its own commit.
    pub(crate) fn focus(&mut self) -> crate::win::Window {
        let me = self.me;
        let w = self.app.all_windows().into_iter().find(|w| self.app.page_pid(w) == Some(me)).expect("its window");
        assert_eq!(crate::ctl::names(&w).0, crate::page_kind::FILES_ID);
        self.app.ws.focus_window(&w);
        self.app.apply_layout();
        for _ in 0..50 {
            self.turn();
        }
        w
    }

    /// A key pressed and let go through Wayland.
    pub(crate) fn key(&mut self, code: u32) {
        self.app.handle_input_as(InputEvent::Key { code, pressed: true }, Physical);
        self.app.handle_input_as(InputEvent::Key { code, pressed: false }, Physical);
    }

    /// Its window closes: the process ends with it.
    fn close(mut self, w: &crate::win::Window) {
        crate::xwm::close(w);
        while !self.view.is_finished() {
            assert!(Instant::now() < self.end, "the view did not end with its window");
            self.turn();
        }
        assert_eq!(self.view.join().unwrap(), Ok(()));
    }
}

/// The file view's own loop on its two links: it maps its window, reads a real folder through the engine's
/// thread, sends the look (both case forms of a name, the folder first), takes Pfeil runter through Wayland and
/// ends with its window.
#[test]
fn the_file_view_runs_in_its_own_process_and_shows_a_real_folder() {
    let dir = folder("proc");
    for n in ["Hafen.JPG", "Hafen.jpg", "notiz.txt"] {
        std::fs::write(dir.join(n), b"x").unwrap();
    }
    std::fs::create_dir(dir.join("Urlaub")).unwrap();
    let mut r = Rig::start(RoomKind::Windows, dir.display().to_string(), &dir);
    let names = |app: &App, me: u32| match app.files.conns.get(&me).and_then(|c| c.look.as_ref()).map(|l| l.content.clone()) {
        Some(Content::Items(it)) => it.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    r.until("the folder's look", names, |n| n.len() >= 4);
    assert_eq!(names(&r.app, r.me), ["Urlaub", "Hafen.JPG", "Hafen.jpg", "notiz.txt"], "the folder first, both names in their case");
    let w = r.focus();
    r.key(KEY_DOWN);
    let selected = |app: &App, me: u32| app.files.conns.get(&me).and_then(|c| c.look.as_ref()).map(|l| l.status.selection.clone()).unwrap_or_default();
    r.until("the key's selection", selected, |s| !s.is_empty());
    assert_eq!(selected(&r.app, r.me), "1 Element ausgewählt");
    r.close(&w);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Georg 28.11.: Enter in the desktop's address bar with a place while the file view is the window shown moves
/// that view there (its own process lists the new folder) and starts no program; a text that names no place keeps
/// the folder and the view says why. Where no file view is shown, nothing is sent and a new view would start.
#[test]
fn the_desktops_address_bar_moves_the_file_view_shown() {
    let dir = folder("go");
    for (sub, file) in [("Eins", "a.txt"), ("Zwei", "b.txt")] {
        std::fs::create_dir(dir.join(sub)).unwrap();
        std::fs::write(dir.join(sub).join(file), b"x").unwrap();
    }
    let mut r = Rig::start(RoomKind::Windows, dir.join("Eins").display().to_string(), &dir);
    let names = |app: &App, me: u32| match app.files.conns.get(&me).and_then(|c| c.look.as_ref()).map(|l| l.content.clone()) {
        Some(Content::Items(it)) => it.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    r.until("the first folder", names, |n| n == &["a.txt"]);
    let _w = r.focus();
    assert!(!r.app.files_go(&dir.join("Zwei").display().to_string(), Some(99)), "no window shown in that tile: a new view would start");
    r.app.open_address(&dir.join("Zwei").display().to_string(), crate::address::Where::Tab, None);
    r.until("the shown view in the other folder", names, |n| n == &["b.txt"]);
    assert!(r.app.pending_open.is_empty(), "no program was started");
    let note = |app: &App, me: u32| app.files.conns.get(&me).and_then(|c| c.look.as_ref()).and_then(|l| l.note.clone());
    r.app.open_address("Q:\\Nirgends", crate::address::Where::Tab, None);
    r.until("the view's line why", note, |n| n.as_deref().is_some_and(|n| n.contains("Nirgends")));
    assert_eq!(names(&r.app, r.me), ["b.txt"], "the folder stays");
    assert!(r.app.pending_open.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Wave 63: a JPEG in the BitsOS look's Symbole: the view's process decodes its thumbnail on an engine thread, sends
/// its pixels once and names it in the look; bitscomp keeps them for drawing; a file that is no JPEG inside keeps
/// its icon
#[test]
fn a_jpegs_thumbnail_is_decoded_in_the_process_and_reaches_bitscomp() {
    let dir = folder("thumbs");
    std::fs::write(dir.join("Hafen.jpg"), crate::files_thumbs::tests::jpeg()).unwrap();
    std::fs::write(dir.join("kaputt.jpg"), b"kein Bild").unwrap();
    let mut r = Rig::start(RoomKind::BitsOs, dir.display().to_string(), &dir);
    let thumbs = |app: &App, me: u32| match app.files.conns.get(&me).and_then(|c| c.bits.as_ref()) {
        Some(l) => l.panes[0].items.items.iter().map(|i| (i.name.clone(), i.thumb)).collect::<Vec<_>>(),
        None => Vec::new(),
    };
    r.until("the thumbnail named in the look", thumbs, |t| t.iter().any(|(n, id)| n == "Hafen.jpg" && id.is_some()));
    let t = thumbs(&r.app, r.me);
    let id = t.iter().find(|(n, _)| n == "Hafen.jpg").and_then(|(_, id)| *id).unwrap();
    let px = r.app.files_pics(r.me);
    let img = px.get(&id).expect("bitscomp holds its pixels");
    assert_eq!((img.w, img.h), (61, 43), "a small picture at its own size");
    assert_eq!(px.len(), 1, "only the pixels the look names");
    assert!(t.iter().any(|(n, id)| n == "kaputt.jpg" && id.is_none()), "no JPEG inside: its icon");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Each pane's names as the BitsOS look shows them, and which pane is the active one.
fn panes(app: &App, me: u32) -> (Vec<Vec<String>>, usize) {
    match app.files.conns.get(&me).and_then(|c| c.bits.as_ref()) {
        Some(l) => (l.panes.iter().map(|p| p.items.items.iter().map(|i| i.name.clone()).collect()).collect(), l.active),
        None => (Vec::new(), 0),
    }
}

/// Wave 61: the BitsOS look's process (files_bits_proc) as it runs. Its look comes as the wire's BitsOS frame; F3
/// through Wayland splits the view and the second pane's listing reaches that pane (its token); Pfeil runter and
/// Enter take the active pane into a subfolder while the other keeps its folder; Tab swaps them; a file made in
/// the parked pane's folder reaches it through that pane's own watch (the poll's fifth fd).
#[test]
fn the_bitsos_look_runs_its_two_panes_in_the_process() {
    let dir = folder("bits-proc");
    std::fs::write(dir.join("a.txt"), b"x").unwrap();
    std::fs::create_dir(dir.join("Unter")).unwrap();
    std::fs::write(dir.join("Unter").join("drin.txt"), b"x").unwrap();
    let mut r = Rig::start(RoomKind::BitsOs, dir.display().to_string(), &dir);
    let top = vec!["Unter".to_string(), "a.txt".to_string()];
    r.until("the BitsOS look's folder", panes, |(p, _)| p.len() == 1 && p[0] == top);
    assert!(r.app.files.conns.get(&r.me).is_some_and(|c| c.look.is_none()), "only the BitsOS look's frames");
    let w = r.focus();
    r.key(KEY_F3);
    r.until("the split view's second pane", panes, |(p, a)| p.len() == 2 && p[1] == top && *a == 0);
    r.key(KEY_DOWN);
    r.key(KEY_ENTER);
    let inner = vec!["drin.txt".to_string()];
    r.until("the active pane's subfolder", panes, |(p, a)| p.len() == 2 && p[0] == inner && *a == 0);
    assert_eq!(panes(&r.app, r.me).0[1], top, "the other pane keeps its folder");
    r.key(KEY_TAB);
    r.until("the swap", panes, |(_, a)| *a == 1);
    std::fs::write(dir.join("Unter").join("neu.txt"), b"x").unwrap();
    let both = vec!["drin.txt".to_string(), "neu.txt".to_string()];
    r.until("the parked pane's new file", panes, |(p, a)| p.len() == 2 && p[0] == both && *a == 1);
    assert_eq!(panes(&r.app, r.me).0[1], top, "the active pane did not change");
    r.close(&w);
    let _ = std::fs::remove_dir_all(&dir);
}

/// FW's second look: a held Enter or Space that answered the copy window's question (or "Endgültig löschen?")
/// arms no repeat, so none reaches the view behind it or the next conflict; the next press after the answer
/// repeats as before.
#[test]
fn a_press_that_answers_a_question_does_not_repeat() {
    use crate::files_test_fix as fix;
    use smithay::input::keyboard::Keysym as K;
    let mut v = fix::in_bilder();
    let id = fix::asking(&mut v);
    let now = Instant::now();
    let press = |v: &mut View, sym: K, held: bool| crate::files_proc::pressed(v, (sym, "", Default::default(), Duration::ZERO), held, 600, now);
    assert!(v.asks());
    let (repeat, c) = press(&mut v, K::Return, true);
    assert!(repeat.is_none(), "the press on the question arms nothing");
    assert_eq!(c, vec![crate::files_model::Cmd::Answer(id, bitsfiles::Choice::Replace, false)]);
    // The engine takes the answer: the question goes; the view behind would open the selection on an Enter.
    v.job_state(id, bitsfiles::Progress::default(), None);
    assert!(!v.asks());
    assert_eq!(press(&mut v, K::Down, true).0, Some((now + Duration::from_millis(600), Duration::ZERO)), "a new press repeats");
    assert!(press(&mut v, K::Down, false).0.is_none(), "a key that does not repeat");
}

/// Wave 62: a file dialog's process as it runs: the request comes over its link, the window takes the program's
/// title, the view lists the request's folder above the foot, Enter in the name field (the suggested name)
/// answers through the link with the path, the process ends with its answer and keeps the folder for the
/// program. Esc in another dialog answers the cancel.
#[test]
fn a_file_dialog_runs_in_its_own_process_and_answers_over_its_link() {
    use crate::files_dialog::Method;
    use crate::files_dialog_desk::Running;
    const KEY_ESC: u32 = 1;
    let dir = folder("dialog");
    std::fs::write(dir.join("alt.txt"), b"x").unwrap();
    let journal = crate::report::tests::capture();
    for (key, want) in [(KEY_ENTER, Some(dir.join("neu.txt"))), (KEY_ESC, None)] {
        let mut r = Rig::start_as(RoomKind::Windows, String::new(), &dir, true);
        r.until("its window", |app, me| app.all_windows().iter().any(|w| app.page_pid(w) == Some(me)), |b| *b);
        let w = r.focus();
        let mut req = crate::files_dialog_test_fix::req(Method::SaveFile, &dir.display().to_string());
        req.id = 9;
        req.opts.current_name = Some("neu.txt".into());
        req.title = "Speichern unter".into();
        let me = r.me;
        r.app.files.dialogs.push(Running { id: 9, pid: me, req: req.clone(), parent: w.clone(), room: r.app.desk.active, placed: true });
        r.app.files_send(me, &crate::files_wire::ToView::Dialog(Box::new(req)));
        let names = |app: &App, me: u32| match app.files.conns.get(&me).and_then(|c| c.look.as_ref()).map(|l| l.content.clone()) {
            Some(Content::Items(it)) => it.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        r.until("the request's folder", names, |n| n == &["alt.txt".to_string()]);
        r.until("the dialog's foot", |app, me| app.files_dialog_look(me).map(|d| d.name.1.text.clone()), |t| t.as_deref() == Some("neu.txt"));
        // The title comes over the Wayland link, the foot over bitscomp's own: either may be read first.
        r.until("the program's title, no tail of the file view", |_, _| crate::ctl::names(&w).1, |t| t == "Speichern unter");
        r.key(key);
        while !r.view.is_finished() {
            assert!(Instant::now() < r.end, "the dialog did not end with its answer");
            r.turn();
        }
        for _ in 0..20 {
            r.turn();
        }
        assert_eq!(r.view.join().unwrap(), Ok(()));
        // The answer reached the portal link (which has no portald here: it says the request is gone), and no
        // dialog ended without the person's answer.
        assert!(r.app.files.dialogs.is_empty(), "answered");
        let lines = crate::report::tests::lines(&journal);
        assert!(lines.iter().filter(|l| l.contains("dialog.answer_gone") && l.contains("id=9")).count() == if want.is_some() { 1 } else { 2 }, "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("files.dialog_ended")), "{lines:?}");
        let kept = crate::files_dialog_last::read(&dir, "org.example.Brief");
        match want {
            Some(p) => {
                assert_eq!(kept, Ok(Some(dir.clone())), "a choice keeps the folder for the program");
                assert_eq!(p.parent(), Some(dir.as_path()));
            }
            None => assert_eq!(kept, Ok(Some(dir.clone())), "Esc (the cancel) changed nothing of it"),
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
