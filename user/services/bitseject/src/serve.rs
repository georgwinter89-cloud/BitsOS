//! The service init starts as root: the socket; the peer's first check on the accept thread (a stranger is answered
//! there and gets no thread), then one thread per file view's connection, one request each.

use crate::peer::{self, ProcFs, Seen, Socket};
use crate::target::{self, Bad};
use crate::{Answer, KERNEL, REQUEST_MAX, SOCKET, request, say};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;
use svcevents::{Events, Level, q};
use uapi::errno::{EALREADY, EBUSY, EINVAL, EIO, ENODEV, ENOENT, EPERM};

/// How long a peer may take to send its one line (the file view sends it at once).
const REQUEST_WAIT: Duration = Duration::from_secs(10);

/// What the kernel answered to an eject, in the person's words (errno as fs_fat::media::eject gives them).
pub fn kernel_answer(r: std::io::Result<()>) -> Answer {
    match r.map_err(|e| e.raw_os_error().map(i64::from)) {
        Ok(()) => Answer::yes(say::SAFE),
        Err(Some(EBUSY)) => Answer::no(say::BUSY),
        Err(Some(EALREADY)) => Answer::no(say::ALREADY),
        Err(Some(EIO)) => Answer::no(say::UNSAFE),
        Err(Some(ENODEV)) => Answer::no(say::GONE),
        // ENOENT: no stick of the kernel's there (any more). EPERM: the kernel's own check found no plain USB stick
        // (the boot stick, an internal disk). EINVAL: the attribute or the unmount did not take the path (not
        // UTF-8, no mount). All three mean the same to the person: nothing there BitsOS may eject.
        Err(Some(ENOENT | EPERM | EINVAL)) => Answer::no(say::NOT_A_STICK),
        Err(e) => Answer::no(&format!("Auswerfen ging nicht (Fehler {}).", e.unwrap_or(0))),
    }
}

/// The answer to one request of the file view: the target checked against the mount table and the kernel's sticks,
/// then `eject` (the kernel's attribute in the service).
pub fn answer(line: &str, mountinfo: &[u8], sticks: &str, eject: &dyn Fn(&str) -> std::io::Result<()>) -> (Answer, String) {
    let Some(path) = request(line) else { return (Answer::no(say::NOT_UNDERSTOOD), "request=?".into()) };
    let mounts = match laufwerke::parse_mountinfo(mountinfo) {
        Ok(m) => m,
        Err((n, why)) => return (Answer::no(&format!("Die Liste der eingehängten Laufwerke ist nicht lesbar (Zeile {n}: {why}).")), format!("path={} mountinfo_line={n}", q(path))),
    };
    if let Err(b) = target::check(path, &mounts, sticks) {
        let why = match b {
            Bad::NotBelowMedia => "not_below_media",
            Bad::NotMounted => "not_mounted",
            Bad::NotAStick => "not_a_stick",
        };
        return (Answer::no(say::NOT_A_STICK), format!("path={} refused={why}", q(path)));
    }
    let r = eject(path);
    let fields = format!("path={} errno={}", q(path), r.as_ref().err().and_then(std::io::Error::raw_os_error).unwrap_or(0));
    (kernel_answer(r), fields)
}

/// Writes the mount point `point` to the kernel's eject attribute `attr` (`KERNEL` in the service); the kernel's
/// errno comes back as the error.
pub fn write_kernel(attr: &Path, point: &str) -> std::io::Result<()> {
    std::fs::OpenOptions::new().write(true).open(attr)?.write_all(point.as_bytes())
}

/// One answer line to the peer; a peer that left is logged.
fn reply(stream: &UnixStream, pid: u32, a: &Answer, ev: &Events) {
    let mut s = stream;
    if let Err(e) = s.write_all(format!("{}\n", a.line()).as_bytes()) {
        ev.emit(Level::Warn, "answer.lost", &format!("pid={pid} error={}", q(&e.to_string())));
    }
}

