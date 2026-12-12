//! STB: the sudo dialogs on the App side: the installer's hello opens the first-start page and its answers close it
//! or keep it; a settings page's `needs_root` opens the password dialog for exactly that request, every way out
//! answers the page once and gives back the `busy` it took; injected input neither types nor cancels. The root
//! helper's results are fed in as its channel delivers them (no sudo runs on the host).

use std::io::Read;
use std::os::unix::net::UnixStream;

use mcpreg::Json;
use smithay::input::keyboard::Keysym;
use smithay::reexports::calloop::EventLoop;
use smithay::reexports::wayland_server::Display;

use super::*;
use crate::input::Origin;
use crate::install_link::{FromInstaller, Msg};
use crate::page_app::PageState;
use crate::settings_write::Req;

const PAGE: u32 = 3;
const KEY: &str = "kernel.console_log";

fn app() -> (Display<App>, App, UnixStream) {
    let d = Display::<App>::new().expect("display");
    let mut app = App::new(d.handle(), "sudo-test".into(), (1280, 720));
    let (ours, theirs) = UnixStream::pair().unwrap();
    theirs.set_nonblocking(true).unwrap();
    app.install_msg(Msg::Up(1, ours, "test".into()));
    app.pages.by_pid.insert(PAGE, PageState::new("einstellungen"));
    (d, app, theirs)
}

fn sent(p: &mut UnixStream) -> String {
    let mut b = vec![0u8; 4096];
    match p.read(&mut b) {
        Ok(n) => String::from_utf8_lossy(&b[..n]).into_owned(),
        Err(_) => String::new(),
    }
}

fn hello(app: &mut App, password: Option<bool>) {
    app.install_msg(Msg::Line(1, Some(FromInstaller::Hello { version: 1, grants: vec![], access: vec![], clients: vec![], password }), 0));
}

fn keys(app: &mut App, text: &str, origin: Origin) {
    app.input_origin = origin;
    for c in text.chars() {
        app.pw_key(Keysym::from(c as u32));
    }
}

fn key(app: &mut App, sym: Keysym, origin: Origin) {
    app.input_origin = origin;
    app.pw_key(sym);
}

fn req() -> Req {
    Req::Set { key: KEY.into(), value: Json::str("off"), confirmed: false }
}

/// settingsd's `needs_root` for the page's request, as `answer` gives it.
fn needs_root() -> Done {
    Done { pid: PAGE, ok: false, key: Some(KEY.into()), text: NEEDS_ROOT.into(), ask: Some(Ask { req: req(), key: KEY.into(), to: Json::str("off"), root: true }) }
}

fn page_line(app: &App) -> String {
    app.pages.by_pid[&PAGE].msg.as_ref().map(|m| m.0.clone()).unwrap_or_default()
}

/// The installer's hello without a password opens the first-start page; injected keys type nothing, a refusal keeps it with empty fields, `password set` closes it.
#[test]
fn the_first_start_page_opens_on_hello_and_closes_on_the_answer() {
    let (_d, mut a, mut p) = app();
    hello(&mut a, Some(true));
    hello(&mut a, None);
    assert!(a.install.pw.is_none(), "a set password or an installer without the field opens nothing");
    hello(&mut a, Some(false));
    assert_eq!(a.install.pw.as_ref().map(|d| d.purpose.clone()), Some(Purpose::First));
    // Injected keys type nothing and cancel nothing.
    keys(&mut a, "geheim", Origin::Injected);
    key(&mut a, Keysym::Escape, Origin::Injected);
    assert!(a.install.pw.as_ref().is_some_and(|d| d.fields.iter().all(|f| f.is_empty())));
    keys(&mut a, "geheim", Origin::Physical);
    key(&mut a, Keysym::Return, Origin::Physical);
    keys(&mut a, "geheim", Origin::Physical);
    key(&mut a, Keysym::Return, Origin::Physical);
    let line = sent(&mut p);
    assert!(line.contains("\"type\":\"password\"") && line.contains("\"input\":\"physical\""), "{line}");
    // A refusal keeps the page, its fields cleared, with the reason.
    a.install_msg(Msg::Line(1, Some(FromInstaller::Refused { what: "password".into(), reason: "the stick is read-only".into() }), 0));
    let d = a.install.pw.as_ref().expect("the page stays");
    assert!(d.error.as_deref().is_some_and(|e| e.contains("read-only")) && d.fields.iter().all(|f| f.is_empty()));
    a.install_msg(Msg::Line(1, Some(FromInstaller::PasswordSet), 0));
    assert!(a.install.pw.is_none(), "set: the page closes");
}

