//! W53 (Wine's save dialog): bitscomp's xdg configure bookkeeping against a real Wayland client
//! (`wl_test_client`). Every acknowledgement xdg-shell allows is accepted, the ones it forbids end the client with
//! xdg_wm_base `invalid_surface_state`, and a window unmapped by a commit without a buffer gets its configure for
//! the client's next initial commit, not at the unmap (xdg_surface: "a newly-unmapped surface"). A new window
//! gets one configure for its initial commit, already with its place: Wine 11 acknowledged an empty first one after
//! the tile's second one and was ended for that, rightly. The keys (wl_keyboard enter) reach a window only once it
//! showed its first frame: Wine 11 made no window the foreground one whose enter came at its initial commit.

use crate::ClientState;
use crate::layout::Place;
use crate::state::App;
use crate::wl_test_client::{Client, Win, run, run_as};

/// A mapped window (tag 0) whose configures are all acknowledged.
fn mapped(c: &mut Client) -> Win {
    let w = c.window(0, None);
    c.rt().expect("initial commit");
    c.map(&w);
    c.rt().expect("mapped");
    c.ack_last(&w);
    c.rt().expect("acked");
    let n = c.count(0);
    w.surface.commit();
    c.rt().expect("a commit");
    assert_eq!(c.count(0), n, "no configure answers a commit that changes nothing");
    w
}

/// A window unmapped by a commit without a buffer gets no configure at the unmap and one at its next initial commit.
#[test]
fn an_unmapped_window_is_configured_at_its_next_initial_commit_not_at_the_unmap() {
    let r = run(|c| {
        let w = mapped(c);
        let n = c.count(0);
        w.surface.attach(None, 0, 0);
        w.surface.commit();
        c.rt()?;
        let at_unmap = c.count(0) - n;
        w.surface.commit();
        c.rt()?;
        let at_initial = c.count(0) - n - at_unmap;
        c.map(&w);
        c.rt()?;
        Ok::<_, String>((at_unmap, at_initial))
    });
    assert_eq!(r, Ok((0, 1)), "nothing at the unmapping commit, one configure for the initial commit after it");
}

/// A toplevel role made again on the surface of a destroyed one is configured and its acknowledgements accepted.
#[test]
fn a_role_made_again_on_the_same_surface_is_configured_and_its_acks_accepted() {
    let r = run(|c| {
        let w = mapped(c);
        let (surface, xdg, top) = (w.surface, w.xdg, w.top.expect("a toplevel"));
        top.destroy();
        xdg.destroy();
        surface.attach(None, 0, 0);
        surface.commit();
        c.rt()?;
        let xdg = c.xdg_on(&surface, 1);
        let top = xdg.get_toplevel(&c.qh, 1);
        surface.commit();
        c.rt()?;
        let w = Win { surface, xdg, top: Some(top), popup: None, tag: 1 };
        c.map(&w);
        c.rt()
    });
    assert_eq!(r, Ok(()));
}

/// A dialog with a parent opens and closes, and the parent's client stays connected through it.
#[test]
fn a_dialog_with_a_parent_opens_and_closes_and_the_parent_stays_connected() {
    let r = run(|c| {
        let parent = mapped(c);
        let dialog = c.window(1, Some(&parent));
        c.rt()?;
        c.map(&dialog);
        c.rt()?;
        c.ack_last(&parent);
        c.rt()?;
        c.close(dialog);
        c.rt()?;
        c.ack_last(&parent);
        c.rt()
    });
    assert_eq!(r, Ok(()));
}

/// A popup closed and then a dialog opened by the same client keep that client connected.
#[test]
fn a_popup_closed_then_a_dialog_opened_keeps_the_client_connected() {
    let r = run(|c| {
        let parent = mapped(c);
        let menu = c.popup(2, &parent);
        c.rt()?;
        c.map(&menu);
        c.rt()?;
        c.close(menu);
        c.rt()?;
        let dialog = c.window(1, Some(&parent));
        c.rt()?;
        c.map(&dialog);
        c.rt()?;
        c.ack_last(&parent);
        c.rt()
    });
    assert_eq!(r, Ok(()));
}

/// Two configures the client has not acknowledged yet (each unmaximize request of a window that is not maximised
/// is answered with one: `answer`), their serials in order.
fn two_pending(c: &mut Client, w: &Win) -> (u32, u32) {
    let n = c.count(0);
    let top = w.top.as_ref().expect("a toplevel");
    top.unset_maximized();
    c.rt().expect("first");
    top.unset_maximized();
    c.rt().expect("second");
    assert_eq!(c.count(0), n + 2, "one configure per request");
    let s: Vec<u32> = c.seen.configures.iter().filter(|(t, _)| *t == 0).map(|(_, s)| *s).collect();
    (s[s.len() - 2], s[s.len() - 1])
}

