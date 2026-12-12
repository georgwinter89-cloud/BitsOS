#![allow(dead_code, reason = "each test binary that includes this module uses a part of it")]

use settingsd::change::Who;
use settingsd::events::Events;
use settingsd::json::{Json, parse};
use settingsd::peer::{self, Peer, Source};
use settingsd::proto::{self, Reply};
use settingsd::registry::Registry;
use settingsd::server::Shared;
use settingsd::store::Paths;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Env {
    pub root: PathBuf,
    pub paths: Paths,
}

impl Env {
    /// A fresh tree under the target dir: `stick/` (= \BITSOS2\, made when `stick`), `fb/`, `sys/`.
    pub fn new(name: &str, stick: bool) -> Env {
        let base = std::env::var_os("CARGO_TARGET_TMPDIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let root = base.join(format!("cl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sys")).unwrap();
        if stick {
            std::fs::create_dir_all(root.join("stick")).unwrap();
        }
        let paths = Paths {
            stick: root.join("stick"),
            fallback: root.join("fb"),
            sys: root.join("sys"),
            socket: root.join("settings.sock"),
        };
        Env { root, paths }
    }

    pub fn open(&self) -> (Registry, Arc<Mutex<Vec<String>>>) {
        let (ev, cap) = Events::capture("settingsd");
        let mut r = Registry::open(self.paths.clone(), ev, Duration::from_millis(500));
        r.set_system_dir(BIN);
        (r, cap)
    }

    pub fn stick_file(&self, name: &str) -> String {
        std::fs::read_to_string(self.paths.stick.join(name)).unwrap_or_default()
    }
    pub fn fb_file(&self, name: &str) -> String {
        std::fs::read_to_string(self.paths.fallback.join(name)).unwrap_or_default()
    }
}

pub fn mkfifo(p: &std::path::Path) {
    assert!(std::process::Command::new("mkfifo").arg(p).status().unwrap().success());
}

/// Calls `f` until it is true or `secs` pass.
pub fn until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + Duration::from_secs(secs);
    while std::time::Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

pub const WHO: Who<'static> = Who { source: "test", confirmed: false, asker: None };

pub fn s(v: &str) -> Json {
    Json::from(v)
}

/// Where the registries of these tests take the system's programs to live.
pub const BIN: &str = "/bitsos/bin";

/// The system program `name`, run by the desktop user.
pub fn prog(name: &str) -> Peer {
    Peer::program(1000, &format!("{BIN}/{name}"))
}

pub fn value(r: &Registry, key: &str) -> Json {
    r.get(key, None, &peer::INSIDE).unwrap().get("value").cloned().unwrap()
}

/// The session's compositor on BitsOS: the kernel names pid 412 as the holder of the screen
/// (`holder=412` in the tests' holder file).
pub fn compositor() -> Peer {
    Peer { pid: 412, uid: Some(1000), exe: Some("/boot/BITSOS2/bin/bitscomp".into()), by: Source::Kernel, mcp_run: Some(false) }
}

/// One request through the protocol, as `peer` (no socket).
pub fn ask(shared: &Shared, peer: &Peer, line: &str) -> Json {
    match proto::handle(shared, peer, line) {
        Reply::Line(l) => parse(&l).unwrap(),
        Reply::Watch(_) => panic!("watch"),
    }
}

/// The real daemon on `env`'s places; its events go to `daemon.err` (appended, so a restart keeps the first
/// run's). Killed when dropped.
pub struct Daemon {
    child: Child,
    err: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Daemon {
    pub fn events(&self) -> String {
        std::fs::read_to_string(&self.err).unwrap_or_default()
    }
}

/// Starts the daemon with `args` beside its places (`--no-mcp`, `--deadline-ms 1000`, `--mcp-socket PATH`).
pub fn spawn(env: &Env, args: &[&str]) -> Daemon {
    let p = &env.paths;
    let err = env.root.join("daemon.err");
    let log = std::fs::OpenOptions::new().create(true).append(true).open(&err).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_settingsd"))
        .arg("serve")
        .args(args)
        .args([&"--stick".into(), &p.stick, &"--fallback".into(), &p.fallback, &"--sys".into(), &p.sys, &"--socket".into(), &p.socket])
        .stderr(log)
        .spawn()
        .unwrap();
    Daemon { child, err }
}

/// [`spawn`], returning once the socket takes connections.
pub fn start(env: &Env, args: &[&str]) -> Daemon {
    let d = spawn(env, args);
    let end = Instant::now() + Duration::from_secs(10);
    while UnixStream::connect(&env.paths.socket).is_err() {
        assert!(Instant::now() < end, "settingsd did not listen");
        std::thread::sleep(Duration::from_millis(20));
    }
    d
}

/// One request from this test binary over the daemon's socket.
pub fn me(env: &Env, line: &str) -> Json {
    let mut w = UnixStream::connect(&env.paths.socket).unwrap();
    w.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    writeln!(w, "{line}").unwrap();
    let mut a = String::new();
    BufReader::new(w).read_line(&mut a).unwrap();
    parse(a.trim()).unwrap_or_else(|e| panic!("{e}: {a:?}"))
}
