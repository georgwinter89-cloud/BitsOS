//! What is refused, with which status, in which order, and that a refusal closes the connection.

use crate::common::{answer, ask, closed, connect, limits, req, up};
use httpd::same_token;
use std::io::Write;
use std::time::{Duration, Instant};

/// A head past the limit is 431 and the connection closes, though the client never ends the head.
#[test]
fn a_head_past_the_limit_is_431() {
    let u = up(limits(), |s| s);
    let mut s = connect(u.at);
    s.write_all(format!("GET /status HTTP/1.1\r\nX: {}\r\n", "a".repeat(20 << 10)).as_bytes()).unwrap();
    assert_eq!(answer(&mut s).0, 431);
    assert!(closed(&mut s));
}

/// A request line and then silence is 408 at the request's deadline, and so is a sender that drips a byte now
/// and then: the deadline counts from the first byte, not from the last.
#[test]
fn a_slow_sender_is_408_at_the_request_deadline() {
    let mut l = limits();
    l.request = Duration::from_secs(1);
    let u = up(l, |s| s);
    let start = Instant::now();
    let mut s = connect(u.at);
    s.write_all(b"GET /status HTTP/1.1\r\n").unwrap();
    assert_eq!(answer(&mut s).0, 408);
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
    let start = Instant::now();
    let mut s = connect(u.at);
    let mut drip = s.try_clone().unwrap();
    let t = std::thread::spawn(move || {
        for b in b"GET /status HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Slow: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" {
            if drip.write_all(&[*b]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    assert_eq!(answer(&mut s).0, 408);
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
    t.join().unwrap();
}

/// A Content-Length past the limit is 413, and the status reaches a client that keeps sending (the server reads a
/// bounded amount away before it closes, so no reset eats the answer).
#[test]
fn a_body_past_the_limit_is_413_while_the_client_keeps_sending() {
    let u = up(limits(), |s| s);
    let mut s = connect(u.at);
    s.write_all(format!("POST /items HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 100000\r\n\r\n", u.at.port()).as_bytes()).unwrap();
    let mut more = s.try_clone().unwrap();
    let t = std::thread::spawn(move || {
        for _ in 0..100 {
            if more.write_all(&[b'x'; 1000]).is_err() {
                return;
            }
        }
    });
    assert_eq!(answer(&mut s).0, 413);
    t.join().unwrap();
    // Inside the limit the body arrives whole.
    assert_eq!(ask(u.at, &req(u.at, "POST", "/items", &[], &"y".repeat(1024))).2, b"1024 ");
}

/// A chunked request body and a POST without a length are 411; two lengths are 400.
#[test]
fn chunked_or_missing_lengths_are_refused() {
    let u = up(limits(), |s| s);
    assert_eq!(ask(u.at, &req(u.at, "POST", "/items", &["Transfer-Encoding: chunked"], "")).0, 411);
    assert_eq!(ask(u.at, &req(u.at, "POST", "/items", &[], "")).0, 411);
    assert_eq!(ask(u.at, &req(u.at, "POST", "/items", &["Content-Length: 2", "Content-Length: 2"], "")).0, 400);
    assert_eq!(ask(u.at, &req(u.at, "POST", "/items", &["Content-Length: -1"], "")).0, 400);
}

/// The checks come in ctxd's order: an Origin that is not allowed and a foreign Host are 403 before the token is
/// looked at, a missing or wrong token is 401 before a route is looked for, and every Host header must be ours.
#[test]
fn origin_host_and_token_in_their_order() {
    let u = up(limits(), |s| s.origins(&["http://app.test"]).bearer(|t| same_token(t, b"tok-1")));
    let a = u.at;
    let tok = "Authorization: Bearer tok-1";
    assert_eq!(ask(a, &req(a, "GET", "/status", &["Origin: http://evil.example"], "")).0, 403);
    assert_eq!(ask(a, &req(a, "GET", "/status", &["Host: evil.example", tok], "")).0, 403);
    assert_eq!(ask(a, &req(a, "GET", "/status", &["Host: evil.example:1", tok], "")).0, 403);
    assert_eq!(ask(a, &req(a, "GET", "/status", &[&format!("Host: localhost:{}", a.port()), "Host: evil.example", tok], "")).0, 403);
    assert_eq!(ask(a, format!("GET /status HTTP/1.1\r\n{tok}\r\n\r\n").as_bytes()).0, 403, "no Host");
    let (st, head, _) = ask(a, &req(a, "GET", "/nowhere", &[], ""));
    assert!(st == 401 && head.contains("\r\nWWW-Authenticate: Bearer\r\n"), "{head}");
    assert_eq!(ask(a, &req(a, "GET", "/status", &["Authorization: Bearer tok-2"], "")).0, 401);
    assert_eq!(ask(a, &req(a, "GET", "/status", &[tok, tok], "")).0, 401, "two tokens");
    assert_eq!(ask(a, &req(a, "GET", "/status", &["Origin: http://app.test", tok], "")).0, 200);
    assert_eq!(ask(a, &req(a, "GET", "/status", &[&format!("Host: LOCALHOST:{}", a.port()), tok], "")).0, 200);
}

/// Without any allowed origin, every Origin is refused (no browser page may call ctxd).
#[test]
fn without_allowed_origins_every_origin_is_refused() {
    let u = up(limits(), |s| s);
    assert_eq!(ask(u.at, &req(u.at, "GET", "/status", &["Origin: null"], "")).0, 403);
    assert_eq!(ask(u.at, &req(u.at, "GET", "/status", &[], "")).0, 200);
}

/// Malformed heads, other protocol versions, absolute-form targets and `*` are 400.
#[test]
fn malformed_heads_and_targets_are_400() {
    let u = up(limits(), |s| s);
    let a = u.at;
    for bad in [
        "GET /status HTTP/2.0\r\nHost: 127.0.0.1\r\n\r\n".to_string(),
        "PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_string(),
        format!("GET http://127.0.0.1:{}/status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n", a.port()),
        "OPTIONS * HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n".to_string(),
        "GET /status HTTP/1.1\r\nno colon\r\n\r\n".to_string(),
        "GET /status HTTP/1.1\r\nHost: 127.0.0.1\r\n folded: x\r\n\r\n".to_string(),
        "GET /status\r\n\r\n".to_string(),
    ] {
        assert_eq!(ask(a, bad.as_bytes()).0, 400, "{bad:?}");
    }
}

/// `Expect: 100-continue` gets its interim answer before the body is sent; another expectation is 417.
#[test]
fn expect_continue_and_other_expectations() {
    let u = up(limits(), |s| s);
    assert_eq!(ask(u.at, &req(u.at, "POST", "/items", &["Expect: something", "Content-Length: 3"], "")).0, 417);
    let mut s = connect(u.at);
    s.write_all(b"POST /items HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 3\r\nExpect: 100-continue\r\n\r\n").unwrap();
    assert_eq!(answer(&mut s).0, 100);
    s.write_all(b"abc").unwrap();
    assert_eq!(answer(&mut s).2, b"3 ");
}

/// The caller's guard answers from the head alone: a stranger announcing a body far past the limit gets the
/// guard's answer at once (not 413 after reading, not 408 at the deadline), a path without a route gets it too
/// (not 404), and the guard never sees a body. With its pass the same requests reach routing as before.
/// Without the guard before the route and the body, a stranger could make the server hold a body per connection.
#[test]
fn the_guard_answers_at_the_head() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    let u = up(limits(), move |s| {
        s.guard(move |r| {
            s2.lock().unwrap().push((r.path.to_string(), r.body.len()));
            (r.header("x-pass").is_none()).then(|| httpd::Answer::bytes(401, "text/plain", b"who?".to_vec()))
        })
    });
    let start = Instant::now();
    let mut s = connect(u.at);
    s.write_all(format!("POST /items HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 7000000\r\n\r\n", u.at.port()).as_bytes()).unwrap();
    let (st, _, body) = answer(&mut s);
    assert_eq!((st, body.as_slice()), (401, &b"who?"[..]));
    assert!(closed(&mut s));
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    assert_eq!(ask(u.at, &req(u.at, "GET", "/nowhere", &[], "")).0, 401);
    let (st, head) = {
        let mut s = connect(u.at);
        s.write_all(&req(u.at, "HEAD", "/status", &[], "")).unwrap();
        crate::common::answer_head(&mut s)
    };
    assert!(st == 401 && head.contains("Content-Length: 4\r\n"), "{head}");
    assert_eq!(ask(u.at, &req(u.at, "GET", "/nowhere", &["X-Pass: 1"], "")).0, 404);
    assert_eq!(ask(u.at, &req(u.at, "POST", "/items", &["X-Pass: 1"], "abc")).2, b"3 ");
    assert!(seen.lock().unwrap().iter().all(|(_, len)| *len == 0), "{:?}", seen.lock().unwrap());
}

/// A route with a limit of its own takes up to it and refuses past it with 413, while every other route keeps
/// `Limits::body`: one upload route does not let every route take large bodies.
#[test]
fn a_route_has_a_body_limit_of_its_own() {
    let echo = |r: &httpd::Request| httpd::Answer::bytes(201, "text/plain", r.body.len().to_string().into_bytes());
    let u = up(limits(), move |s| s.route_limited("POST", "/small", 4, echo).route_limited("POST", "/large", 4096, echo));
    assert_eq!(ask(u.at, &req(u.at, "POST", "/small", &[], "abcd")).2, b"4");
    assert_eq!(ask(u.at, &req(u.at, "POST", "/small", &[], "abcde")).0, 413);
    assert_eq!(ask(u.at, &req(u.at, "POST", "/large", &[], &"x".repeat(4096))).2, b"4096");
    assert_eq!(ask(u.at, &req(u.at, "POST", "/large", &[], &"x".repeat(4097))).0, 413);
    assert_eq!(ask(u.at, &req(u.at, "POST", "/items", &[], &"x".repeat(1025))).0, 413, "the default stays");
}