/// An older configure still pending may be acknowledged after a newer one was sent, and then the newer one.
#[test]
fn an_older_pending_serial_may_be_acknowledged_after_a_newer_configure() {
    let r = run(|c| {
        let w = mapped(c);
        let (older, newer) = two_pending(c, &w);
        w.xdg.ack_configure(older);
        w.surface.commit();
        c.rt()?;
        w.xdg.ack_configure(newer);
        w.surface.commit();
        c.rt()
    });
    assert_eq!(r, Ok(()));
}

const REFUSED: &str = "xdg_wm_base error 4: wrong configure serial";

/// The acknowledgements xdg-shell forbids (twice, older than the last, unsent, a destroyed role's) end the client.
#[test]
fn the_acknowledgements_the_protocol_forbids_are_refused() {
    let twice = run(|c| {
        let w = mapped(c);
        let s = c.last(0);
        w.xdg.ack_configure(s);
        c.rt()
    });
    assert!(twice.as_ref().is_err_and(|e| e.starts_with(REFUSED)), "the same serial twice: {twice:?}");
    let older = run(|c| {
        let w = mapped(c);
        let (older, newer) = two_pending(c, &w);
        w.xdg.ack_configure(newer);
        c.rt().expect("the newer one");
        w.xdg.ack_configure(older);
        c.rt()
    });
    assert!(older.as_ref().is_err_and(|e| e.starts_with(REFUSED)), "one before the last acknowledged: {older:?}");
    let never = run(|c| {
        let w = mapped(c);
        w.xdg.ack_configure(c.last(0) + 1000);
        c.rt()
    });
    assert!(never.as_ref().is_err_and(|e| e.starts_with(REFUSED)), "one never sent: {never:?}");
    // xdg-shell: a serial is acknowledged on the xdg_surface it was sent to; the destroyed role's is not the new one's.
    let old_role = run(|c| {
        let w = c.window(0, None);
        c.rt().expect("initial commit");
        let old = c.last(0);
        let (surface, xdg, top) = (w.surface, w.xdg, w.top.expect("a toplevel"));
        top.destroy();
        xdg.destroy();
        let xdg = c.xdg_on(&surface, 1);
        let _top = xdg.get_toplevel(&c.qh, 1);
        surface.commit();
        c.rt().expect("the new role's initial commit");
        xdg.ack_configure(old);
        c.rt()
    });
    assert!(old_role.as_ref().is_err_and(|e| e.starts_with(REFUSED)), "the destroyed role's serial: {old_role:?}");
}


/// The newest window's client size as bitscomp placed it, how many windows are placed, and whether all are tiles.
fn newest_place(app: &mut App) -> String {
    let p = app.placements();
    let tiled = p.iter().all(|p| matches!(p.place, Place::Tiled { .. }));
    let newest = p.iter().max_by_key(|p| crate::ctl::win_id(&p.win)).expect("a placed window");
    let c = app.content_rect(newest.frame);
    format!("{}x{} placed={} tiled={tiled}", c.w, c.h, p.len())
}

/// A new window tiled beside another gets one configure for its initial commit, and it already carries its tile.
#[test]
fn a_new_window_tiled_beside_another_gets_one_configure_with_its_tile_before_it_maps() {
    let (count, sizes, place) = run_as(ClientState::default(), |_| {}, newest_place, |c| {
        let _first = mapped(c);
        let _second = c.window(1, None);
        let place = c.ask();
        let sizes: Vec<_> = c.seen.sizes.iter().filter(|s| s.0 == 1).cloned().collect();
        (c.count(1), sizes, place)
    });
    assert_eq!(count, 1, "one configure answers the initial commit: {sizes:?}");
    let (_, w, h, states) = &sizes[0];
    assert_eq!(place, format!("{w}x{h} placed=2 tiled=true"), "the first configure carries the tile beside the other");
    use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State;
    for st in [State::TiledLeft, State::TiledRight, State::TiledTop, State::TiledBottom] {
        assert!(states.contains(&(st as u32)), "{st:?} in the first configure: {states:?}");
    }
}

