//! Plain HTTP: bodies and headers both ways, redirects, deadlines, cancel, the budget, the address list.

use crate::common::{NEVER, ctl, open, read_head, serve_once};
use httpc::{Conn, Ctl, NetError, Url, http};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

fn hdr(k: &str, v: &str) -> (String, String) {
    (k.to_string(), v.to_string())
}

/// A POST carries its body, Content-Length and the caller's headers, and a chunked answer with an extension and a
/// trailer comes back whole; without the shared framing assist's streamed answers would be misread.
#[test]
fn a_post_carries_its_body_and_a_chunked_answer_comes_back_whole() {
    let (at, t) = serve_once(|mut s| {
        let head = read_head(&mut s);
        let mut body = [0u8; 7];
        s.read_exact(&mut body).unwrap();
        assert!(head.starts_with("POST /v1/items HTTP/1.1\r\nHost: 127.0.0.1:"), "{head}");
        assert!(head.contains("\r\nConnection: close\r\nContent-Length: 7\r\nX-Key: k1\r\n\r\n"), "{head}");
        assert_eq!(&body, b"{\"a\":1}");
        s.write_all(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4;x=y\r\nwiki\r\n5\r\npedia\r\n0\r\nT: 1\r\n\r\n").unwrap();
    });
    let (u, c) = open(&format!("http://{at}/"), at, None, ctl(5.0)).unwrap();
    let mut r = http::post(c, &u, "/v1/items", &[hdr("X-Key", "k1")], b"{\"a\":1}").unwrap();
    assert_eq!((r.status, r.read_all().unwrap()), (200, b"wikipedia".to_vec()));
    t.join().unwrap();
}

/// A redirect is an answer: its status and Location come back and no second request goes anywhere (the callers
/// decide: assist's engine refuses, web_holen follows on the same host, fetch refuses https to http).
#[test]
fn a_redirect_is_an_answer_and_nothing_follows_it() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    let t = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        read_head(&mut s);
        s.write_all(b"HTTP/1.1 302 Found\r\nLocation: /b\r\nContent-Length: 0\r\n\r\n").unwrap();
        l.set_nonblocking(true).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        l.accept().is_err()
    });
    let (u, c) = open(&format!("http://{at}/a"), at, None, ctl(5.0)).unwrap();
    let r = http::get(c, &u, "/a", &[]).unwrap();
    assert_eq!((r.status, r.header("location")), (302, Some("/b")));
    assert!(t.join().unwrap(), "no second request reached the server");
}

/// A body that stops halfway (Content-Length) ends at the deadline with `Timeout`, not with a hang.
#[test]
fn a_body_that_stops_halfway_meets_the_deadline() {
    let (at, _t) = serve_once(|mut s| {
        read_head(&mut s);
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n").unwrap();
        s.write_all(&[b'x'; 50]).unwrap();
        std::thread::sleep(Duration::from_secs(5));
    });
    let start = Instant::now();
    let (u, c) = open(&format!("http://{at}/"), at, None, ctl(1.0)).unwrap();
    let mut r = http::get(c, &u, "/", &[]).unwrap();
    assert_eq!(r.read_all(), Err(NetError::Timeout));
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
}

/// A chunk that stops in its middle ends after the caller's longest silence with `Silent` (fetch's --timeout),
/// though no deadline is set.
#[test]
fn a_chunk_that_stops_meets_the_idle_limit() {
    let (at, _t) = serve_once(|mut s| {
        read_head(&mut s);
        s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab").unwrap();
        std::thread::sleep(Duration::from_secs(5));
    });
    let start = Instant::now();
    let quiet = Ctl { deadline: None, idle: Some(Duration::from_millis(500)), budget: 1 << 20, cancel: &NEVER };
    let (u, c) = open(&format!("http://{at}/"), at, None, quiet).unwrap();
    let mut r = http::get(c, &u, "/", &[]).unwrap();
    assert_eq!(r.read_all(), Err(NetError::Silent));
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
}

/// A head that never ends ends at the deadline.
#[test]
fn a_head_that_never_ends_meets_the_deadline() {
    let (at, _t) = serve_once(|mut s| {
        read_head(&mut s);
        s.write_all(b"HTTP/1.1 200 OK\r\nX: y\r\n").unwrap();
        std::thread::sleep(Duration::from_secs(5));
    });
    let (u, c) = open(&format!("http://{at}/"), at, None, ctl(1.0)).unwrap();
    assert!(matches!(http::get(c, &u, "/", &[]), Err(NetError::Timeout)));
}

/// A cancel that turns true (Esc in the chat) ends a wait for a silent server within a tick.
#[test]
fn a_cancel_ends_the_wait() {
    let (at, _t) = serve_once(|mut s| {
        read_head(&mut s);
        std::thread::sleep(Duration::from_secs(5));
    });
    let start = Instant::now();
    let esc = move || start.elapsed() > Duration::from_millis(300);
    let c = Ctl { deadline: Some(start + Duration::from_secs(10)), idle: None, budget: 1 << 20, cancel: &esc };
    let (u, c) = open(&format!("http://{at}/"), at, None, c).unwrap();
    assert!(matches!(http::get(c, &u, "/", &[]), Err(NetError::Cancelled)));
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
}

/// More than the budget is `TooBig`, not a buffer that grows with what the server sends.
#[test]
fn more_than_the_budget_is_too_big() {
    let (at, t) = serve_once(|mut s| {
        read_head(&mut s);
        s.write_all(b"HTTP/1.1 500 Oops\r\nContent-Length: 50000\r\n\r\n").unwrap();
        // The client stops reading at its budget and closes.
        let _ = s.write_all(&[b'e'; 50000]);
    });
    let small = Ctl { deadline: Some(Instant::now() + Duration::from_secs(5)), idle: None, budget: 1000, cancel: &NEVER };
    let (u, c) = open(&format!("http://{at}/"), at, None, small).unwrap();
    let mut r = http::get(c, &u, "/", &[]).unwrap();
    assert_eq!((r.status, r.read_all()), (500, Err(NetError::TooBig)));
    t.join().unwrap();
}

/// R9: the connect goes to the addresses the caller resolved and checked, never to what the URL names: a URL for
/// one listener with the other's address reaches the other only.
#[test]
fn only_the_given_addresses_are_connected() {
    let named = TcpListener::bind("127.0.0.1:0").unwrap();
    named.set_nonblocking(true).unwrap();
    let (given, t) = serve_once(|mut s| {
        read_head(&mut s);
        s.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap();
    });
    let u = Url::parse(&format!("http://{}/", named.local_addr().unwrap())).unwrap();
    let c = Conn::open(&u, &[given], None, Duration::from_secs(5), ctl(5.0)).unwrap();
    assert_eq!(http::get(c, &u, "/", &[]).unwrap().status, 204);
    t.join().unwrap();
    assert!(named.accept().is_err(), "the URL's own address was not connected");
}

/// A port nobody listens on is `Connect` (refused), told apart from a host that does not answer.
#[test]
fn a_refused_connect_is_a_connect_error() {
    let at = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    assert!(matches!(open(&format!("http://{at}/"), at, None, ctl(5.0)), Err(NetError::Connect(_))));
}
