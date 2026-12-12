//! RV-11: settingsd keeps "as many connections as come" and ends the ones that hang: a connection silent
//! between requests or in the middle of one, and a client that stops reading its answers or its watch. A
//! watcher that only listens stays. The server runs here with short deadlines (`serve_by`); the daemon has
//! `server::IDLE` and `usys::paced::WRITE_WAIT`.

mod common;
use common::*;
use settingsd::json::parse;
use settingsd::key::KeyDef;
use settingsd::peer::{Peer, Seen};
use settingsd::server::{Deadlines, Shared, serve_by};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SHORT: Deadlines = Deadlines { idle: Duration::from_millis(400), write: Duration::from_millis(400) };

fn serve(env: &Env) -> Arc<Shared> {
    let (mut r, _) = env.open();
    let d = r#"{"key":"big.text","schema":{"type":"text","max_bytes":100000},"default":"","text":{"de":"B","en":"B"}}"#;
    r.register("big", vec![KeyDef::from_json(&parse(d).unwrap(), "big").unwrap()], &Peer::program(1000, "/data/pkgs/big/bin/big")).unwrap();
    let shared = Arc::new(Shared::new(r));
    let l = UnixListener::bind(&env.paths.socket).unwrap();
    let s = shared.clone();
    std::thread::spawn(move || serve_by(l, s, Seen::settle, SHORT));
    shared
}

fn connect(env: &Env) -> UnixStream {
    let s = UnixStream::connect(&env.paths.socket).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s
}

/// Reads until the server ends the connection: Ok(lines read), Err when it was still open after 5 s.
fn until_closed(s: &UnixStream) -> Result<usize, String> {
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut n = 0;
    loop {
        let mut l = String::new();
        match r.read_line(&mut l) {
            Ok(0) => return Ok(n),
            Ok(_) => n += 1,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Err(format!("still open after {n} lines")),
            Err(e) if e.kind() == ErrorKind::ConnectionReset => return Ok(n),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Another client, served while the others hang.
fn status(env: &Env) -> bool {
    let mut s = connect(env);
    writeln!(s, r#"{{"op":"status"}}"#).unwrap();
    let mut a = String::new();
    BufReader::new(s).read_line(&mut a).is_ok() && a.contains(r#""ok":true"#)
}

/// A connection silent past the idle deadline, from the start or in the middle of a line, is ended; others are served.
#[test]
fn a_silent_or_half_sent_connection_ends() {
    let env = Env::new("deadline_idle", true);
    let _shared = serve(&env);
    // Served first, then silent.
    let mut idle = connect(&env);
    writeln!(idle, r#"{{"op":"status"}}"#).unwrap();
    let t = Instant::now();
    assert_eq!(until_closed(&idle), Ok(1), "the idle connection stayed");
    assert!(t.elapsed() >= Duration::from_millis(300), "ended before its deadline: {:?}", t.elapsed());
    // Silent from the start, and stopped in the middle of a line.
    let quiet = connect(&env);
    let mut half = connect(&env);
    half.write_all(br#"{"op":"sta"#).unwrap();
    assert!(status(&env));
    assert_eq!(until_closed(&quiet), Ok(0));
    assert_eq!(until_closed(&half), Ok(0));
    assert!(status(&env), "the server serves on");
}

/// A client that sends requests but never reads the answers is ended after the write deadline, not served forever.
#[test]
fn a_client_that_does_not_read_its_answers_ends() {
    let env = Env::new("deadline_write", true);
    let shared = serve(&env);
    shared.lock().set("big.text", &s(&"x".repeat(90_000)), &WHO).unwrap();
    shared.publish(&shared.lock());
    let mut deaf = connect(&env);
    // Far more answer than a socket holds: the server's write waits for a reader that never comes.
    for _ in 0..200 {
        if deaf.write_all(b"{\"op\":\"get\",\"key\":\"big.text\"}\n").is_err() {
            break;
        }
    }
    std::thread::sleep(Duration::from_millis(1500));
    assert!(status(&env), "another client waited behind the deaf one");
    let read = until_closed(&deaf).expect("the server kept the connection of a client that did not read");
    assert!(read < 200, "every answer was written: {read}");
}

/// A silent watcher stays past the idle deadline and hears its changes; a watcher that stops reading is dropped.
#[test]
fn a_watcher_that_listens_stays_and_one_that_does_not_read_goes() {
    let env = Env::new("deadline_watch", true);
    let shared = serve(&env);
    let mut listens = connect(&env);
    writeln!(listens, r#"{{"op":"watch","prefix":"theme"}}"#).unwrap();
    let mut lr = BufReader::new(listens.try_clone().unwrap());
    let mut hello = String::new();
    lr.read_line(&mut hello).unwrap();
    assert!(hello.contains("watching"), "{hello}");
    let mut deaf = connect(&env);
    writeln!(deaf, r#"{{"op":"watch","prefix":"big"}}"#).unwrap();
    // Silent past the idle deadline: the watch is still there.
    std::thread::sleep(Duration::from_millis(1200));
    shared.lock().set("theme.radius", &settingsd::json::Json::Int(7), &WHO).unwrap();
    let mut ev = String::new();
    lr.read_line(&mut ev).unwrap();
    assert!(ev.contains(r#""event":"changed""#) && ev.contains("theme.radius"), "{ev}");
    // The other one is sent more than a socket holds and never reads it.
    for i in 0..40 {
        shared.lock().set("big.text", &s(&format!("{i}{}", "y".repeat(90_000))), &WHO).unwrap();
    }
    std::thread::sleep(Duration::from_millis(1500));
    assert!(status(&env));
    deaf.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut sink = Vec::new();
    match deaf.read_to_end(&mut sink) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
        Err(e) => panic!("the watcher that did not read was kept ({e}, {} bytes)", sink.len()),
    }
    // The listening one is still served.
    shared.lock().set("theme.radius", &settingsd::json::Json::Int(9), &WHO).unwrap();
    let mut ev = String::new();
    lr.read_line(&mut ev).unwrap();
    assert!(ev.contains("theme.radius"), "{ev}");
    drop(listens);
}
