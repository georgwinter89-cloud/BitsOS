//! Wave 70 (TB): bitscomp's link to fritzd (plan/spec/tv-block.md 4.1 and 4.4). A thread connects to `SOCKET`,
//! sends `watch` and hands every state line to the main loop over a calloop channel; when fritzd goes, the main
//! loop hears `Down` (the item goes) and the thread connects again with install_link's back-off. A second thread
//! sends each command (`block`, `free`, `devices`, `probe`, `trust`, `looking`) on a connection of its own and
//! hands the answer back, so a slow box never holds the main loop (B4) and an answer never mixes with the watch's
//! lines. Both take a peer only when the kernel's record names `/bin/fritzd` running as uid 1000: on Linux, which
//! keeps no such record, no peer is taken.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mcpreg::Json;
use smithay::reexports::calloop::LoopHandle;
use smithay::reexports::calloop::channel::{self, Sender};

use crate::install_link::{BACKOFF_MIN, HEALTHY_AFTER, next_backoff};
use crate::state::App;
use crate::tv;

pub const SOCKET: &str = "/run/user/1000/fritz.sock";
pub const FRITZD: &str = "/bin/fritzd";
/// fritzd runs as Georg (init's `Some(PERSON)`).
const PERSON: u32 = 1000;
/// The longest line taken from fritzd (a state line is a few hundred bytes; a host list some kilobytes).
pub const LINE_MAX: u64 = 1 << 20;
/// A command's whole answer at most this long: fritzd talks to the box (TR-064 over HTTPS on the LAN, a block read
/// back, the host list fetched for `devices`) before it answers.
const ANSWER_WAIT: Duration = Duration::from_secs(20);
const WRITE_WAIT: Duration = Duration::from_secs(2);

/// The commands bitscomp sends besides `watch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Block,
    Free,
    Devices,
    Probe,
    Trust,
    /// The bar's list is open: fritzd polls the box every 5 s for a while.
    Looking,
}

impl Op {
    pub fn word(self) -> &'static str {
        match self {
            Op::Block => "block",
            Op::Free => "free",
            Op::Devices => "devices",
            Op::Probe => "probe",
            Op::Trust => "trust",
            Op::Looking => "looking",
        }
    }
}

/// A command for the command thread: what it is and its request line.
#[derive(Clone, Debug, PartialEq)]
pub struct Cmd {
    pub op: Op,
    pub line: String,
}

/// What the threads hand the main loop; `u64` is the watch connection's number (a later one makes an older stale).
#[derive(Debug)]
pub enum Msg {
    Up(u64),
    /// A state line, or why a line was not taken.
    Line(u64, Result<tv::State, String>),
    Down(u64, String),
    /// A command's answer, or fritzd's (or the link's) plain German reason.
    Answer(Op, Result<Json, String>),
}

/// Whether the peer is fritzd: `/bin/fritzd` by the kernel's record, as uid 1000.
pub fn judge(
    cred: Option<(i32, u32)>,
    label: Option<&[u8]>,
    at: impl FnOnce(&str) -> Option<(u64, u64)>,
) -> Result<u32, String> {
    crate::clients::program_peer(cred, PERSON, label, at, FRITZD)
}

/// A connection to `path` whose peer is fritzd.
fn connect(path: &Path) -> Result<UnixStream, String> {
    let s = UnixStream::connect(path).map_err(|e| format!("not reachable at {}: {e}", path.display()))?;
    judge(crate::clients::peer_cred(&s), crate::clients::peer_label(&s).as_deref(), usys::label::on_disk)
        .map_err(|e| format!("peer refused: {e}"))?;
    Ok(s)
}

/// Starts both threads for `path`; the command thread's sender is returned.
pub fn start(handle: &LoopHandle<'static, App>, path: PathBuf) -> Result<mpsc::Sender<Cmd>, String> {
    let (tx, rx) = channel::channel::<Msg>();
    handle
        .insert_source(rx, |ev, _, app| {
            if let channel::Event::Msg(m) = ev {
                app.tv_msg(m);
            }
        })
        .map_err(|e| format!("fritz channel: {e}"))?;
    let (ctx, crx) = mpsc::channel::<Cmd>();
    let (watch_tx, watch_path) = (tx.clone(), path.clone());
    std::thread::Builder::new()
        .name("bitscomp-fritz".into())
        .spawn(move || run(&watch_path, &watch_tx))
        .map_err(|e| format!("fritz thread: {e}"))?;
    std::thread::Builder::new()
        .name("bitscomp-fritz-cmd".into())
        .spawn(move || commands(&path, &crx, &tx))
        .map_err(|e| format!("fritz command thread: {e}"))?;
    Ok(ctx)
}

