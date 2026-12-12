//! fritzd serve: the service init starts as Georg (plan/spec/tv-block.md 4.1).
//! fritzd ask JSON: one request to the running service, its first answer line on stdout (exit 0 for "ok":true);
//! for the console and for the desk's check over MCP.

use fritzd::core::{Core, Now};
use fritzd::grant::Store;
use fritzd::serve::{self, Msg};
use fritzd::{address, run, settings};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;
use svcevents::{Events, Level, q};

const SIGINT: u32 = 2;
const SIGTERM: u32 = 15;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["serve"] => serve_main(),
        ["ask", req] => ask(req),
        _ => {
            eprintln!("usage: fritzd serve | fritzd ask '{{\"op\":\"watch\"}}'");
            2
        }
    };
    std::process::exit(code);
}

/// fritzd's own folder: `$XDG_STATE_HOME/fritzd`, else `$HOME/.local/state/fritzd`.
fn state_dir() -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("XDG_STATE_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(d).join("fritzd"));
    }
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).ok_or("neither XDG_STATE_HOME nor HOME is set")?;
    Ok(PathBuf::from(home).join(".local/state/fritzd"))
}

/// SIGTERM and SIGINT, blocked before any thread starts (threads inherit the mask), read from a signalfd. The
/// thread sleeps in poll(2) until one is there (the signalfd is non-blocking, so a read alone would not wait).
fn signals(ev: &Events, tx: Sender<Msg>) -> Result<(), String> {
    let fd = usys::perf::block_into_signalfd(1 << (SIGTERM - 1) | 1 << (SIGINT - 1))
        .map_err(|e| format!("signalfd: errno {}", e.0))?;
    let ev = ev.clone();
    std::thread::Builder::new()
        .name("fritz-signals".into())
        .spawn(move || {
            loop {
                let mut p = [usys::PollFd { fd: fd as i32, events: usys::POLLIN, revents: 0 }];
                match usys::poll(&mut p, -1) {
                    Ok(_) | Err(usys::EINTR) => {}
                    Err(e) => {
                        ev.emit(Level::Error, "signal.wait_failed", &format!("errno={}", e.0));
                        return;
                    }
                }
                match usys::power::read_signal(fd) {
                    Ok(Some(s)) => {
                        ev.emit(Level::Info, "signal", &format!("signo={} pid={}", s.signo, s.pid));
                        if tx.send(Msg::Term).is_err() {
                            return;
                        }
                    }
                    // Woken without a whole signal (EINTR, or another reader): wait again.
                    Ok(None) => {}
                    Err(e) => {
                        ev.emit(Level::Error, "signal.read_failed", &format!("errno={}", e.0));
                        return;
                    }
                }
            }
        })
        .map(|_| ())
        .map_err(|e| format!("the signal thread: {e}"))
}

/// Watches the settings and asks the loop to read them anew after each change; reconnects with a growing pause.
fn settings_watch(ev: &Events, sock: String, tx: Sender<Msg>) -> Result<(), String> {
    let ev = ev.clone();
    std::thread::Builder::new()
        .name("fritz-settings".into())
        .spawn(move || {
            let mut pause = Duration::from_secs(1);
            loop {
                let sent = || {
                    if tx.send(Msg::Settings).is_err() {
                        // The loop has ended: fritzd is stopping and main ends the process.
                    }
                };
                if let Err(e) = settings::watch(&sock, &sent) {
                    ev.emit_once(Level::Warn, "settings.watch_ended", &format!("error={}", q(&e)));
                }
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_secs(60));
            }
        })
        .map(|_| ())
        .map_err(|e| format!("the settings thread: {e}"))
}

fn serve_main() -> i32 {
    let ev = Events::system("fritzd");
    let (tx, rx) = mpsc::channel();
    if let Err(e) = signals(&ev, tx.clone()) {
        ev.emit(Level::Error, "start.failed", &format!("error={}", q(&e)));
        return 1;
    }
    let sock = settings::socket();
    let store = state_dir().and_then(|d| Store::open(&d));
    if let Err(e) = &store {
        ev.emit(Level::Error, "state.no_folder", &format!("error={}; free times are refused", q(e)));
    }
    let cfg = settings::read(&sock);
    let core = Core::start(ev.clone(), store, Box::new(address::locate), cfg, Now::real());
    let path = serve::socket_path();
    if let Err(e) = serve::listen(&path, ev.clone(), tx.clone()) {
        ev.emit(Level::Error, "start.failed", &format!("error={}", q(&e)));
        return 1;
    }
    if let Err(e) = settings_watch(&ev, sock.clone(), tx.clone()) {
        ev.emit(Level::Error, "start.failed", &format!("error={}", q(&e)));
        return 1;
    }
    drop(tx);
    ev.emit(Level::Info, "serving", &format!("socket={}", q(&path.to_string_lossy())));
    run::run(core, rx, &|| settings::read(&sock));
    svcevents::sockfile::remove(&ev, &path);
    ev.emit(Level::Info, "stopped", "");
    0
}

fn ask(req: &str) -> i32 {
    let path = serve::socket_path();
    let s = match std::os::unix::net::UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("fritzd: {}: {e}", path.display());
            return 2;
        }
    };
    let mut line = String::new();
    let r = s
        .try_clone()
        .and_then(|mut w| writeln!(w, "{}", req.trim()))
        .and_then(|()| BufReader::new(s).read_line(&mut line));
    if let Err(e) = r {
        eprintln!("fritzd: {}: {e}", path.display());
        return 2;
    }
    println!("{}", line.trim_end());
    let ok = mcpreg::Json::parse(line.trim())
        .ok()
        .and_then(|j| j.get("ok").and_then(mcpreg::Json::as_bool).or(j.get("state").map(|_| true)));
    if ok == Some(true) { 0 } else { 1 }
}
