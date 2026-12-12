//! The socket (plan/spec/tv-block.md 4.1) with the real listener and loop: the protocol's answers and a watch that
//! follows every change; the program itself: only uid 1000 served, `fritzd ask`, and SIGTERM's clean end.

use crate::common::*;
use fritz_fakebox::FakeBox;
use fritzd::run;
use fritzd::serve::{self, Msg};
use mcpreg::Json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use svcevents::Events;

fn line(r: &mut BufReader<UnixStream>) -> Json {
    let mut l = String::new();
    r.read_line(&mut l).unwrap();
    Json::parse(l.trim()).unwrap_or_else(|e| panic!("{e}: {l:?}"))
}

fn ask(path: &Path, req: &str) -> Json {
    let s = UnixStream::connect(path).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    writeln!(&s, "{req}").unwrap();
    line(&mut BufReader::new(s))
}

fn state_of(j: &Json) -> (Option<bool>, Option<String>) {
    let s = j.get("state").unwrap();
    (s.get("blocked").and_then(Json::as_bool), s.get("error").and_then(Json::as_str).map(str::to_string))
}

/// The real listener and loop against `fake` in the test's folder `name`: the socket, the loop's sender (for
/// `Msg::Term`) and the loop's thread.
fn serving(fake: &FakeBox, name: &str) -> (PathBuf, Sender<Msg>, JoinHandle<()>) {
    assert_eq!(usys::getuid(), Ok(1000), "the socket test runs as Georg's uid, the only one served");
    let d = dir(name);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("fritz.sock");
    let (tx, rx) = std::sync::mpsc::channel();
    let (core, _) = start(fake, &d.join("state"), cfg("geheim"), Clock::new().at(0));
    serve::listen(&path, Events::capture("fritzd").0, tx.clone()).unwrap();
    (path, tx, std::thread::spawn(move || run::run(core, rx, &|| cfg("geheim"))))
}

