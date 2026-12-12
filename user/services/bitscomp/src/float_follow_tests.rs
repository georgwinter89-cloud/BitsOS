//! Wave 63 against a real Wayland client (`wl_test_client`): a floating frame takes the size its client keeps
//! (Wine ignores the size of a configure without states), cut to the work area, only once the client answered
//! bitscomp's last configure; a client that takes bitscomp's size (foot), one whose buffer has shadows around
//! its geometry (Brave), tiles and maximised floats keep their frames. A dragged edge makes the window `resizing`
//! until it is let go. The pointer goes to a client only inside its frame, or to its popups also outside it. The
//! decoration protocol answers server side to both modes.

use std::sync::{Arc, Mutex};

use smithay::desktop::PopupManager;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_toplevel_decoration_v1::Mode;

use crate::ClientState;
use crate::layout::{Place, Rect};
use crate::pointer::BTN_LEFT;
use crate::state::App;
use crate::wl_test_client::{Client, Win, run, run_as};
use crate::wm::{Action, Hit};

const RESIZING: u32 = 3;
const TILED_LEFT: u32 = 5;

/// What the client asks the server to do before it reads the state back (`ask`).
type Cmd = Arc<Mutex<String>>;

fn rect(r: Rect) -> String {
    format!("{},{} {}x{}", r.x, r.y, r.w, r.h)
}

/// Runs the command the client left, then tells the focused window's place, frame and client part, the work area,
/// and what lies under the point a `hit x y` command named (the window, one of its popups, ...). `press` and
/// `release` are the left button on the frame's bottom right corner.
fn probe(cmd: &Cmd) -> impl FnMut(&mut App) -> String + use<> {
    let cmd = cmd.clone();
    move |app: &mut App| {
        let line = std::mem::take(&mut *cmd.lock().expect("the command"));
        let w = app.ws.focused().cloned().expect("a focused window");
        let mut hit = String::new();
        match line.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["float"] => app.act_on(Some(&w), Action::Float),
            ["max"] => app.act_on(Some(&w), Action::Maximise),
            ["press"] => {
                let p = app.placements().into_iter().find(|p| p.win == w).expect("the window is placed");
                app.pointer = ((p.frame.x + p.frame.w - 1) as f64, (p.frame.y + p.frame.h - 1) as f64).into();
                app.button(BTN_LEFT, true, 0);
            }
            ["release"] => app.button(BTN_LEFT, false, 0),
            ["hit", x, y] => {
                let pos = (x.parse::<f64>().expect("x"), y.parse::<f64>().expect("y")).into();
                let own = w.surface().expect("the focused window's surface");
                let popup = |s: &_| PopupManager::popups_for_surface(&own).any(|(p, _)| p.wl_surface() == s);
                hit = match app.hit(pos) {
                    Hit::Surface(s, _) if s == own => "window".into(),
                    Hit::Surface(s, _) if popup(&s) => "popup".into(),
                    Hit::Surface(..) => "other surface".into(),
                    Hit::Deco(..) => "frame".into(),
                    _ => "nothing".into(),
                };
            }
            [] => {}
            other => panic!("unknown command {other:?}"),
        }
        if app.layout_dirty {
            app.apply_layout();
        }
        let p = app.placements().into_iter().find(|p| p.win == w).expect("the window is placed");
        let place = if matches!(p.place, Place::Floating { .. }) { "float" } else { "tile" };
        format!("{place} frame={} content={} area={} hit={hit}", rect(p.frame), rect(app.content_rect(p.frame)), rect(app.area()))
    }
}

fn ask(c: &mut Client, cmd: &Cmd, line: &str) -> String {
    *cmd.lock().expect("the command") = line.into();
    c.ask()
}

/// The value of `key=` in a probe answer, as (x, y, w, h).
fn field(s: &str, key: &str) -> (i32, i32, i32, i32) {
    let i = s.find(&format!("{key}=")).unwrap_or_else(|| panic!("{key} in {s}")) + key.len() + 1;
    let mut it = s[i..].split([',', ' ', 'x']).take(4).map(|v| v.parse::<i32>().unwrap_or_else(|_| panic!("{key} in {s}")));
    let mut n = || it.next().expect("four numbers");
    (n(), n(), n(), n())
}

/// A mapped tile (tag 0), every configure acknowledged.
fn tile(c: &mut Client) -> Win {
    let w = c.window(0, None);
    c.rt().expect("initial commit");
    c.map(&w);
    c.rt().expect("mapped");
    c.ack_last(&w);
    c.rt().expect("acked");
    w
}

