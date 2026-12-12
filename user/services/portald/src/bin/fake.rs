//! portald-fake: bitscomp's end of the dialog line for the tests (host and QEMU). It listens at SOCKET and answers
//! the n-th request by the n-th ANSWER (the last one again for any after it):
//!   json:LINE  that answer line at once      hang  no answer; says when portald closes the line
//!   vanish     closes without an answer
//! Each request it gets is printed as `request LINE`, a close as `closed ID` (stdout, one line each); before each
//! request the kernel's record of the program that connected (bitscomp's peer check reads the same), `peer LABEL`, or
//! `peer none` on a kernel without one.
#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};

fn say(out: &Mutex<()>, line: &str) {
    let _held = out.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut o = std::io::stdout().lock();
    if writeln!(o, "{line}").and_then(|()| o.flush()).is_err() {
        // The test stopped reading: nothing is left to tell.
        std::process::exit(0);
    }
}

fn serve(s: UnixStream, answer: String, out: Arc<Mutex<()>>) {
    let fd = usize::try_from(s.as_raw_fd()).expect("an open descriptor is not negative");
    match usys::peer_label(fd) {
        Ok(Some(l)) if !l.is_empty() => say(&out, &format!("peer {}", String::from_utf8_lossy(&l))),
        Ok(_) => say(&out, "peer none"),
        Err(e) => say(&out, &format!("peer unasked {e}")),
    }
    let mut r = BufReader::new(match s.try_clone() {
        Ok(c) => c,
        Err(e) => return say(&out, &format!("error cloning the connection: {e}")),
    });
    let mut line = String::new();
    match r.read_line(&mut line) {
        Ok(0) => return say(&out, "error: a connection without a request"),
        Ok(_) => {}
        Err(e) => return say(&out, &format!("error reading: {e}")),
    }
    let line = line.trim_end().to_string();
    say(&out, &format!("request {line}"));
    let id = serde_json::from_str::<serde_json::Value>(&line).ok().and_then(|v| v["id"].as_u64()).unwrap_or(0);
    let mut s = s;
    if let Some(a) = answer.strip_prefix("json:") {
        if let Err(e) = s.write_all(format!("{a}\n").as_bytes()) {
            say(&out, &format!("error answering {id}: {e}"));
        }
    } else if answer == "hang" {
        let mut rest = Vec::new();
        match r.read_to_end(&mut rest) {
            Ok(_) => say(&out, &format!("closed {id}")),
            Err(e) => say(&out, &format!("error waiting on {id}: {e}")),
        }
    } else if answer != "vanish" {
        say(&out, &format!("error: no such answer {answer:?}"));
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let Some((socket, answers)) = a.split_first().filter(|(_, x)| !x.is_empty()) else {
        eprintln!("usage: portald-fake SOCKET ANSWER... (json:LINE | hang | vanish)");
        std::process::exit(2);
    };
    if let Err(e) = svcevents::sockfile::clear_stale(std::path::Path::new(socket), "portald-fake") {
        eprintln!("portald-fake: {e}");
        std::process::exit(1);
    }
    let l = UnixListener::bind(socket).unwrap_or_else(|e| {
        eprintln!("portald-fake: binding {socket}: {e}");
        std::process::exit(1);
    });
    let out = Arc::new(Mutex::new(()));
    say(&out, "listening");
    for (n, s) in l.incoming().enumerate() {
        match s {
            Ok(s) => {
                let answer = answers[n.min(answers.len() - 1)].clone();
                let out = out.clone();
                std::thread::spawn(move || serve(s, answer, out));
            }
            Err(e) => say(&out, &format!("error accepting: {e}")),
        }
    }
}
