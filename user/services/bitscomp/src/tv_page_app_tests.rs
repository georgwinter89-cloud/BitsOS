//! What the page "Fernseher-Sperre" sends: to settingsd (a writer whose queue the test reads) and to fritzd's
//! command thread (its queue); which hand may send it; what the page says when nothing can ask fritzd.

use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use smithay::input::keyboard::{Keysym, ModifiersState};
use smithay::reexports::wayland_server::Display;

use super::*;
use crate::input::Origin;
use crate::ki_ask::REAL_INPUT;
use crate::page_app::PageState;
use crate::settings::Msg as Setting;
use crate::settings_write::Writer;
use crate::tv_link::{Cmd, Msg, NOT_THERE};

const PID: u32 = 9;
const PASSWORD: &str = "fritz-geheim-4711";

type Writes = Receiver<(u32, Req, Instant, bool)>;

/// The page open in a bitscomp whose settingsd and fritzd are queues; the user "bitsos" is stored, fritzd listed
/// one TV, and what the opening asked is read off.
fn open() -> (Display<App>, App, Writes, Receiver<Cmd>) {
    let d = Display::<App>::new().expect("display");
    let mut app = App::new(d.handle(), "wy-tvp-test".into(), (2560, 1440));
    let (w, writes) = Writer::for_test();
    app.settings_writer = Some(w);
    app.settings_live = true;
    let (tx, cmds) = mpsc::channel();
    app.tv.cmd = Some(tx);
    app.settings_msg(Setting::Changed(USER_KEY.into(), Some("bitsos".into())));
    app.pages.by_pid.insert(PID, PageState::new(tp::ADDRESS));
    app.tvp_opened();
    let tv = Json::parse(r#"{"devices":[{"name":"Fernseher","mac":"AA:BB","ip":"192.168.100.20","online":true}]}"#);
    app.tv_msg(Msg::Answer(Op::Devices, Ok(tv.expect("json"))));
    assert_eq!(cmds.try_iter().map(|c| c.op).collect::<Vec<_>>(), [Op::Devices, Op::Probe]);
    (d, app, writes, cmds)
}

fn hand(app: &mut App, origin: Origin) {
    (app.input_origin, app.desk.press_origin, app.pointer_origin) = (origin, origin, origin);
}

fn row(app: &App, key: &str) -> usize {
    app.tv.built.row_of(key).unwrap_or_else(|| panic!("no row {key}"))
}

fn click(app: &mut App, part: Part, origin: Origin) {
    hand(app, origin);
    app.page_act(PID, part);
}

fn keys(app: &mut App, text: &str, origin: Origin) {
    app.input_origin = origin;
    for c in text.chars() {
        app.page_key(PID, Keysym::new(c as u32), &ModifiersState::default());
    }
}

fn enter(app: &mut App, origin: Origin) {
    app.input_origin = origin;
    app.page_key(PID, Keysym::Return, &ModifiersState::default());
}

fn sent(rx: &Writes) -> Vec<Req> {
    rx.try_iter().map(|(_, r, _, _)| r).collect()
}

fn editing(app: &App) -> bool {
    app.pages.by_pid[&PID].edit.is_some()
}

fn msg(app: &App) -> (String, bool) {
    app.pages.by_pid[&PID].msg.clone().unwrap_or_default()
}

/// A TV's pill writes `fritz.tv` as its MAC ("Keiner" as empty), and Enter in the user's field writes
/// `fritz.user` trimmed; a user too long for the row is said on the page and not sent.
#[test]
fn the_tv_and_the_user_go_to_their_keys() {
    let (_d, mut app, writes, _cmds) = open();
    let tv = row(&app, TV_KEY);
    click(&mut app, Part::Pill(tv, 1), Origin::Physical);
    click(&mut app, Part::Pill(tv, 0), Origin::Physical);
    assert_eq!(sent(&writes), [Req::set(TV_KEY, Json::str("AA:BB")), Req::set(TV_KEY, Json::str(""))]);
    let user = row(&app, USER_KEY);
    click(&mut app, Part::Field(user), Origin::Physical);
    keys(&mut app, "-neu  ", Origin::Physical);
    enter(&mut app, Origin::Physical);
    assert_eq!(sent(&writes), [Req::set(USER_KEY, Json::str("bitsos-neu"))]);
    click(&mut app, Part::Field(user), Origin::Physical);
    keys(&mut app, &"x".repeat(65), Origin::Physical);
    enter(&mut app, Origin::Physical);
    assert!(sent(&writes).is_empty() && msg(&app).1, "too long: {:?}", msg(&app));
}

/// Georg's own password goes to settingsd only as a secret bound to the user the page showed (never as a plain
/// set), from an empty field; the typed text is gone when the edit ends.
#[test]
fn the_password_is_stored_as_a_secret_bound_to_the_user() {
    let (_d, mut app, writes, _cmds) = open();
    let pw = row(&app, PASSWORD_KEY);
    click(&mut app, Part::Field(pw), Origin::Physical);
    assert!(app.page_secret_edit(PID), "the password's field is open");
    keys(&mut app, &format!(" {PASSWORD} "), Origin::Physical);
    enter(&mut app, Origin::Physical);
    let want = Req::Secret {
        key: PASSWORD_KEY.into(),
        value: Hidden::new(PASSWORD.into()),
        whilst: vec![(USER_KEY.into(), Json::str("bitsos"))],
    };
    assert_eq!(sent(&writes), [want]);
    assert!(!editing(&app));
    assert!(!app.page_report().contains("geheim") && !format!("{:?}", app.tv.built).contains("geheim"));
}

/// Injected input (MCP, ctl) opens no password field, ends one Georg opened at its first key, stores nothing with
/// its Enter, and cannot trust a new certificate; Georg's own click on "Neu vertrauen" sends `trust`.
#[test]
fn injected_input_types_no_password_and_trusts_no_certificate() {
    let (_d, mut app, writes, cmds) = open();
    let pw = row(&app, PASSWORD_KEY);
    click(&mut app, Part::Field(pw), Origin::Injected);
    assert!(!editing(&app) && msg(&app) == (REAL_INPUT.into(), true));
    click(&mut app, Part::Field(pw), Origin::Physical);
    keys(&mut app, "x", Origin::Injected);
    assert!(!editing(&app) && msg(&app) == (REAL_INPUT.into(), true), "an injected key ends the edit");
    click(&mut app, Part::Field(pw), Origin::Physical);
    keys(&mut app, PASSWORD, Origin::Physical);
    enter(&mut app, Origin::Injected);
    assert!(!editing(&app) && sent(&writes).is_empty(), "an injected Enter stores nothing");
    let cert = Part::Button(row(&app, CERT_KEY), 0);
    click(&mut app, cert, Origin::Injected);
    assert!(cmds.try_recv().is_err() && msg(&app) == (REAL_INPUT.into(), true));
    click(&mut app, cert, Origin::Physical);
    assert_eq!(cmds.try_iter().map(|c| c.op).collect::<Vec<_>>(), [Op::Trust]);
}

/// Without fritzd's command thread the page says why at once instead of waiting for answers that never come.
#[test]
fn without_a_command_thread_the_page_says_why() {
    let (_d, mut app, _writes, cmds) = open();
    drop(cmds);
    app.tvp_opened();
    let text = crate::werhatwas::rows_text(&app.tvp_now());
    assert!(text.contains(&format!("Verbindung | {NOT_THERE} |")), "{text}");
    assert!(text.contains(&format!("Fernseher | {NOT_THERE} |")), "{text}");
    let cert = Part::Button(row(&app, CERT_KEY), 0);
    click(&mut app, cert, Origin::Physical);
    let text = crate::werhatwas::rows_text(&app.tvp_now());
    assert!(text.contains(&format!("Neu vertrauen ging nicht: {NOT_THERE}")), "{text}");
}

/// Every state line of fritzd makes an open page ask again, also one equal to the last: fritzd sends it after it
/// took a login stored while no TV is chosen, which leaves its state as it was (red when the page asks only on a
/// change and keeps "nicht eingerichtet" until "Neu abfragen").
#[test]
fn an_unchanged_state_line_asks_again() {
    let (_d, mut app, _writes, cmds) = open();
    let off = tv::State { set_up: false, tv: None, blocked: None, until: None, error: None };
    app.tv_msg(Msg::Up(1));
    app.tv_msg(Msg::Line(1, Ok(off.clone())));
    assert_eq!(cmds.try_iter().map(|c| c.op).collect::<Vec<_>>(), [Op::Devices, Op::Probe]);
    app.tv_msg(Msg::Answer(Op::Devices, Err("Fritzbox nicht gefunden: nicht eingerichtet".into())));
    app.tv_msg(Msg::Line(1, Ok(off)));
    assert_eq!(cmds.try_iter().map(|c| c.op).collect::<Vec<_>>(), [Op::Devices, Op::Probe], "the same line again");
    assert_eq!(app.tv.page.devices, None, "asked: the old refusal is gone");
}