/// The tile floated (bitscomp's 3/5 of the work area); the float's configure arrived, not yet acknowledged.
fn floated(c: &mut Client, cmd: &Cmd) -> (Win, String) {
    let w = tile(c);
    let s = ask(c, cmd, "float");
    c.rt().expect("the float's configure");
    (w, s)
}

fn last_size(c: &Client) -> (i32, i32, Vec<u32>) {
    let (_, w, h, st) = c.seen.sizes.iter().rev().find(|(t, ..)| *t == 0).expect("a configure").clone();
    (w, h, st)
}

fn with<R: Send + 'static>(f: impl FnOnce(&mut Client, &Cmd) -> R + Send + 'static) -> R {
    let cmd: Cmd = Arc::default();
    let c2 = cmd.clone();
    run_as(ClientState::default(), |_| {}, probe(&cmd), move |c| f(c, &c2))
}

/// Wine's way: it acks the float's configure without states and keeps its own size; the frame takes that size.
#[test]
fn a_float_takes_the_size_its_client_keeps() {
    let (before, cfg, after) = with(|c, cmd| {
        let (w, before) = floated(c, cmd);
        let cfg = last_size(c);
        c.ack(&w);
        c.commit_buffer(&w, (1000, 600), Some((0, 0, 1000, 600)));
        (before, cfg, ask(c, cmd, ""))
    });
    assert!(before.starts_with("float "), "{before}");
    let content = field(&before, "content");
    assert_eq!((cfg.0, cfg.1), (content.2, content.3), "the float's configure carries its 3/5 size");
    assert!(!cfg.2.contains(&TILED_LEFT) && !cfg.2.contains(&RESIZING), "a float's configure has no tiled state: {:?}", cfg.2);
    let (fx, fy, fw, fh) = field(&after, "frame");
    let (ax, ay, aw, ah) = field(&after, "area");
    assert_eq!((field(&after, "content").2, field(&after, "content").3), (1000, 600), "the client part is the client's own size: {after}");
    assert!(fx >= ax && fy >= ay && fx + fw <= ax + aw && fy + fh <= ay + ah, "inside the work area: {after}");
}

/// foot's way: it takes the configured size; the frame stays where bitscomp put it.
#[test]
fn a_client_that_takes_the_size_keeps_the_float_frame() {
    let (before, after) = with(|c, cmd| {
        let (w, before) = floated(c, cmd);
        let (cw, ch, _) = last_size(c);
        c.ack(&w);
        c.commit_buffer(&w, (cw, ch), Some((0, 0, cw, ch)));
        (before, ask(c, cmd, ""))
    });
    assert_eq!(field(&before, "frame"), field(&after, "frame"), "{before} / {after}");
}

/// Brave's way: shadows around its geometry in a larger buffer; the frame follows the geometry, not the buffer, and
/// the shadows outside the frame take no pointer.
#[test]
fn a_buffer_with_shadows_keeps_the_frame_and_its_shadows_take_no_pointer() {
    let (before, after, shadow, inside) = with(|c, cmd| {
        let (w, before) = floated(c, cmd);
        let (cw, ch, _) = last_size(c);
        c.ack(&w);
        c.commit_buffer(&w, (cw + 80, ch + 80), Some((40, 40, cw, ch)));
        let after = ask(c, cmd, "");
        let (x, y, cw, ch) = field(&after, "content");
        // In the buffer's shadow, past the border and the resize margin.
        let shadow = ask(c, cmd, &format!("hit {} {}", x + cw + 30, y + ch / 2));
        let inside = ask(c, cmd, &format!("hit {} {}", x + cw / 2, y + ch / 2));
        (before, after, shadow, inside)
    });
    assert_eq!(field(&before, "frame"), field(&after, "frame"), "{before} / {after}");
    assert!(shadow.ends_with("hit=nothing"), "past the frame the shadow takes no pointer: {shadow}");
    assert!(inside.ends_with("hit=window"), "inside the frame the client does: {inside}");
}

/// A client larger than the work area gets a frame of the work area's size inside it; its buffer past the frame
/// takes no pointer (and is not drawn: `render_clipped`).
#[test]
fn a_client_larger_than_the_work_area_is_cut_to_it() {
    let (after, past) = with(|c, cmd| {
        let (w, _) = floated(c, cmd);
        c.ack(&w);
        c.commit_buffer(&w, (5000, 3000), Some((0, 0, 5000, 3000)));
        let after = ask(c, cmd, "");
        let (x, y, cw, ch) = field(&after, "content");
        let past = ask(c, cmd, &format!("hit {} {}", x + cw / 2, y + ch + 40));
        (after, past)
    });
    assert_eq!(field(&after, "frame"), field(&after, "area"), "{after}");
    assert!(!past.ends_with("hit=window"), "the buffer below the frame takes no pointer: {past}");
}

