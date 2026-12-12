//! The connection limit: busy connections keep their place and a newcomer gets 503 after `full`; idle ones,
//! silent new ones and heads still coming after `first` give way; `stop` ends the accept loop and every connection.

use crate::common::{answer, closed, connect, limits, req, up};
use httpd::{Answer, Limits, Server};
use std::io::Write;
use std::net::TcpListener;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

fn small(conns: usize) -> Limits {
    let mut l = limits();
    l.conns = conns;
    l.first = Duration::from_millis(300);
    l.full = Duration::from_millis(600);
    l
}

/// With every place taken by a request still being answered, a newcomer waits `full` and gets 503; once the
/// answers are out those connections are idle, and the next newcomer takes the idlest one's place.
#[test]
fn more_connections_than_the_limit() {
    let gate = Arc::new(RwLock::new(()));
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let g = gate.clone();
    let u = up(small(2), move |s| {
        s.route("GET", "/hold", move |_| {
            tx.lock().unwrap().send(()).unwrap();
            drop(g.read().unwrap());
            Answer::new(204)
        })
    });
    let a = u.at;
    let closed_gate = gate.write().unwrap();
    let mut held: Vec<_> = (0..2).map(|_| connect(a)).collect();
    for s in &mut held {
        s.write_all(&req(a, "GET", "/hold", &[], "")).unwrap();
    }
    for _ in 0..2 {
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    let start = Instant::now();
    let mut s = connect(a);
    assert_eq!(answer(&mut s).0, 503);
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(550) && took < Duration::from_secs(3), "{took:?}");
    assert!(u.srv.connections() <= 2);
    drop(closed_gate);
    for s in &mut held {
        assert_eq!(answer(s).0, 204);
    }
    let mut s = connect(a);
    s.write_all(&req(a, "GET", "/status", &[], "")).unwrap();
    assert_eq!(answer(&mut s).0, 200);
    // The one that gave way closes within a read slice; the other stays open, so its read only times out.
    for s in &held {
        s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    }
    assert_eq!(held.iter_mut().map(closed).filter(|c| *c).count(), 1, "exactly one idle connection gave way");
    let notes = u.notes.lock().unwrap();
    assert!(notes.iter().any(|n| n.starts_with("conn.full: ")) && notes.iter().any(|n| n.starts_with("conn.evicted: ")), "{notes:?}");
}

/// A connection that says nothing, or whose head is still coming, holds its place only for `first`: a newcomer
/// then takes it (a slow sender cannot keep the server full).
#[test]
fn silent_and_slow_connections_give_way() {
    let u = up(small(1), |s| s);
    let a = u.at;
    let mut silent = connect(a);
    let start = Instant::now();
    let mut s = connect(a);
    s.write_all(&req(a, "GET", "/status", &[], "")).unwrap();
    assert_eq!(answer(&mut s).0, 200);
    assert!(start.elapsed() >= Duration::from_millis(250), "{:?}", start.elapsed());
    assert!(closed(&mut silent));
    drop(s);
    let mut slow = connect(a);
    slow.write_all(b"GET /status HTTP/1.1\r\n").unwrap();
    let mut s = connect(a);
    s.write_all(&req(a, "GET", "/status", &[], "")).unwrap();
    assert_eq!(answer(&mut s).0, 200);
    assert_eq!(answer(&mut slow).0, 0, "the slow head got an answer instead of giving way");
}

/// `stop` ends the accept loop and the idle connections within a moment; nothing is accepted afterwards.
#[test]
fn stop_ends_serving() {
    let srv = Arc::new(Server::new(limits(), &["127.0.0.1"], |_, _| {}).route("GET", "/status", |_| Answer::new(204)));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let a = l.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    let s2 = srv.clone();
    std::thread::spawn(move || {
        s2.serve(l);
        tx.send(()).unwrap();
    });
    let mut s = connect(a);
    s.write_all(&req(a, "GET", "/status", &[], "")).unwrap();
    assert_eq!(answer(&mut s).0, 204);
    let start = Instant::now();
    srv.stop();
    rx.recv_timeout(Duration::from_secs(3)).expect("serve did not return after stop");
    assert!(closed(&mut s));
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    assert!(std::net::TcpStream::connect(a).is_err(), "still accepting after stop");
}
