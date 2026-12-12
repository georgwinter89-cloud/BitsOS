//! The fake box with the TV and one other device, and fritzd's core started against it in a folder of the test.

use crate::certs::certs;
use fritz_fakebox::{BoxState, Dev, FakeBox};
use fritzd::core::{Config, Core, Now};
use fritzd::grant::Store;
use fritzd::tr64::Login;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use svcevents::Events;

pub const TV: &str = "AA:BB:CC:00:11:22";
pub const TV_IP: &str = "192.168.100.30";
/// The box's other device (a laptop).
pub const OTHER: &str = "AA:BB:CC:00:11:33";
pub const T0: i64 = 1_800_000_000;

pub fn devs() -> Vec<Dev> {
    vec![
        Dev { name: "Fernseher".into(), mac: TV.into(), ip: TV_IP.into(), active: true, disallow: false },
        Dev { name: "Laptop".into(), mac: OTHER.into(), ip: "192.168.100.31".into(), active: false, disallow: false },
    ]
}

pub fn fake() -> FakeBox {
    let (a, _) = certs();
    FakeBox::start("127.0.0.1:0", "127.0.0.1:0", &a.cert, &a.key, BoxState::new("bitsos", "geheim", devs()), None)
}

/// A folder of its own per test.
pub fn dir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fritzd-{name}-{}", std::process::id()));
    if d.exists() {
        std::fs::remove_dir_all(&d).unwrap();
    }
    d
}

pub fn cfg(pass: &str) -> Config {
    Config { login: Some(Login { user: "bitsos".into(), password: pass.into() }), tv: Some(TV.into()), problem: None }
}

/// A time `s` seconds after the test's start, on both clocks.
pub struct Clock(Instant);

impl Clock {
    pub fn new() -> Clock {
        Clock(Instant::now())
    }
    pub fn at(&self, s: u64) -> Now {
        Now { wall: T0 + s as i64, mono: self.0 + Duration::from_secs(s) }
    }
}

/// fritzd's core against `fake`, its fritz.state in `dir`, its events captured.
pub fn start(fake: &FakeBox, dir: &PathBuf, cfg: Config, now: Now) -> (Core, Arc<Mutex<Vec<String>>>) {
    let (ev, lines) = Events::capture("fritzd");
    let at = fake.http;
    (Core::start(ev, Store::open(dir), Box::new(move || Ok(at)), cfg, now), lines)
}

/// The DisallowWANAccessByIP calls the box got.
pub fn changes(fake: &FakeBox) -> Vec<String> {
    fake.calls().into_iter().filter(|c| c.starts_with("DisallowWANAccessByIP")).collect()
}

pub fn file(dir: &PathBuf) -> String {
    std::fs::read_to_string(dir.join("fritz.state")).unwrap_or_default()
}