/// A size committed before the client acknowledged bitscomp's last configure is one on the way: no change.
#[test]
fn a_float_waits_for_the_answer_to_its_last_configure() {
    let (before, after) = with(|c, cmd| {
        let (w, before) = floated(c, cmd);
        c.commit_buffer(&w, (1000, 600), Some((0, 0, 1000, 600)));
        (before, ask(c, cmd, ""))
    });
    assert_eq!(field(&before, "frame"), field(&after, "frame"), "{before} / {after}");
}

/// Tiles and maximised floats keep their frames whatever the client commits; a tile is told it is tiled.
#[test]
fn tiles_and_maximised_floats_keep_their_frames() {
    let (tile_before, tile_states, tile_after, max_before, max_after) = with(|c, cmd| {
        let w = tile(c);
        let tile_before = ask(c, cmd, "");
        let tile_states = last_size(c).2;
        c.commit_buffer(&w, (1000, 600), Some((0, 0, 1000, 600)));
        let tile_after = ask(c, cmd, "");
        let max_before = ask(c, cmd, "max");
        c.rt().expect("the maximised configure");
        c.ack(&w);
        c.commit_buffer(&w, (1000, 600), Some((0, 0, 1000, 600)));
        (tile_before, tile_states, tile_after, max_before, ask(c, cmd, ""))
    });
    assert!(tile_before.starts_with("tile ") && tile_states.contains(&TILED_LEFT), "{tile_before} {tile_states:?}");
    assert_eq!(field(&tile_before, "frame"), field(&tile_after, "frame"), "{tile_before} / {tile_after}");
    assert!(max_before.starts_with("float "), "{max_before}");
    assert_eq!(field(&max_before, "frame"), field(&max_after, "frame"), "{max_before} / {max_after}");
}

/// While an edge of a floating window is dragged, its configures say `resizing` (Wine takes their size then); let
/// go, the window is told it no longer is.
#[test]
fn a_dragged_edge_makes_the_window_resizing_until_it_is_let_go() {
    let (before, during, after) = with(|c, cmd| {
        let (w, _) = floated(c, cmd);
        let before = last_size(c).2;
        c.ack_last(&w);
        ask(c, cmd, "press");
        c.rt().expect("the resizing configure");
        let during = last_size(c).2;
        c.ack_last(&w);
        ask(c, cmd, "release");
        c.rt().expect("the configure after the drag");
        (before, during, last_size(c).2)
    });
    assert!(!before.contains(&RESIZING), "{before:?}");
    assert!(during.contains(&RESIZING), "{during:?}");
    assert!(!after.contains(&RESIZING), "{after:?}");
}

/// A menu that hangs out of the frame takes the pointer there; the client's buffer past the frame beside it (its
/// shadow) does not.
#[test]
fn a_popup_out_of_the_frame_takes_the_pointer_and_the_buffer_past_the_frame_does_not() {
    let (after, on_popup, on_shadow) = with(|c, cmd| {
        let (w, _) = floated(c, cmd);
        let (cw, ch, _) = last_size(c);
        c.ack(&w);
        c.commit_buffer(&w, (cw + 80, ch + 80), Some((40, 40, cw, ch)));
        let menu = c.popup_right_of(1, &w, (cw, ch / 4), (200, 200));
        c.rt().expect("the popup's configure");
        c.ack(&menu);
        c.commit_buffer(&menu, (200, 200), None);
        let after = ask(c, cmd, "");
        let (x, y, cw, ch) = field(&after, "content");
        // Past the frame's border and resize margin: in the popup, and below it in the shadow.
        let on_popup = ask(c, cmd, &format!("hit {} {}", x + cw + 150, y + ch / 4));
        let on_shadow = ask(c, cmd, &format!("hit {} {}", x + cw + 30, y + ch - 10));
        (after, on_popup, on_shadow)
    });
    assert!(on_popup.ends_with("hit=popup"), "the popup outside the frame takes the pointer: {after} / {on_popup}");
    assert!(on_shadow.ends_with("hit=nothing"), "the buffer past the frame does not: {after} / {on_shadow}");
}

/// xdg-decoration: bitscomp draws every frame (§8a.2); a client asking for either mode is told server side (2).
#[test]
fn the_decoration_is_server_side_whatever_the_client_asks() {
    let modes = run(|c| {
        let a = c.window(0, None);
        let _da = c.decoration(&a, Mode::ServerSide);
        let b = c.window(1, None);
        let _db = c.decoration(&b, Mode::ClientSide);
        c.rt().expect("the decorations' configures");
        c.seen.modes.clone()
    });
    assert!(modes.contains(&(0, 2)) && modes.contains(&(1, 2)) && !modes.iter().any(|(_, m)| *m != 2), "{modes:?}");
}
