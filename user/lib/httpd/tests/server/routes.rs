//! Routing by method and exact path, HEAD, static bytes with their ETag, and requests one after another on one
//! connection.

use crate::common::{answer, answer_head, ask, closed, connect, limits, req, up};
use httpd::Answer;
use std::io::Write;

/// An unknown path is 404; a known path with another method is 405 naming the methods it has; GET answers HEAD
/// with the same head and no body; the query is split from the path.
#[test]
fn method_and_path_pick_the_route() {
    let u = up(limits(), |s| s);
    let a = u.at;
    assert_eq!(ask(a, &req(a, "GET", "/nowhere", &[], "")).0, 404);
    let (st, head, _) = ask(a, &req(a, "DELETE", "/status", &[], ""));
    assert!(st == 405 && head.contains("\r\nAllow: GET, HEAD\r\n"), "{head}");
    let (st, head, _) = ask(a, &req(a, "GET", "/items", &[], ""));
    assert!(st == 405 && head.contains("\r\nAllow: POST\r\n"), "{head}");
    let (st, _, body) = ask(a, &req(a, "GET", "/status", &[], ""));
    assert_eq!((st, body.as_slice()), (200, &b"{\"ok\":true}"[..]));
    let mut s = connect(a);
    s.write_all(&req(a, "HEAD", "/status", &["Connection: close"], "")).unwrap();
    let (st, head) = answer_head(&mut s);
    assert!(st == 200 && head.contains("\r\nContent-Length: 11\r\n"), "{head}");
    assert!(closed(&mut s), "HEAD sent a body");
    assert_eq!(ask(a, &req(a, "POST", "/items?a=1&b=2", &[], "xy")).2, b"2 a=1&b=2");
}

/// Paths match byte for byte: a dot segment, an encoded letter or a trailing slash is another path (404), so a
/// route never answers for a name it was not given.
#[test]
fn paths_match_exactly() {
    let u = up(limits(), |s| s);
    let a = u.at;
    for p in ["/status/", "/x/../status", "/%73tatus", "/STATUS", "//status"] {
        assert_eq!(ask(a, &req(a, "GET", p, &[], "")).0, 404, "{p}");
    }
}

/// Static bytes come with a strong ETag; If-None-Match with it (also weak, in a list, or `*`) is 304 without a
/// body, another tag is 200 with the bytes.
#[test]
fn statics_answer_304_for_their_etag() {
    let u = up(limits(), |s| s.statics("/page", "text/html", b"<p>hello</p>".to_vec()));
    let a = u.at;
    let (st, head, body) = ask(a, &req(a, "GET", "/page", &[], ""));
    assert_eq!((st, body.as_slice()), (200, &b"<p>hello</p>"[..]));
    assert!(head.contains("\r\nContent-Type: text/html\r\n") && head.contains("\r\nCache-Control: no-cache\r\n"), "{head}");
    let tag = head.lines().find_map(|l| l.strip_prefix("ETag: ")).unwrap().to_string();
    assert!(tag.len() == 34 && tag.starts_with('"') && tag.ends_with('"'), "{tag}");
    for inm in [tag.clone(), format!("W/{tag}"), format!("\"other\", {tag}"), "*".to_string()] {
        let (st, head, body) = ask(a, &req(a, "GET", "/page", &[&format!("If-None-Match: {inm}")], ""));
        assert!(st == 304 && body.is_empty() && head.contains(&format!("\r\nETag: {tag}\r\n")), "{inm}: {head}");
        assert!(!head.contains("Content-Length"), "{head}");
    }
    assert_eq!(ask(a, &req(a, "GET", "/page", &["If-None-Match: \"other\""], "")).0, 200);
    let other = up(limits(), |s| s.statics("/page", "text/html", b"<p>changed</p>".to_vec()));
    let (_, head2, _) = ask(other.at, &req(other.at, "GET", "/page", &[], ""));
    assert!(!head2.contains(&tag), "changed bytes kept their ETag");
}

/// One connection carries several requests, also sent at once (pipelined); `Connection: close`, an HTTP/1.0
/// request and a handler's closing answer end it after their answer.
#[test]
fn keep_alive_pipelining_and_close() {
    let u = up(limits(), |s| s.route("GET", "/last", |_| Answer::new(204).closing()));
    let a = u.at;
    let mut s = connect(a);
    s.write_all(&req(a, "GET", "/status", &[], "")).unwrap();
    let (st, head, _) = answer(&mut s);
    assert!(st == 200 && head.contains("\r\nConnection: keep-alive\r\n"), "{head}");
    let mut two = req(a, "POST", "/items?1", &[], "abc");
    two.extend(req(a, "POST", "/items?2", &[], "de"));
    s.write_all(&two).unwrap();
    assert_eq!(answer(&mut s).2, b"3 1");
    assert_eq!(answer(&mut s).2, b"2 2");
    s.write_all(&req(a, "GET", "/status", &["Connection: close"], "")).unwrap();
    let (st, head, _) = answer(&mut s);
    assert!(st == 200 && head.contains("\r\nConnection: close\r\n"), "{head}");
    assert!(closed(&mut s));
    let mut s = connect(a);
    s.write_all(format!("GET /status HTTP/1.0\r\nHost: 127.0.0.1:{}\r\n\r\n", a.port()).as_bytes()).unwrap();
    assert_eq!(answer(&mut s).0, 200);
    assert!(closed(&mut s), "HTTP/1.0 kept open");
    let mut s = connect(a);
    s.write_all(&req(a, "GET", "/last", &[], "")).unwrap();
    assert_eq!(answer(&mut s).0, 204);
    assert!(closed(&mut s), "a closing answer kept the connection");
}

/// A handler header with a line break would let it write its own headers: it is answered 500 and noted.
#[test]
fn a_handler_header_with_a_line_break_is_500() {
    let u = up(limits(), |s| s.route("GET", "/bad", |_| Answer::new(200).header("X-Bad", "a\r\nSet-Cookie: x=1")));
    let (st, head, _) = ask(u.at, &req(u.at, "GET", "/bad", &[], ""));
    assert!(st == 500 && !head.contains("Set-Cookie"), "{head}");
    assert!(u.notes.lock().unwrap().iter().any(|n| n.starts_with("answer.bad_header: ")), "{:?}", u.notes.lock().unwrap());
}

/// A handler sees the headers as sent (any case, every value) and the peer it came from.
#[test]
fn a_handler_sees_headers_and_peer() {
    let u = up(limits(), |s| {
        s.route("GET", "/echo", |r| {
            let all: Vec<&str> = r.headers_named("x-tag").collect();
            Answer::bytes(200, "text/plain", format!("{}|{}|{}", r.header("X-ONE").unwrap(), all.join(","), r.peer.ip()).into_bytes())
        })
    });
    let (_, _, body) = ask(u.at, &req(u.at, "GET", "/echo", &["x-one:  v1  ", "X-Tag: a", "x-tag: b"], ""));
    assert_eq!(String::from_utf8(body).unwrap(), "v1|a,b|127.0.0.1");
}
