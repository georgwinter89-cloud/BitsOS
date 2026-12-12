//! TLS with the caller's certificate: httpc with the right CA gets the answer; plain HTTP to the TLS listener and
//! a client that never starts the handshake are closed without hanging.

use crate::certs::certs;
use crate::common::{closed, connect, limits, up};
use httpc::{Conn, Ctl, Url, http};
use std::io::Write;
use std::time::{Duration, Instant};

static NEVER: fn() -> bool = || false;

fn tls_up(l: httpd::Limits) -> crate::common::Up {
    let c = certs();
    up(l, |s| s.tls(&c.chain_pem, &c.key_pem).unwrap())
}

/// httpc trusting the test CA reads the answer over TLS from the caller's certificate.
#[test]
fn httpc_with_the_right_ca_gets_the_answer() {
    let u = tls_up(limits());
    let cfg = httpc::tls::config(certs().ca.to_str().unwrap(), None).unwrap();
    let url = Url::parse(&format!("https://localhost:{}/status", u.at.port())).unwrap();
    let ctl = Ctl { deadline: Some(Instant::now() + Duration::from_secs(10)), idle: None, budget: 1 << 20, cancel: &NEVER };
    let conn = Conn::open(&url, &[u.at], Some(&cfg), Duration::from_secs(5), ctl).unwrap();
    let mut resp = http::get(conn, &url, &url.target, &[]).unwrap();
    assert_eq!(resp.status, 200);
    assert_eq!(resp.read_all().unwrap(), b"{\"ok\":true}");
}

/// A client that does not trust the certificate ends the handshake; the server notes it and serves the next one.
#[test]
fn a_refused_handshake_is_noted_and_the_server_goes_on() {
    let u = tls_up(limits());
    let other = httpc::tls::config(certs().other_ca.to_str().unwrap(), None).unwrap();
    let url = Url::parse(&format!("https://localhost:{}/status", u.at.port())).unwrap();
    let ctl = Ctl { deadline: Some(Instant::now() + Duration::from_secs(10)), idle: None, budget: 1 << 20, cancel: &NEVER };
    assert!(Conn::open(&url, &[u.at], Some(&other), Duration::from_secs(5), ctl).is_err());
    let cfg = httpc::tls::config(certs().ca.to_str().unwrap(), None).unwrap();
    let conn = Conn::open(&url, &[u.at], Some(&cfg), Duration::from_secs(5), ctl).unwrap();
    assert_eq!(http::get(conn, &url, &url.target, &[]).unwrap().status, 200);
    assert!(u.notes.lock().unwrap().iter().any(|n| n.starts_with("tls.refused: ") && n.contains("TLS handshake failed")), "{:?}", u.notes.lock().unwrap());
}

/// Plain HTTP to the TLS listener is closed without an answer, and the refusal is noted.
#[test]
fn plain_http_to_tls_is_closed() {
    let u = tls_up(limits());
    let mut s = connect(u.at);
    s.write_all(b"GET /status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
    assert!(closed(&mut s));
    assert!(u.notes.lock().unwrap().iter().any(|n| n.starts_with("tls.refused: ")), "{:?}", u.notes.lock().unwrap());
}

/// A client that connects and never starts the handshake is closed at the request deadline.
#[test]
fn a_silent_client_is_closed_at_the_handshake_deadline() {
    let mut l = limits();
    l.request = Duration::from_millis(500);
    let u = tls_up(l);
    let start = Instant::now();
    let mut s = connect(u.at);
    assert!(closed(&mut s));
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(450) && took < Duration::from_secs(3), "{took:?}");
}