/// A needs_root answer without a sudo helper reaches the page at once as the root sentence, and the page is not left busy.
#[test]
fn without_a_helper_the_page_hears_needs_root_at_once() {
    let (_d, mut a, _p) = app();
    a.pages.busy = 1;
    a.page_done(needs_root());
    assert!(a.install.pw.is_none());
    assert_eq!(a.pages.busy, 0);
    assert!(page_line(&a).contains(NEEDS_ROOT), "{}", page_line(&a));
}

/// A needs_root answer opens the password dialog for exactly that page's request; a second one waits, Cancel answers the page needs_root and frees it.
#[test]
fn the_root_dialog_asks_for_exactly_the_pages_request() {
    let (_d, mut a, _p) = app();
    let ev: EventLoop<'static, App> = EventLoop::try_new().expect("event loop");
    a.sudo_helper = Some(crate::sudo_helper::start(&ev.handle()).expect("helper"));
    a.pages.busy = 1;
    a.page_done(needs_root());
    match a.install.pw.as_ref().map(|d| d.purpose.clone()) {
        Some(Purpose::Root { pid, req: r, key, .. }) => assert!(pid == PAGE && r == req() && key == KEY),
        other => panic!("{other:?}"),
    }
    assert_eq!(a.pages.busy, 1, "still on its way while the dialog asks");
    // A second root change while the dialog is up is answered at once; the count stays even.
    a.pages.by_pid.insert(4, PageState::new("einstellungen"));
    a.pages.busy += 1;
    a.page_done(Done { pid: 4, ..needs_root() });
    assert_eq!(a.pages.busy, 1);
    assert!(a.pages.by_pid[&4].msg.as_ref().is_some_and(|m| m.0.contains(NEEDS_ROOT)));
    // Injected Escape is nothing; Georg's Escape cancels: the page hears needs_root, the count goes back.
    key(&mut a, Keysym::Escape, Origin::Injected);
    assert!(a.install.pw.is_some());
    key(&mut a, Keysym::Escape, Origin::Physical);
    assert!(a.install.pw.is_none());
    assert_eq!(a.pages.busy, 0);
    assert!(page_line(&a).contains(NEEDS_ROOT), "{}", page_line(&a));
}

/// A wrong password keeps the dialog with empty fields and the page busy; the settings answer or a failure closes it and answers the page.
#[test]
fn the_helpers_answers_keep_or_close_the_dialog() {
    use crate::sudo_helper::{Outcome, RootDone};
    let (_d, mut a, _p) = app();
    let ev: EventLoop<'static, App> = EventLoop::try_new().expect("event loop");
    a.sudo_helper = Some(crate::sudo_helper::start(&ev.handle()).expect("helper"));
    a.pages.busy = 1;
    a.page_done(needs_root());
    a.sudo_done(RootDone { pid: PAGE, outcome: Outcome::WrongPassword });
    let d = a.install.pw.as_ref().expect("a wrong password keeps the dialog");
    assert!(d.error.as_deref() == Some(WRONG) && d.fields.iter().all(|f| f.is_empty()));
    assert_eq!(a.pages.busy, 1);
    a.sudo_done(RootDone { pid: PAGE, outcome: Outcome::Answer(Done { pid: PAGE, ok: true, key: Some(KEY.into()), text: "Geändert".into(), ask: None }) });
    assert!(a.install.pw.is_none());
    assert_eq!(a.pages.busy, 0);
    assert!(page_line(&a).ends_with("Geändert"), "{}", page_line(&a));
    // No answer from sudo: the page hears it, the count goes back.
    a.pages.busy = 1;
    a.page_done(needs_root());
    a.sudo_done(RootDone { pid: PAGE, outcome: Outcome::Failed("sudo did not end within 20 s".into()) });
    assert!(a.install.pw.is_none());
    assert_eq!(a.pages.busy, 0);
    assert!(page_line(&a).contains("sudo hat nicht geantwortet"), "{}", page_line(&a));
}
