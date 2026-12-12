use std::sync::mpsc::{self, Receiver};

use smithay::reexports::wayland_server::Display;

use super::*;
use crate::tv::tests::state;

/// A bitscomp in `preset` whose fritzd commands come out of the receiver (the command thread's queue).
pub(super) fn new_app(preset: &str) -> (Display<App>, App, Receiver<Cmd>) {
    let d = Display::<App>::new().expect("display");
    let mut app = App::new(d.handle(), "wy-tv-test".into(), (2560, 1440));
    app.settings.set("theme.layout.preset", preset);
    app.apply_settings("theme.layout.preset");
    let (tx, rx) = mpsc::channel();
    app.tv.cmd = Some(tx);
    (d, app, rx)
}

fn linked(app: &mut App, n: u64, s: tv::State) {
    app.tv_msg(Msg::Up(n));
    app.tv_msg(Msg::Line(n, Ok(s)));
}

fn centre(r: Rect) -> (f64, f64) {
    (r.x as f64 + r.w as f64 / 2.0, r.y as f64 + r.h as f64 / 2.0)
}

/// The item's element in the desktop's tree ("Obere Leiste"), if there is one.
pub(super) fn tree_item(app: &App) -> Option<uilist::Element> {
    fn find(v: &[uilist::Element]) -> Option<&uilist::Element> {
        v.iter().find_map(|e| if e.name == "Fernseher" { Some(e) } else { find(&e.children) })
    }
    find(&app.ui_desktop()).cloned()
}

/// The item exists only while fritzd's state says set up (in both presets): not without fritzd, not before its
/// first state line, not when not set up; set up with no TV named by the box yet it is the grey item; then it is in
/// the bar, takes its clicks and is in the desktop's tree with fritzd's label.
#[test]
fn the_item_appears_only_when_set_up() {
    for preset in ["buehne", "classic"] {
        let (_d, mut app, _rx) = new_app(preset);
        assert_eq!(app.chrome().tv, None, "{preset}: no fritzd, no item");
        app.tv_msg(Msg::Up(1));
        assert_eq!(app.chrome().tv, None, "{preset}: no state line yet");
        app.tv_msg(Msg::Line(1, Ok(tv::State { set_up: false, ..state(Some(true), None, None) })));
        assert_eq!(app.chrome().tv, None, "{preset}: not set up");
        assert!(tree_item(&app).is_none(), "{preset}");
        app.tv_msg(Msg::Line(1, Ok(tv::State { tv: None, ..state(None, None, Some("Anmeldung abgelehnt.")) })));
        assert!(app.chrome().tv.is_some(), "{preset}: set up, the TV not named by the box yet");
        assert_eq!(tree_item(&app).and_then(|e| e.value).as_deref(), Some(tv::GREY), "{preset}");
        app.tv_msg(Msg::Line(1, Ok(state(Some(true), None, None))));
        let c = app.chrome();
        let r = c.tv.expect("set up with a TV: the item");
        assert!(r.x >= c.address.x + c.address.w || c.address.h == 0, "{preset}: right of the address");
        assert!(r.x + r.w <= c.ring.x, "{preset}: left of Claude's ring");
        let (x, y) = centre(r);
        assert_eq!(c.hit(x, y), Some(C::Tv), "{preset}");
        let e = tree_item(&app).expect("in the tree");
        assert_eq!(e.value.as_deref(), Some("TV gesperrt"), "{preset}");
    }
}

/// A click while blocked opens the list and sends only `looking`; each line sends `free` with its own end (from
/// now, or null for "bis auf Weiteres") and closes the list. The bar still shows what fritzd said last, not what was
/// sent.
#[test]
fn a_choice_in_the_list_sends_free_with_the_right_until() {
    for (i, secs) in [(0, Some(1800)), (1, Some(3600)), (2, Some(7200)), (3, None)] {
        let (_d, mut app, rx) = new_app("buehne");
        linked(&mut app, 1, state(Some(true), None, None));
        app.spot_act(Spot::Chrome(C::Tv));
        assert!(app.tv.list_open, "a click while blocked opens the list");
        assert_eq!(rx.try_iter().map(|c| c.op).collect::<Vec<_>>(), [Op::Looking], "and sends only looking");
        let rows = app.tv_list_rects();
        assert_eq!(rows.len(), 4);
        let (x, y) = centre(rows[i]);
        assert_eq!(app.spot_at(x, y), Some(Spot::Chrome(C::TvPick(i))));
        let before = crate::status::epoch_secs();
        app.spot_act(Spot::Chrome(C::TvPick(i)));
        let after = crate::status::epoch_secs();
        let c = rx.try_recv().expect("a command");
        assert_eq!(c.op, Op::Free);
        let j = mcpreg::Json::parse(c.line.trim()).unwrap();
        assert_eq!(j.get("op").and_then(mcpreg::Json::as_str), Some("free"));
        match secs {
            Some(s) => {
                let until = j.get("until").and_then(mcpreg::Json::as_i64).expect("an end");
                assert!((before + s..=after + s).contains(&until), "line {i}: {until} not {s} s from now");
            }
            None => assert_eq!(j.get("until"), Some(&mcpreg::Json::Null), "bis auf Weiteres"),
        }
        assert!(!app.tv.list_open && app.tv_list_rects().is_empty());
        assert_eq!(app.tv_label().as_deref(), Some("TV gesperrt"), "the bar waits for fritzd's state");
    }
}