/// Every request of section 4.1 over the real socket and loop: block and free answer with the read-back state, a
/// watch gets the state at once and a line on every change, devices, probe and looking answer, an unknown op is an
/// error.
#[test]
fn the_socket_serves_the_protocol_and_a_watch_follows() {
    let fake = fake();
    let (path, tx, looped) = serving(&fake, "sock");
    let w = UnixStream::connect(&path).unwrap();
    w.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    writeln!(&w, "{{\"op\":\"watch\"}}").unwrap();
    let mut watch = BufReader::new(w);
    assert_eq!(state_of(&line(&mut watch)), (Some(false), None));
    let a = ask(&path, r#"{"op":"block"}"#);
    assert_eq!(a.get("ok").and_then(Json::as_bool), Some(true), "{a}");
    assert_eq!(state_of(&a), (Some(true), None));
    assert!(fake.dev(TV).disallow);
    assert_eq!(state_of(&line(&mut watch)), (Some(true), None), "the watch got the change");
    let a = ask(&path, r#"{"op":"free","until":null}"#);
    assert_eq!(state_of(&a), (Some(false), None));
    assert_eq!(state_of(&line(&mut watch)), (Some(false), None));
    let a = ask(&path, r#"{"op":"devices"}"#);
    assert_eq!(a.get("devices").and_then(Json::as_array).map(<[Json]>::len), Some(2), "{a}");
    let a = ask(&path, r#"{"op":"probe"}"#);
    assert_eq!(a.get("model").and_then(Json::as_str), Some("FRITZ!Box 7590"), "{a}");
    assert_eq!(a.get("cert_sha256").and_then(Json::as_str).map(str::len), Some(64), "{a}");
    let a = ask(&path, r#"{"op":"free","until":1}"#);
    assert_eq!(
        (a.get("ok").and_then(Json::as_bool), a.get("error").and_then(Json::as_str)),
        (Some(false), Some("Diese Zeit ist schon vorbei"))
    );
    let a = ask(&path, r#"{"op":"looking"}"#);
    assert_eq!(a.to_string(), r#"{"ok":true}"#, "the bar's list is open: answered at once");
    let a = ask(&path, r#"{"op":"neu"}"#);
    assert_eq!(a.get("ok").and_then(Json::as_bool), Some(false), "{a}");
    tx.send(Msg::Term).unwrap();
    looped.join().unwrap();
}

/// A request line longer than any request (a uid-1000 peer that never sends a newline) is answered with the error
/// and the connection closed, so fritzd never holds an endless line.
#[test]
fn a_line_without_end_is_refused_and_closed() {
    let fake = fake();
    let (path, tx, looped) = serving(&fake, "long");
    let s = UnixStream::connect(&path).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    (&s).write_all(&[b'x'; 5000]).unwrap();
    let mut r = BufReader::new(s);
    let a = line(&mut r);
    assert_eq!(a.get("ok").and_then(Json::as_bool), Some(false), "{a}");
    assert!(a.get("error").and_then(Json::as_str).is_some_and(|e| e.contains("zu lang")), "{a}");
    let mut rest = String::new();
    // Closed: the end of the stream, or a reset when fritzd left bytes unread; never a timeout or another line.
    match r.read_line(&mut rest) {
        Ok(0) => {}
        Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{e}"),
        Ok(_) => panic!("the connection went on: {rest:?}"),
    }
    tx.send(Msg::Term).unwrap();
    looped.join().unwrap();
}

/// The program `fritzd serve` with its folders in `d`, under `wrap` (none, or `unshare -r`).
fn spawn(d: &Path, wrap: &[&str]) -> (Child, PathBuf) {
    std::fs::create_dir_all(d).unwrap();
    let exe = env!("CARGO_BIN_EXE_fritzd");
    let mut cmd = match wrap.split_first() {
        Some((first, rest)) => {
            let mut c = Command::new(first);
            c.args(rest).arg(exe);
            c
        }
        None => Command::new(exe),
    };
    let child = cmd
        .arg("serve")
        .env_clear()
        .env("XDG_RUNTIME_DIR", d)
        .env("XDG_STATE_HOME", d)
        .env("SETTINGS_SOCKET", d.join("no-settingsd.sock"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("{wrap:?} {exe}: {e}"));
    let sock = d.join("fritz.sock");
    let end = Instant::now() + Duration::from_secs(20);
    while !sock.exists() {
        assert!(Instant::now() < end, "fritzd made no socket at {}", sock.display());
        std::thread::sleep(Duration::from_millis(20));
    }
    (child, sock)
}

/// SIGTERM ends the program cleanly: exit 0 and its socket file gone.
fn term(mut child: Child, sock: &Path) {
    usys::kill(child.id() as isize, 15).unwrap();
    let st = child.wait().unwrap();
    assert!(st.success(), "{st}");
    assert!(!sock.exists());
}

/// Only uid 1000 is served. fritzd runs in a user namespace (`unshare -r`) where this test's uid 1000 is uid 0, so
/// the kernel's peer credentials name another uid: refused with the plain text. The same program outside answers
/// the watch, `fritzd ask` prints that line, and SIGTERM ends both cleanly.
#[test]
fn a_peer_with_another_uid_is_refused() {
    let d = dir("peer");
    let (child, sock) = spawn(&d.join("ns"), &["unshare", "-r"]);
    let a = ask(&sock, r#"{"op":"watch"}"#);
    assert_eq!(a.get("ok").and_then(Json::as_bool), Some(false), "{a}");
    assert!(a.get("error").and_then(Json::as_str).is_some_and(|e| e.contains("nur Georgs Benutzer")), "{a}");
    term(child, &sock);
    let (child, sock) = spawn(&d.join("own"), &[]);
    let a = ask(&sock, r#"{"op":"watch"}"#);
    let s = a.get("state").unwrap_or_else(|| panic!("{a}"));
    assert_eq!(s.get("set_up").and_then(Json::as_bool), Some(false));
    assert!(s.get("error").and_then(Json::as_str).is_some_and(|e| e.contains("Einstellungen")), "{a}");
    let out = Command::new(env!("CARGO_BIN_EXE_fritzd"))
        .args(["ask", r#"{"op":"block"}"#])
        .env("XDG_RUNTIME_DIR", d.join("own"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "an error answer is exit 1");
    assert!(String::from_utf8_lossy(&out.stdout).contains("nicht eingerichtet"), "{out:?}");
    term(child, &sock);
}

/// A login typed while no TV is chosen leaves the state as it was, yet the watch gets the state line once fritzd
/// took the new settings (the settings page asks its devices and probe again on it); settings that did not change
/// send nothing (red if the line comes only on a change of the state, or after every settings message).
#[test]
fn a_watch_hears_each_settings_change_fritzd_took() {
    use fritzd::core::Config;
    use std::sync::{Arc, Mutex};
    let fake = fake();
    let d = dir("settings-line");
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("fritz.sock");
    let (tx, rx) = std::sync::mpsc::channel();
    let (core, _) = start(&fake, &d.join("state"), Config::default(), Clock::new().at(0));
    serve::listen(&path, Events::capture("fritzd").0, tx.clone()).unwrap();
    let now = Arc::new(Mutex::new(Config::default()));
    let read = now.clone();
    let looped = std::thread::spawn(move || run::run(core, rx, &|| read.lock().unwrap().clone()));
    let w = UnixStream::connect(&path).unwrap();
    w.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    writeln!(&w, "{{\"op\":\"watch\"}}").unwrap();
    let mut watch = BufReader::new(w);
    let first = line(&mut watch);
    let set_up = |j: &Json| j.get("state").and_then(|s| s.get("set_up")).and_then(Json::as_bool);
    assert_eq!(set_up(&first), Some(false), "{first}");
    *now.lock().unwrap() = Config { tv: None, ..cfg("geheim") };
    tx.send(Msg::Settings).unwrap();
    assert_eq!(line(&mut watch), first, "the login taken: the same state, sent again");
    let a = ask(&path, r#"{"op":"devices"}"#);
    assert_eq!(a.get("devices").and_then(Json::as_array).map(<[Json]>::len), Some(2), "with the new login: {a}");
    tx.send(Msg::Settings).unwrap();
    // The loop takes the request after the unchanged settings: they are read before the TV is chosen below.
    assert!(ask(&path, r#"{"op":"probe"}"#).get("model").is_some());
    *now.lock().unwrap() = cfg("geheim");
    tx.send(Msg::Settings).unwrap();
    let next = line(&mut watch);
    assert_eq!(set_up(&next), Some(true), "{next}");
    tx.send(Msg::Term).unwrap();
    looped.join().unwrap();
}