/// Wine's save dialog: its first configure acknowledged after a newer one is still an error (xdg_surface
/// ack_configure: a serial "issued before the event identified by the last ack_configure request").
#[test]
fn an_older_serial_acknowledged_after_the_newest_is_refused_also_for_a_new_window() {
    let r = run(|c| {
        let _main = mapped(c);
        let dialog = c.window(1, None);
        c.rt().expect("the dialog's initial commit");
        let first = c.last(1);
        // Answered with a configure although nothing changes (`answer`).
        dialog.top.as_ref().expect("a toplevel").unset_maximized();
        c.rt().expect("answered");
        let newest = c.last(1);
        assert_ne!(newest, first, "a second configure is pending");
        dialog.xdg.ack_configure(newest);
        dialog.surface.commit();
        c.rt().expect("the newest is acknowledged");
        dialog.xdg.ack_configure(first);
        dialog.surface.commit();
        c.rt()
    });
    assert!(r.as_ref().is_err_and(|e| e.starts_with(REFUSED)), "the older serial after the newest: {r:?}");
}

/// Whether the window the layout focuses has shown its first frame.
fn layout_focus(app: &mut App) -> String {
    format!("{:?}", app.ws.focused().map(crate::handlers::has_drawn))
}

/// A new window gets no wl_keyboard enter at its initial commit nor at its first acknowledgement without a buffer,
/// and one enter right after its first frame.
#[test]
fn a_window_gets_the_keys_at_its_first_frame_and_not_before() {
    let (before, focus, after) = run_as(ClientState::default(), |_| {}, layout_focus, |c| {
        let w = c.window(0, None);
        c.rt().expect("initial commit");
        c.ack_last(&w);
        let focus = c.ask();
        let before = c.seen.keys.clone();
        c.map(&w);
        c.rt().expect("mapped");
        (before, focus, c.seen.keys.clone())
    });
    assert_eq!(focus, "Some(false)", "the layout focuses the window before it drew");
    assert_eq!(before, vec![], "no enter before the first buffer");
    assert_eq!(after, vec![(0, true)], "the enter right after the first frame");
}

/// A second window mapped later takes the keys from the first only at its own first frame, not at its initial
/// commit or its first configure.
#[test]
fn a_window_mapped_later_takes_the_keys_only_at_its_own_first_frame() {
    let (before, focus, after) = run_as(ClientState::default(), |_| {}, layout_focus, |c| {
        let _first = mapped(c);
        let second = c.window(1, None);
        c.rt().expect("its initial commit");
        c.ack_last(&second);
        let focus = c.ask();
        let before = c.seen.keys.clone();
        c.map(&second);
        c.rt().expect("mapped");
        (before, focus, c.seen.keys.clone())
    });
    assert_eq!(focus, "Some(false)", "the layout focuses the second window before it drew");
    assert_eq!(before, vec![(0, true)], "the first window keeps the keys until the second draws");
    assert_eq!(after, vec![(0, true), (0, false), (1, true)], "the keys move at the second window's first frame");
}

/// A window that never draws never gets the keys, also with its configure acknowledged and commits after it; the
/// window that had them keeps them.
#[test]
fn a_window_that_never_draws_never_gets_the_keys() {
    let (focus, keys) = run_as(ClientState::default(), |_| {}, layout_focus, |c| {
        let _first = mapped(c);
        let silent = c.window(2, None);
        c.rt().expect("its initial commit");
        c.ack_last(&silent);
        c.rt().expect("acknowledged");
        silent.surface.commit();
        let focus = c.ask();
        (focus, c.seen.keys.clone())
    });
    assert_eq!(focus, "Some(false)", "the layout focuses the window that does not draw");
    assert_eq!(keys, vec![(0, true)], "no enter for it, no leave for the first window");
}

/// While the focused window has not drawn yet, the keys leave a window that is minimised meanwhile (no key goes to a
/// hidden window) and go nowhere until the focused one draws.
#[test]
fn the_keys_leave_a_window_minimised_while_the_focused_one_has_not_drawn() {
    let (hidden, after) = run(|c| {
        let first = mapped(c);
        let second = c.window(1, None);
        c.rt().expect("its initial commit");
        c.ack_last(&second);
        c.rt().expect("acknowledged");
        first.top.as_ref().expect("a toplevel").set_minimized();
        c.rt().expect("minimised");
        let hidden = c.seen.keys.clone();
        c.map(&second);
        c.rt().expect("mapped");
        (hidden, c.seen.keys.clone())
    });
    assert_eq!(hidden, vec![(0, true), (0, false)], "the minimised window loses the keys, nothing has them");
    assert_eq!(after, vec![(0, true), (0, false), (1, true)], "the second window gets them at its first frame");
}