/// A click while free (timed or until further notice) sends `block` at once and opens no list.
#[test]
fn a_click_while_free_sends_block() {
    for until in [Some(1_800_000_000), None] {
        let (_d, mut app, rx) = new_app("classic");
        linked(&mut app, 1, state(Some(false), until, None));
        app.spot_act(Spot::Chrome(C::Tv));
        let c = rx.try_recv().expect("a command");
        assert_eq!((c.op, c.line.as_str()), (Op::Block, "{\"op\":\"block\"}\n"));
        assert!(!app.tv.list_open && rx.try_recv().is_err());
    }
}

/// An open list sends `looking` at once and again every 5 s, so fritzd polls the box every 5 s while Georg looks
/// (spec 4.3); once the list is closed, nothing more goes out and no reminder wakes the loop.
#[test]
fn the_open_list_tells_fritzd_every_5_s_and_stops_when_closed() {
    let (_d, mut app, rx) = new_app("buehne");
    linked(&mut app, 1, state(Some(true), None, None));
    let looks = |rx: &Receiver<Cmd>| {
        let cmds: Vec<Cmd> = rx.try_iter().collect();
        assert!(cmds.iter().all(|c| c.op == Op::Looking && c.line == "{\"op\":\"looking\"}\n"), "{cmds:?}");
        cmds.len()
    };
    assert_eq!((looks(&rx), app.tv_due()), (0, None), "the list closed: nothing");
    app.spot_act(Spot::Chrome(C::Tv));
    assert_eq!(looks(&rx), 1, "the list opened: at once");
    let t = app.tv_due().expect("the next reminder while open");
    assert!(t >= crate::pacer::now() + LOOK_EVERY - std::time::Duration::from_secs(1), "{t:?}");
    app.tv_tick(t - std::time::Duration::from_millis(1));
    assert_eq!(looks(&rx), 0, "not before its time");
    app.tv_tick(t);
    assert_eq!((looks(&rx), app.tv_due()), (1, Some(t + LOOK_EVERY)), "again 5 s later");
    app.tv_tick(t + LOOK_EVERY);
    assert_eq!(looks(&rx), 1, "and again while it stays open");
    app.spot_act(Spot::Chrome(C::Tv));
    assert!(!app.tv.list_open);
    app.tv_tick(t + 3 * LOOK_EVERY);
    assert_eq!((looks(&rx), app.tv_due()), (0, None), "the list closed: nothing more");
    app.spot_act(Spot::Chrome(C::Tv));
    assert_eq!(looks(&rx), 1, "opened again: at once");
    app.tv_pick(3);
    app.tv_tick(t + 5 * LOOK_EVERY);
    assert_eq!(rx.try_iter().map(|c| c.op).collect::<Vec<_>>(), [Op::Free], "a choice closes it: no looking after");
}

/// When the link ends the item goes (and its open list with it); a line of the ended link does not bring it back;
/// the next link's state does.
#[test]
fn a_dropped_link_removes_the_item_until_the_next_link_says_so() {
    let (_d, mut app, _rx) = new_app("buehne");
    linked(&mut app, 1, state(Some(true), None, None));
    app.spot_act(Spot::Chrome(C::Tv));
    assert!(app.chrome().tv.is_some() && app.tv.list_open);
    app.tv_msg(Msg::Down(1, "closed the connection".into()));
    assert!(app.chrome().tv.is_none() && !app.tv.list_open && tree_item(&app).is_none());
    app.tv_msg(Msg::Line(1, Ok(state(Some(true), None, None))));
    assert!(app.chrome().tv.is_none(), "a stale line");
    linked(&mut app, 2, state(Some(false), None, None));
    assert_eq!(app.tv_label().as_deref(), Some("TV frei"));
}

/// The grey item names the last confirmed state in its tooltip (in the tree too); a state line that is no longer
/// blocked closes an open list.
#[test]
fn the_grey_item_keeps_the_confirmed_state_and_a_freed_tv_closes_the_list() {
    let (_d, mut app, _rx) = new_app("buehne");
    linked(&mut app, 1, state(Some(true), None, Some("Die Fritzbox antwortet nicht.")));
    let e = tree_item(&app).expect("the grey item");
    assert_eq!(e.value.as_deref(), Some(tv::GREY));
    let tip = e.children.iter().find(|c| c.name == "Hinweis").and_then(|c| c.value.clone());
    assert_eq!(tip.as_deref(), Some("Die Fritzbox antwortet nicht. Zuletzt bestätigter Stand: gesperrt."));
    app.tv_msg(Msg::Line(1, Ok(state(Some(true), None, None))));
    app.spot_act(Spot::Chrome(C::Tv));
    assert!(app.tv.list_open);
    app.tv_msg(Msg::Line(1, Ok(state(Some(false), None, None))));
    assert!(!app.tv.list_open, "freed elsewhere (the box's page): the list goes");
}

/// The page asks fritzd for its devices and the box's line when it opens; the answers fill the page.
#[test]
fn the_page_asks_devices_and_probe_and_takes_their_answers() {
    let (_d, mut app, rx) = new_app("buehne");
    app.tvp_opened();
    let ops: Vec<Op> = rx.try_iter().map(|c| c.op).collect();
    assert_eq!(ops, [Op::Devices, Op::Probe]);
    app.tv_msg(Msg::Answer(Op::Probe, Err("Anmeldung abgelehnt".into())));
    let text = crate::werhatwas::rows_text(&app.tvp_now());
    assert!(text.contains("Verbindung | Anmeldung abgelehnt |"), "{text}");
}
