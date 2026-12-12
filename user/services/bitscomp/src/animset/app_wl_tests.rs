//! The window hooks against a real Wayland client (`wl_test_client`), with a set that has every event: a window
//! under its open event is held out of the frame and drawn by the set, and stays placed, focused and the keyboard's
//! (spec §3, input first: the runner changes no layout and no focus); the focus play ends when no window has the
//! focus; a window never shown plays no close; a window shown under fullscreen or not on the shown workspace plays no
//! open, then or later.

use std::rc::Rc;

use super::*;
use crate::animset::test_set;
use crate::wl_test_client::{Client, run_as};

fn mapped(c: &mut Client) {
    let w = c.window(0, None);
    c.rt().expect("initial commit");
    c.map(&w);
    c.rt().expect("mapped");
    c.ack_last(&w);
    c.rt().expect("acked");
}

/// `p` again, with `f` done to it.
fn with(p: &Placement<Window>, f: impl FnOnce(&mut Placement<Window>)) -> Placement<Window> {
    let mut q = Placement {
        win: p.win.clone(),
        frame: p.frame,
        visible: p.visible,
        focused: p.focused,
        place: p.place,
        maximised: p.maximised,
        fullscreen: p.fullscreen,
    };
    f(&mut q);
    q
}

fn keys_on(app: &App, w: &Window) -> bool {
    let kb = app.seat.get_keyboard().and_then(|k| k.current_focus());
    kb.is_some() && kb == w.surface()
}

/// What the hooks did, as `key=value` words (the client thread asks, the server answers).
fn probe(app: &mut App) -> String {
    let placements = app.drawn_placements();
    let i = placements.iter().position(|p| p.visible).expect("the window is placed");
    let (w, frame, focused) = (placements[i].win.clone(), placements[i].frame, placements[i].focused);
    let id = crate::ctl::win_id(&w);
    let keys_before = keys_on(app, &w);
    let looks = windows(app, &placements);
    let mut out = Vec::new();
    let open = looks.open[i].as_ref();
    let px = arr(crate::header::px_rect(frame, app.theme.scale));
    out.push(format!("open_held={}", open.is_some_and(|e| holds(e) && set_tex(e) == Tex::Hidden(px))));
    out.push(format!("focus_play={}", looks.focus.as_ref().is_some_and(|(at, _)| *at == i)));
    let after = app.drawn_placements();
    let same = after.iter().any(|p| p.win == w && p.frame == frame && p.focused == focused && p.visible);
    out.push(format!("placed_as_before={same} focused={focused} keys={}", keys_before && keys_on(app, &w)));
    out.push(format!("ws_focus={}", app.ws.focused() == Some(&w)));
    // No window has the focus any more: the focus play ends.
    let unfocused = [with(&placements[i], |p| p.focused = false)];
    windows(app, &unfocused);
    out.push(format!("focus_after={}", app.sets.playing(Event::Focus).len()));
    // A window not shown in the last frame plays no close.
    app.sets.end(Owner::Window(id));
    app.sets.seen.rects.clear();
    app.anim_closed(&w, false);
    out.push(format!("close_unseen={}", app.sets.playing(Event::WindowClose).len()));
    // Placed under fullscreen, or not on the shown workspace: no open, and none later either.
    app.sets.seen.opening.insert(id);
    windows(app, &[with(&placements[i], |p| p.fullscreen = true)]);
    out.push(format!("fullscreen_open={} kept={}", app.sets.playing(Event::WindowOpen).len(), app.sets.seen.opening.len()));
    app.sets.seen.opening.insert(id);
    windows(app, &[]);
    windows(app, &placements);
    out.push(format!("parked_open={} kept={}", app.sets.playing(Event::WindowOpen).len(), app.sets.seen.opening.len()));
    out.join(" ")
}

fn set_tex(e: &FxElement) -> Tex {
    match &e.kind {
        Kind::Set(d) => d.tex[0],
        _ => Tex::None,
    }
}

/// Spec §3 input first: red if a window's open animation delays its placement, its focus or its keys.
#[test]
fn a_window_under_its_open_event_stays_placed_focused_and_gets_the_keys() {
    let setup = |app: &mut App| {
        let set: Rc<Set> = test_set::set("probe", 9, 400);
        app.settings.set(KEY, "probe");
        app.anim_apply();
        app.sets.set_entries(vec![test_set::entry(&set, true)], crate::pacer::now());
    };
    let got = run_as(crate::ClientState::default(), setup, probe, |c| {
        mapped(c);
        c.ask()
    });
    let want = [
        "open_held=true",
        "focus_play=true",
        "placed_as_before=true focused=true keys=true",
        "ws_focus=true",
        "focus_after=0",
        "close_unseen=0",
        "fullscreen_open=0 kept=0",
        "parked_open=0 kept=0",
    ];
    assert_eq!(got, want.join(" "));
}
