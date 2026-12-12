//! The host tests' rig: the real portald on a bus of its own, the fake dialog (bitscomp's end) beside it, and
//! programs that ask, as zbus connections of the test.
#![allow(dead_code)] // Each test file uses its own part of the rig.

use futures_util::StreamExt;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use zbus::message::Type;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, Variant};

pub const NAME: &str = "org.freedesktop.portal.Desktop";
pub const PATH: &str = "/org/freedesktop/portal/desktop";
pub const FC: &str = "org.freedesktop.portal.FileChooser";
pub const REQ: &str = "org.freedesktop.portal.Request";

pub struct Kill(pub Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < end, "{what} did not happen within 10 s");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A program's stdout, line by line.
pub struct Lines(Receiver<String>);

impl Lines {
    pub fn of(c: &mut Child) -> Lines {
        let out = c.stdout.take().expect("stdout is piped");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines() {
                match l {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
        });
        Lines(rx)
    }

    /// The next line; the fake dialog's `peer` lines (the kernel's record, none on Linux) are passed over.
    pub fn next(&self, what: &str) -> String {
        loop {
            let l = self.0.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|e| panic!("{what}: no line within 10 s ({e})"));
            if !l.starts_with("peer ") {
                return l;
            }
        }
    }

    /// No line but `peer` lines within `d`.
    pub fn quiet(&self, d: Duration) -> Option<String> {
        let end = Instant::now() + d;
        loop {
            let l = self.0.recv_timeout(end.saturating_duration_since(Instant::now())).ok()?;
            if !l.starts_with("peer ") {
                return Some(l);
            }
        }
    }

    /// The next request the fake dialog got, as JSON.
    pub fn request(&self) -> Value {
        let l = self.next("a request at the dialog");
        let j = l.strip_prefix("request ").unwrap_or_else(|| panic!("not a request: {l}"));
        serde_json::from_str(j).expect("the request line is JSON")
    }
}

pub struct Rig {
    pub dir: PathBuf,
    pub bus: PathBuf,
    pub fake: Lines,
    pub portald: Kill,
    pub events: Lines,
    _fake: Kill,
}

static N: AtomicU32 = AtomicU32::new(0);

pub fn scratch() -> PathBuf {
    // Short: a unix socket path has about a hundred bytes.
    let d = PathBuf::from(format!("/tmp/pd-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

impl Rig {
    /// portald with the fake dialog answering by `answers` (portald-fake's words).
    pub fn new(answers: &[&str]) -> Rig {
        let dir = scratch();
        let desk = dir.join("desk");
        let mut f = Command::new(env!("CARGO_BIN_EXE_portald-fake")).arg(&desk).args(answers).stdout(Stdio::piped()).spawn().unwrap();
        let fake = Lines::of(&mut f);
        assert_eq!(fake.next("the fake dialog"), "listening");
        let bus = dir.join("s/bus");
        let mut p = Command::new(env!("CARGO_BIN_EXE_portald"))
            .args(["serve", "--bus"])
            .arg(&bus)
            .arg("--desk")
            .arg(&desk)
            .stderr(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let err = p.stderr.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(err).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    return;
                }
            }
        });
        let events = Lines(rx);
        wait_for("the bus socket", || bus.exists());
        Rig { dir, bus, fake, portald: Kill(p), events, _fake: Kill(f) }
    }

    pub fn address(&self) -> String {
        format!("unix:path={}", self.bus.display())
    }

    pub async fn conn(&self) -> Connection {
        zbus::connection::Builder::address(self.address().as_str()).build().await.expect("a connection to the bus")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Every Response the connection gets.
pub async fn responses(c: &Connection) -> MessageStream {
    let rule = MatchRule::builder().msg_type(Type::Signal).interface(REQ).member("Response").build().unwrap();
    MessageStream::for_match_rule(rule, c, None).await.expect("AddMatch")
}

pub type Results = HashMap<String, OwnedVariant>;

/// The next Response on `s`: (its path, code, results); None when none came within `d`.
pub async fn response_within(s: &mut MessageStream, d: Duration) -> Option<(String, u32, Results)> {
    let rt = zruntime::SharedRuntime::current().unwrap();
    let m = rt.timeout(d, s.next()).await.ok()??.expect("a message");
    let path = m.header().path().expect("a signal has a path").to_string();
    let (code, r): (u32, Results) = m.body().deserialize().expect("Response's body is (u a{sv})");
    Some((path, code, r))
}

pub async fn response(s: &mut MessageStream) -> (String, u32, Results) {
    response_within(s, Duration::from_secs(10)).await.expect("a Response within 10 s")
}

pub type Opts<'a> = HashMap<&'static str, Variant<'a>>;

/// Calls a FileChooser method: the Request's path, or the error's D-Bus name and text.
pub async fn ask(c: &Connection, method: &str, parent: &str, opts: Opts<'_>) -> Result<String, (String, String)> {
    match c.call_method(Some(NAME), PATH, Some(FC), method, &(parent, "Titel", opts)).await {
        Ok(m) => Ok(m.body().deserialize::<OwnedObjectPath>().expect("a handle").to_string()),
        Err(zbus::Error::MethodError(n, t, _)) => Err((n.to_string(), t.unwrap_or_default())),
        Err(e) => panic!("{method}: not a D-Bus error: {e}"),
    }
}

pub fn uris(r: &Results) -> Vec<String> {
    Vec::<String>::try_from(r.get("uris").expect("uris in the results").try_clone().unwrap()).expect("uris are strings")
}

/// The error name of any call.
pub fn error_name(r: zbus::Result<zbus::Message>) -> Option<String> {
    match r {
        Ok(_) => None,
        Err(zbus::Error::MethodError(n, _, _)) => Some(n.to_string()),
        Err(zbus::Error::FDO(f)) => Some(zbus::DBusError::name(&*f).to_string()),
        Err(e) => Some(format!("other: {e}")),
    }
}

pub fn block<F: std::future::Future>(f: F) -> F::Output {
    zruntime::block_on(f)
}
