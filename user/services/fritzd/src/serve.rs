//! The socket `$XDG_RUNTIME_DIR/fritz.sock` (init gives /run/user/1000): one thread per connection, only uid
//! 1000 served (the kernel's peer credentials), every request handed to the one loop that owns the state
//! (`run.rs`). A watch stays open and gets every state line the loop sends.

use crate::proto::{self, Line, Request};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use svcevents::{Events, Level, q};
use usys::label::peer::Socket;

/// Georg's uid, the only one served (init starts fritzd as this user).
pub const PERSON: u32 = 1000;
/// The longest request line (they are a few dozen bytes).
const LINE_MAX: u64 = 4096;

/// What the connections and the helpers tell the loop.
pub enum Msg {
    Req(Request, Sender<String>),
    Watch(Sender<String>),
    Settings,
    Term,
}

pub fn socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| format!("/run/user/{PERSON}"));
    Path::new(&dir).join("fritz.sock")
}

/// Binds `path` (a stale socket of an earlier run goes) and serves it on a thread of its own.
pub fn listen(path: &Path, ev: Events, tx: Sender<Msg>) -> Result<(), String> {
    svcevents::sockfile::clear_stale(path, "fritzd")?;
    let l = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    std::thread::Builder::new()
        .name("fritz-listen".into())
        .spawn(move || {
            for c in l.incoming() {
                match c {
                    Ok(s) => {
                        let (ev2, tx2) = (ev.clone(), tx.clone());
                        if let Err(e) =
                            std::thread::Builder::new().name("fritz-conn".into()).spawn(move || conn(s, &ev2, &tx2))
                        {
                            ev.emit(Level::Warn, "conn.thread_failed", &format!("error={}", q(&e.to_string())));
                        }
                    }
                    Err(e) => ev.emit_once(Level::Warn, "accept.failed", &format!("error={}", q(&e.to_string()))),
                }
            }
        })
        .map_err(|e| format!("the listener's thread: {e}"))?;
    Ok(())
}

/// Whether the peer is Georg's uid; Err names who it is for the event.
pub fn admit(s: &UnixStream) -> Result<(), String> {
    match s.cred() {
        Some((_, PERSON)) => Ok(()),
        Some((pid, uid)) => Err(format!("pid={pid} uid={uid}")),
        None => Err("no peer credentials".into()),
    }
}

fn conn(s: UnixStream, ev: &Events, tx: &Sender<Msg>) {
    let Ok(mut w) = s.try_clone() else {
        ev.emit(Level::Warn, "conn.clone_failed", "");
        return;
    };
    if let Err(who) = admit(&s) {
        ev.emit(Level::Warn, "peer.refused", &who);
        if let Err(e) = writeln!(w, "{}", proto::error("Die Fernseher-Sperre bedient nur Georgs Benutzer")) {
            ev.emit(Level::Info, "peer.gone", &format!("error={}", q(&e.to_string())));
        }
        return;
    }
    let mut rd = BufReader::new(s);
    loop {
        let mut line = String::new();
        match (&mut rd).take(LINE_MAX).read_line(&mut line) {
            Ok(0) => return,
            Ok(_) if !line.ends_with('\n') => {
                // Longer than any request, or cut by the peer's end: answered and closed.
                if let Err(e) = writeln!(w, "{}", proto::error("Die Anfrage ist zu lang oder unvollständig")) {
                    ev.emit(Level::Info, "peer.gone", &format!("error={}", q(&e.to_string())));
                }
                return;
            }
            Ok(_) => {}
            Err(e) => {
                ev.emit(Level::Info, "peer.gone", &format!("error={}", q(&e.to_string())));
                return;
            }
        }
        let parsed = match proto::parse(&line) {
            Ok(l) => l,
            Err(t) => {
                if writeln!(w, "{}", proto::error(&t)).is_err() {
                    return;
                }
                continue;
            }
        };
        let (rtx, rrx) = mpsc::channel();
        let msg = match parsed {
            Line::Watch => Msg::Watch(rtx),
            Line::Req(r) => Msg::Req(r, rtx),
        };
        let watch = matches!(msg, Msg::Watch(_));
        if tx.send(msg).is_err() {
            // The loop has ended (shutdown): nothing more is served.
            return;
        }
        if watch {
            return watching(w, &rrx);
        }
        let answer = match rrx.recv() {
            Ok(a) => a,
            Err(_) => return,
        };
        if writeln!(w, "{answer}").is_err() {
            return;
        }
    }
}

/// A watch: every line the loop sends, until a write fails (the peer has gone; the loop drops its sender at a
/// later change) or the loop ends. It waits without a timer, so an idle fritzd sleeps; what a watcher sends
/// further is not read as requests.
fn watching(mut w: UnixStream, rx: &Receiver<String>) {
    for line in rx.iter() {
        if writeln!(w, "{line}").is_err() {
            return;
        }
    }
}