fn refuse(stream: &UnixStream, pid: u32, r: &peer::Refused, ev: &Events) {
    ev.emit(Level::Warn, "refused", &format!("pid={pid} why={}", q(&r.why())));
    reply(stream, pid, &Answer::no(say::NOT_YOU), ev);
}

/// The accept thread's part of a connection: the peer as the kernel's memory tells it. A stranger is answered
/// here (one short line into an empty socket buffer, which does not wait) and the connection ends.
pub fn accepted(stream: &UnixStream, ev: &Events) -> Option<Seen> {
    match peer::seen(stream, &ProcFs) {
        Ok(s) => Some(s),
        Err(r) => {
            refuse(stream, stream.cred().map_or(0, |(p, _)| p), &r, ev);
            None
        }
    }
}

/// One connection of a peer `accepted` let through, on its own thread: its program checked against the file
/// system, then its request and the answer line.
pub fn one(stream: UnixStream, seen: Seen, ev: &Events) {
    let pid = seen.pid;
    let reply = |a: &Answer| reply(&stream, pid, a, ev);
    if let Err(r) = seen.settle(&usys::label::on_disk) {
        refuse(&stream, pid, &r, ev);
        return;
    }
    if let Err(e) = stream.set_read_timeout(Some(REQUEST_WAIT)) {
        ev.emit(Level::Warn, "socket.timeout", &format!("pid={pid} error={}", q(&e.to_string())));
        return;
    }
    let mut line = String::new();
    if let Err(e) = BufReader::new((&stream).take(REQUEST_MAX as u64)).read_line(&mut line) {
        ev.emit(Level::Info, "request.unread", &format!("pid={pid} error={}", q(&e.to_string())));
        return;
    }
    let unread = |what: &str, e: std::io::Error| {
        ev.emit(Level::Error, "kernel.unread", &format!("pid={pid} file={what} error={}", q(&e.to_string())));
        reply(&Answer::no(&format!("Die Liste der Sticks ist nicht lesbar ({e}).")));
    };
    let mountinfo = match std::fs::read("/proc/self/mountinfo") {
        Ok(m) => m,
        Err(e) => return unread("/proc/self/mountinfo", e),
    };
    let sticks = match std::fs::read_to_string(KERNEL) {
        Ok(s) => s,
        Err(e) => return unread(KERNEL, e),
    };
    let (a, fields) = answer(&line, &mountinfo, &sticks, &|p| write_kernel(Path::new(KERNEL), p));
    ev.emit(if a.ok { Level::Info } else { Level::Warn }, if a.ok { "ejected" } else { "not_ejected" }, &format!("pid={pid} {fields}"));
    reply(&a);
}


/// `bitseject serve`: Err only when the socket cannot be set up (init restarts it with a back-off).
pub fn serve() -> i32 {
    let ev = Events::system("bitseject");
    let path = Path::new(SOCKET);
    if let Err(e) = svcevents::sockfile::clear_stale(path, "bitseject") {
        ev.emit(Level::Error, "socket.taken", &format!("error={}", q(&e)));
        return 1;
    }
    let listener = match UnixListener::bind(path) {
        Ok(l) => l,
        Err(e) => {
            ev.emit(Level::Error, "socket.bind", &format!("path={} error={}", q(SOCKET), q(&e.to_string())));
            return 1;
        }
    };
    // The person's file view connects; who may ask is decided per connection.
    if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666)) {
        ev.emit(Level::Error, "socket.mode", &format!("path={} error={}", q(SOCKET), q(&e.to_string())));
        return 1;
    }
    ev.emit(Level::Info, "ready", &format!("socket={}", q(SOCKET)));
    for c in listener.incoming() {
        match c {
            Ok(s) => {
                let Some(seen) = accepted(&s, &ev) else { continue };
                let e = ev.clone();
                if let Err(err) = std::thread::Builder::new().name("bitseject-ask".into()).spawn(move || one(s, seen, &e)) {
                    ev.emit(Level::Warn, "thread", &format!("error={}", q(&err.to_string())));
                }
            }
            Err(e) => ev.emit(Level::Warn, "accept", &format!("error={}", q(&e.to_string()))),
        }
    }
    0
}
