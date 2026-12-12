//! The control socket (`crate::SOCKET`, root only): one JSON request per line, one answer per line. bitspkg's
//! hook (PK-2) calls it at every install and removal:
//!
//! - `{"op":"install","name":N}`: the package's keys and rules (again: idempotent);
//! - `{"op":"forget","name":N,"keep":bool}`: its rules leave the kernel, its keys settingsd (`keep`:
//!   `--keep-data`, the values stay);
//!
//! Answers: `{"ok":true}` or `{"ok":false,"error":"..."}`. A caller that is not root is refused (SO_PEERCRED).

use crate::core::Permd;
use bitsinstall::log;
use settingsd::json::{self, Json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::time::Duration;

/// A request line is at most this long (a package name is at most 64 bytes).
const LINE_MAX: u64 = 4096;
/// A caller that sends nothing for this long is dropped (B4).
const IDLE: Duration = Duration::from_secs(10);

/// One request's answer (also what the tests call).
pub fn handle(p: &Permd, line: &str) -> Json {
    let r = (|| -> Result<(), String> {
        let j = json::parse(line).map_err(|e| format!("not JSON: {e}"))?;
        let name = j.str("name").ok_or("name missing")?;
        bitspkg::names::check_name(name).map_err(|e| format!("name: {e}"))?;
        match j.str("op") {
            Some("install") => p.install(name),
            Some("forget") => p.forget(name, j.get("keep").and_then(Json::as_bool).ok_or("keep missing (true or false)")?),
            _ => Err(String::from("op is install or forget")),
        }
    })();
    match r {
        Ok(()) => Json::obj().with("ok", true),
        Err(e) => Json::obj().with("ok", false).with("error", e.as_str()),
    }
}

/// Takes callers from `l` in a thread of its own, each on its own thread.
pub fn serve(p: Arc<Permd>, l: UnixListener) -> std::io::Result<()> {
    std::thread::Builder::new().name("permd-control".into()).spawn(move || {
        for s in l.incoming() {
            match s {
                Ok(s) => {
                    let p = p.clone();
                    if let Err(e) = std::thread::Builder::new().name("permd-caller".into()).spawn(move || caller(&p, s)) {
                        log::warn(&format!("control: no thread for a caller ({e})"));
                    }
                }
                Err(e) => {
                    log::warn(&format!("control socket: accept: {e}"));
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    })?;
    Ok(())
}

fn caller(p: &Permd, s: UnixStream) {
    let who = match usys::peer_cred(s.as_raw_fd() as usize) {
        Ok((pid, 0, _)) => pid,
        Ok((pid, uid, _)) => {
            log::warn(&format!("control: pid {pid} (uid {uid}) refused: root only"));
            return;
        }
        Err(e) => {
            log::warn(&format!("control: SO_PEERCRED: errno {}", e.0));
            return;
        }
    };
    if let Err(e) = s.set_read_timeout(Some(IDLE)).and_then(|()| s.set_write_timeout(Some(IDLE))) {
        log::warn(&format!("control: pid {who}: no deadline ({e})"));
        return;
    }
    let mut w = match s.try_clone() {
        Ok(w) => w,
        Err(e) => {
            log::warn(&format!("control: pid {who}: {e}"));
            return;
        }
    };
    let mut r = BufReader::new(s.take(LINE_MAX));
    let mut line = String::new();
    match r.read_line(&mut line) {
        Ok(0) => return,
        Ok(_) if !line.ends_with('\n') => {
            log::warn(&format!("control: pid {who}: a request without its end (over {LINE_MAX} bytes or cut)"));
            return;
        }
        Ok(_) => {}
        Err(e) => {
            log::warn(&format!("control: pid {who}: {e}"));
            return;
        }
    }
    let a = handle(p, line.trim_end());
    log::info(&format!("control: pid {who}: {} -> {}", line.trim_end(), a.to_text()));
    if let Err(e) = writeln!(w, "{}", a.to_text()) {
        log::warn(&format!("control: pid {who}: the answer was not taken ({e})"));
    }
}