/// The watch thread: connect, watch, and again after every end, slower while fritzd is not there or drops the
/// link at once. It ends when the main loop is gone.
pub(crate) fn run(path: &Path, tx: &Sender<Msg>) {
    let (mut backoff, mut last, mut n) = (BACKOFF_MIN, String::new(), 0u64);
    loop {
        let (why, healthy) = match connect(path) {
            Err(e) => (e, false),
            Ok(s) => {
                n += 1;
                let began = Instant::now();
                let Ok(why) = session(s, n, tx) else { return };
                if tx.send(Msg::Down(n, why.clone())).is_err() {
                    return;
                }
                (why, began.elapsed() >= HEALTHY_AFTER)
            }
        };
        // The same failure again is not written again (the journal keeps the first and every change).
        if why != last {
            eprintln!("bitscomp: fritz: {why} (retrying)");
            last = why;
        }
        backoff = next_backoff(backoff, healthy);
        std::thread::sleep(backoff);
    }
}

/// The main loop is gone.
pub(crate) struct Stop;

/// One watch connection: `watch`, then its lines until it ends; Ok(why it ended).
pub(crate) fn session(s: UnixStream, n: u64, tx: &Sender<Msg>) -> Result<String, Stop> {
    let mut w = &s;
    crate::report::socket_option("fritz link", s.set_write_timeout(Some(WRITE_WAIT)));
    if let Err(e) = w.write_all(tv::request("watch").as_bytes()) {
        return Ok(format!("watch not sent: {e}"));
    }
    tx.send(Msg::Up(n)).map_err(|_| Stop)?;
    let mut r = BufReader::new(&s);
    loop {
        let mut v = Vec::new();
        match (&mut r).take(LINE_MAX).read_until(b'\n', &mut v) {
            Ok(0) => return Ok("closed the connection".into()),
            Ok(_) if v.last() != Some(&b'\n') => {
                return Ok(if v.len() as u64 >= LINE_MAX {
                    format!("sent a line over {LINE_MAX} bytes")
                } else {
                    "closed the connection in a line".into()
                });
            }
            Ok(_) => tx.send(Msg::Line(n, tv::parse_state(&String::from_utf8_lossy(&v)))).map_err(|_| Stop)?,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Ok(format!("read: {e}")),
        }
    }
}

/// The command thread: one connection per command, its answer to the main loop.
fn commands(path: &Path, rx: &mpsc::Receiver<Cmd>, tx: &Sender<Msg>) {
    while let Ok(c) = rx.recv() {
        let answer = ask(path, &c.line).map_err(|(log, german)| {
            eprintln!("bitscomp: fritz: {} failed: {log}", c.op.word());
            german
        });
        if tx.send(Msg::Answer(c.op, answer)).is_err() {
            return;
        }
    }
}

/// One request and its answer; Err((what the journal gets, what Georg reads)).
fn ask(path: &Path, line: &str) -> Result<Json, (String, String)> {
    let s = connect(path).map_err(|e| (e, NOT_THERE.into()))?;
    let late = |e: String| (e, NO_ANSWER.to_string());
    s.set_write_timeout(Some(WRITE_WAIT)).map_err(|e| late(e.to_string()))?;
    (&s).write_all(line.as_bytes()).map_err(|e| late(e.to_string()))?;
    let mut r = BufReader::new(crate::sofa_music::Until { s: &s, end: Instant::now() + ANSWER_WAIT });
    let j = crate::sofa_music::line(&mut r).map_err(late)?;
    tv::answer(&j).map_err(|e| (e.clone(), e))
}

pub const NOT_THERE: &str = "Der Fritzbox-Dienst läuft nicht.";
pub const NO_ANSWER: &str = "Der Fritzbox-Dienst antwortet nicht.";

#[cfg(test)]
#[path = "tv_link_tests.rs"]
mod tests;
