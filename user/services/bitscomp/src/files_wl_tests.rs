//! Wave 60: the file view's window is a program's window, not a page's: bitscomp gives its pointer and its keys
//! to the process (a real Wayland client over a socket pair against bitscomp's App), xkb turns the keys into the
//! keysyms the view works with (Explorer's F2 and Strg+A), and the pointer arrives in the window's own
//! coordinates with its buttons.

use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use smithay::input::keyboard::Keysym;
use smithay::reexports::wayland_server::Display;
use wayland_client::Connection;

use super::In;
use crate::input::InputEvent;
use crate::input::Origin::Physical;
use crate::page_app::PageState;
use crate::page_kind::PageKind;
use crate::state::App;

const KEY_LEFTCTRL: u32 = 29;
const KEY_A: u32 = 30;
const KEY_F2: u32 = 60;
const BTN_LEFT: u32 = 0x110;

/// bitscomp takes none of the file view's clicks: its keys come as F2, Control_L and a through the window's
/// keymap, the pointer at the window's own coordinates with its button.
#[test]
fn the_file_views_window_gets_its_keys_and_its_pointer() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let mut d = Display::<App>::new().unwrap();
    let mut app = App::new(d.handle(), "wl-files-input".into(), (2560, 1440));
    let me = std::process::id();
    app.pages.by_pid.insert(me, PageState::new(crate::page_kind::FILES));
    d.handle().insert_client(ours, Arc::new(crate::ClientState { pid: me as i32, ..Default::default() })).unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (sent_tx, sent_rx) = mpsc::channel::<()>();
    let client = std::thread::spawn(move || {
        let conn = Connection::from_socket(theirs).unwrap();
        let (_conn, mut q, mut wl) = crate::page_client::window_on(conn, PageKind::Files, "Datei-Explorer").unwrap();
        let mut events = Vec::new();
        let end = Instant::now() + Duration::from_secs(5);
        while !events.iter().any(|e| matches!(e, In::Size(..))) {
            assert!(Instant::now() < end, "no configure: {events:?}");
            q.roundtrip(&mut wl).unwrap();
            events.append(&mut wl.events);
        }
        // The buffer and the commit of the configure's answer reach bitscomp before it is told to send.
        q.roundtrip(&mut wl).unwrap();
        events.append(&mut wl.events);
        ready_tx.send(()).unwrap();
        sent_rx.recv().unwrap();
        while !events.iter().any(|e| matches!(e, In::Button { pressed: false, .. })) {
            assert!(Instant::now() < end, "the input did not come: {events:?} seat={} pointer={} keyboard={} xkb={} failed={:?}", wl.seat.is_some(), wl.pointer.is_some(), wl.keyboard.is_some(), wl.xkb.is_some(), wl.failed);
            q.roundtrip(&mut wl).unwrap();
            events.append(&mut wl.events);
        }
        (events, wl.mods)
    });
    let end = Instant::now() + Duration::from_secs(10);
    let mut sent = false;
    while !client.is_finished() {
        assert!(Instant::now() < end, "the client did not finish");
        d.dispatch_clients(&mut app).unwrap();
        if app.layout_dirty {
            app.apply_layout();
        }
        d.flush_clients().unwrap();
        if !sent && ready_rx.try_recv().is_ok() {
            let w = app.all_windows().into_iter().find(|w| app.page_pid(w) == Some(me)).expect("the file view's window");
            assert_eq!(app.page_kind(me), PageKind::Files);
            app.ws.focus_window(&w);
            app.apply_layout();
            let p = app.placements().into_iter().find(|p| p.win == w).unwrap();
            let c = app.content_rect(p.frame);
            assert!(app.page_hit(&w, p.frame, (c.x + 40) as f64, (c.y + 40) as f64).is_none(), "no spot of bitscomp's over the file view");
            for (code, pressed) in [(KEY_F2, true), (KEY_F2, false), (KEY_LEFTCTRL, true), (KEY_A, true), (KEY_A, false), (KEY_LEFTCTRL, false)] {
                app.handle_input_as(InputEvent::Key { code, pressed }, Physical);
            }
            let s = app.theme.scale;
            app.handle_input_as(InputEvent::Motion { x: (c.x + 40) as f64 * s, y: (c.y + 30) as f64 * s }, Physical);
            app.handle_input_as(InputEvent::Button { code: BTN_LEFT, pressed: true }, Physical);
            app.handle_input_as(InputEvent::Button { code: BTN_LEFT, pressed: false }, Physical);
            d.flush_clients().unwrap();
            sent_tx.send(()).unwrap();
            sent = true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let (events, _) = client.join().unwrap();
    let keys: Vec<Keysym> = events.iter().filter_map(|e| if let In::Key { sym, .. } = e { Some(*sym) } else { None }).collect();
    assert_eq!(keys, [Keysym::F2, Keysym::Control_L, Keysym::a], "each press, with its keysym: {events:?}");
    let at = events.iter().rev().find_map(|e| if let In::Motion(x, y) = e { Some((*x, *y)) } else { None }).expect("the pointer came");
    assert!((at.0 - 40.0).abs() < 1.5 && (at.1 - 30.0).abs() < 1.5, "in the window's own coordinates: {at:?}");
    assert!(events.iter().any(|e| matches!(e, In::Button { button: BTN_LEFT, pressed: true, .. })));
}

/// What a page's window binds, against bitscomp's App: (seat, clipboard, cursor shapes).
fn bound(kind: PageKind) -> (bool, bool, bool) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let mut d = Display::<App>::new().unwrap();
    let mut app = App::new(d.handle(), "wl-files-bound".into(), (2560, 1440));
    d.handle().insert_client(ours, Arc::new(crate::ClientState { pid: std::process::id() as i32, ..Default::default() })).unwrap();
    let client = std::thread::spawn(move || {
        let conn = Connection::from_socket(theirs).unwrap();
        let (_conn, _q, wl) = crate::page_client::window_on(conn, kind, "Seite").unwrap();
        (wl.seat.is_some(), wl.ddm.is_some(), wl.shapes.is_some())
    });
    let end = Instant::now() + Duration::from_secs(10);
    while !client.is_finished() {
        assert!(Instant::now() < end, "the client did not finish");
        d.dispatch_clients(&mut app).unwrap();
        d.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    client.join().unwrap()
}

/// Only the file view's window binds the seat, the clipboard and the cursor shapes; a page bitscomp drives itself
/// (Einstellungen, Programme) binds none of them, as before the file view shared its window code.
#[test]
fn only_the_file_view_binds_the_seat_and_the_clipboard() {
    assert_eq!(bound(PageKind::Files), (true, true, true));
    assert_eq!(bound(PageKind::Settings), (false, false, false));
    assert_eq!(bound(PageKind::Programme), (false, false, false));
}
