//! The HTTP rules on the wire, inside TLS with the paired desk's key (the only way in since wave 65, when the
//! kernel's own plain listener and its socket tests went): status codes and closing, heads that must not be
//! smuggled, slow peers (a trickled head or body gets no more than its time from the first byte, 408), a client
//! that never reads its answer, idle connections, half heads that cannot hold the places, and the stop. The
//! parser itself is mcp-wire's (`http` unit tests); these prove the service applies it to a connection.

mod common;
use common::*;
use std::io::Write;
use std::time::{Duration, Instant};

fn head(method: &str, path: &str, extra: &[&str], body: Option<&str>) -> String {
    let mut lines = vec![format!("{method} {path} HTTP/1.1"), String::from("Host: bitsos"), format!("Authorization: Bearer {TOKEN}")];
    lines.extend(extra.iter().map(|s| s.to_string()));
    if let Some(b) = body {
        lines.push(format!("Content-Length: {}", b.len()));
    }
    format!("{}\r\n\r\n{}", lines.join("\r\n"), body.unwrap_or(""))
}

/// Every refusal of a head inside TLS has its status (401, 403, 404, 405, 411, 413, 417, 431, 400) and closes; a body of exactly 256 KB is taken.
/// Only an answer counts as answered (RB-6's proof for the boot confirmation): no refusal moves the count, each
/// answer moves it by one. An Origin 403 comes after the token passed, so only bitsmcp keeps it from counting.
#[test]
fn status_codes_and_closing() {
    let s = paired(3, 4, |_| {});
    // The count once it is `n` and stayed so for a moment (the service sends `answered` after the answer).
    let answered = |n: usize| {
        let got = answered_reaches(&s.seen, n);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!((got, s.seen.answered.load(std::sync::atomic::Ordering::SeqCst)), (n, n), "answered");
    };
    let no_token = format!("POST /mcp HTTP/1.1\r\nHost: bitsos\r\nContent-Length: {}\r\n\r\n{PING}", PING.len());
    let (st, h, closed) = ask(&mut s.conn(), no_token.as_bytes());
    assert!(st == 401 && h.contains("WWW-Authenticate: Bearer") && h.contains("Content-Length: 0") && closed, "{st} {h}");
    for t in ["service-test-tokeN", "service-test-token-", "ervice-test-token", "t"] {
        assert_eq!(ask(&mut s.conn(), request(t, PING).as_bytes()).0, 401, "{t}");
    }
    // A refused request's body is never read as the next request.
    let smuggled = format!("POST /mcp HTTP/1.1\r\nHost: b\r\nContent-Length: 27\r\n\r\nGET /x HTTP/1.1\r\nHost: b\r\n\r\n");
    let (st, _, closed) = ask(&mut s.conn(), smuggled.as_bytes());
    assert!(st == 401 && closed);
    answered(0);
    let blanks = format!("POST /mcp HTTP/1.1\r\nauthorization:   bEaReR {TOKEN}  \r\nContent-Length: {}\r\n\r\n{PING}", PING.len());
    assert_eq!(ask(&mut s.conn(), blanks.as_bytes()).0, 200, "scheme in any case, blanks around");
    answered(1);
    let basic = format!("POST /mcp HTTP/1.1\r\nAuthorization: Basic {TOKEN}\r\nContent-Length: {}\r\n\r\n{PING}", PING.len());
    assert_eq!(ask(&mut s.conn(), basic.as_bytes()).0, 401);
    for (req, want) in [
        (head("POST", "/other", &[], Some(PING)), 404),
        (head("POST", "/mcp/", &[], Some(PING)), 404),
        (head("POST", "/mcp", &["Origin: http://evil.example"], Some(PING)), 403),
        (head("POST", "/mcp", &["Transfer-Encoding: chunked"], None) + "5\r\nhello\r\n0\r\n\r\n", 411),
        (head("POST", "/mcp", &[], None), 411),
        (head("POST", "/mcp", &["Content-Length: 262145"], None), 413),
        (head("POST", "/mcp", &["Content-Length: 18446744073709551621"], None), 413),
        (head("POST", "/mcp", &[&format!("X-Long: {}", "a".repeat(17_000))], Some(PING)), 431),
        (head("POST", "/mcp", &["Expect: tea"], Some(PING)), 417),
    ] {
        let (st, _, closed) = ask(&mut s.conn(), req.as_bytes());
        assert!(st == want && closed, "{want}: got {st} closed={closed} for {}", &req[..req.len().min(80)]);
    }
    for m in ["GET", "DELETE"] {
        let (st, h, closed) = ask(&mut s.conn(), head(m, "/mcp", &[], None).as_bytes());
        assert!(st == 405 && h.contains("Allow: POST") && closed, "{m}: {st} {h}");
    }
    answered(1);
    // A JSON error is an answer (400 with the JSON-RPC error), not a refusal: the connection stays.
    let mut c = s.conn();
    let (st, h, _) = post(&mut c, TOKEN, r#"{"jsonrpc":"2.0","id":1,"method":"#);
    assert!(st == 400 && h.contains("Connection: keep-alive"), "{st} {h}");
    assert_eq!(post(&mut c, TOKEN, PING).0, 200, "the same connection goes on");
    answered(3);
    let shell = format!("{},\"params\":{{\"pad\":\"\"}}}}", &PING[..PING.len() - 1]);
    let full = shell.replace("\"\"", &format!("\"{}\"", "x".repeat(262_144 - shell.len())));
    assert_eq!(post(&mut s.conn(), TOKEN, &full).0, 200, "a body of exactly 256 KB is taken");
    answered(4);
    // Malformed heads: 400 and closed. Conflicting lengths (request smuggling on keep-alive): the rest is never
    // read as a request.
    for bad in ["No colon here", "X-Name : 1", "Content-Length: 12a", "Content-Length: -1", "Content-Length: 1e3", "X-A: 1\r\n folded", "X-\0: 1"] {
        let (st, _, closed) = ask(&mut s.conn(), head("POST", "/mcp", &[bad], None).as_bytes());
        assert!(st == 400 && closed, "{bad:?}");
    }
    let two = format!("POST /mcp HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {}\r\nContent-Length: 5\r\n\r\n{PING}{}", PING.len(), request(TOKEN, PING));
    let (st, _, closed) = ask(&mut s.conn(), two.as_bytes());
    assert!(st == 400 && closed, "conflicting lengths: {st}");
    answered(4);
    // A Connection list with close in it closes; Expect: 100-continue gets its interim answer before the body.
    let (st, _, closed) = ask(&mut s.conn(), head("POST", "/mcp", &["Connection: keep-alive, close"], Some(PING)).as_bytes());
    assert!(st == 200 && closed);
    let mut c = s.conn();
    let full = head("POST", "/mcp", &["Expect: 100-continue"], Some(PING));
    let split = full.find("\r\n\r\n").unwrap() + 4;
    c.write_all(full[..split].as_bytes()).unwrap();
    let (st, _, body) = answer(&mut c);
    assert!(st == 100 && body.is_empty(), "{st}");
    c.write_all(full[split..].as_bytes()).unwrap();
    assert_eq!(answer(&mut c).0, 200);
    answered(6);
    s.end();
}

/// A head or a body trickled in byte by byte gets 408 at slow_ns from its first byte, and another client is served meanwhile.
#[test]
fn trickled_heads_and_bodies_get_408() {
    let s = paired(3, 4, |l| l.slow_ns = 1_500_000_000);
    let full = request(TOKEN, PING);
    let mut c = s.conn();
    let t0 = Instant::now();
    // One byte every 100 ms: each byte would keep a per-read timeout alive for ever.
    let mut sent = 0;
    let mut got = None;
    // The handshake first (it needs the service's answers), then short reads between the bytes.
    let inner = &mut c.s;
    while inner.conn.is_handshaking() {
        inner.conn.complete_io(&mut inner.sock).unwrap();
    }
    c.sock.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
    while sent < full.len() - 1 && t0.elapsed() < Duration::from_secs(6) {
        if c.write_all(&full.as_bytes()[sent..sent + 1]).is_err() {
            break;
        }
        sent += 1;
        std::thread::sleep(Duration::from_millis(100));
        // Meanwhile another client is served at once.
        if sent == 5 {
            assert_eq!(post(&mut s.conn(), TOKEN, PING).0, 200, "a trickling peer holds no one up");
        }
        let mut b = [0u8; 64];
        if let Ok(n) = std::io::Read::read(&mut c, &mut b)
            && n > 0
        {
            got = Some(String::from_utf8_lossy(&b[..n]).into_owned());
            break;
        }
    }
    let ms = t0.elapsed().as_millis();
    assert!(got.as_deref().is_some_and(|g| g.starts_with("HTTP/1.1 408")) && (1400..4000).contains(&ms), "408 at slow_ns from the first byte, not later ({ms} ms, {sent} of {} bytes): {got:?}", full.len());
    // A body that never completes is the same 408.
    let mut c = s.conn();
    let t0 = Instant::now();
    c.write_all(head("POST", "/mcp", &["Content-Length: 50"], None).as_bytes()).unwrap();
    c.write_all(b"{").unwrap();
    let (st, _, _) = answer(&mut c);
    let ms = t0.elapsed().as_millis();
    assert!(st == 408 && (1400..4000).contains(&ms), "{ms} ms: {st}");
    s.end();
}

/// The ways a request arrives on a kept-alive connection: in single bytes with short pauses (well within
/// slow_ns), with LF-only line ends, after an empty line, as HTTP/1.0 (answered, then closed); a refused request
/// among pipelined ones closes the connection and the request behind it is never answered.
#[test]
fn ways_a_request_arrives() {
    let s = paired(3, 4, |_| {});
    let mut c = s.conn();
    for b in request(TOKEN, PING).as_bytes() {
        c.write_all(std::slice::from_ref(b)).unwrap();
        c.flush().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(answer(&mut c).0, 200, "a request in single bytes");
    let lf = format!("POST /mcp HTTP/1.1\nHost: bitsos\nAuthorization: Bearer {TOKEN}\nContent-Length: {}\n\n{PING}", PING.len());
    c.write_all(lf.as_bytes()).unwrap();
    assert_eq!(answer(&mut c).0, 200, "LF-only line ends");
    c.write_all(format!("\r\n{}", request(TOKEN, PING)).as_bytes()).unwrap();
    assert_eq!(answer(&mut c).0, 200, "an empty line before the request");
    let old = request(TOKEN, PING).replacen("HTTP/1.1", "HTTP/1.0", 1);
    let (st, _, closed) = ask(&mut c, old.as_bytes());
    assert!(st == 200 && closed, "HTTP/1.0: {st} closed={closed}");
    let mut c = s.conn();
    let two = format!("{}{}", head("POST", "/other", &[], Some(PING)), request(TOKEN, PING));
    c.write_all(two.as_bytes()).unwrap();
    assert_eq!(answer(&mut c).0, 404);
    // The end, not silence: the read timeout would give Err too, so it must come at once and with no byte.
    c.tcp().set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let t = Instant::now();
    let end = answer_or_end(&mut c);
    assert!(matches!(&end, Err(b) if b.is_empty()) && t.elapsed() < Duration::from_secs(2), "the request behind a refused one: {end:?} after {:?}", t.elapsed());
    s.end();
}

/// Every place busy (a whole head, the body still coming): none gives way; a newcomer waits and is served once
/// one is idle again. When nothing can give way within full_ns, the newcomer is closed, not sooner.
#[test]
fn busy_places_hold_and_a_newcomer_waits_then_is_closed() {
    let s = paired(3, 4, |l| l.full_ns = 1_500_000_000);
    let busy = |s: &Started| -> Vec<(Tls13, Vec<u8>)> {
        (0..3)
            .map(|_| {
                let mut c = s.conn();
                let req = request(TOKEN, PING).into_bytes();
                let cut = req.len() - 5;
                c.write_all(&req[..cut]).unwrap();
                c.flush().unwrap();
                (c, req[cut..].to_vec())
            })
            .collect()
    };
    let auths = |n: usize| {
        let end = Instant::now() + Duration::from_secs(3);
        while s.seen.auths.load(std::sync::atomic::Ordering::SeqCst) < n && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let got = s.seen.auths.load(std::sync::atomic::Ordering::SeqCst);
        assert!(got >= n, "only {got} of {n} heads judged within 3 s: the places are not busy yet");
    };
    let mut held = busy(&s);
    // Each head judged (one token check each): the three are busy now.
    auths(3);
    let (port, server, desk) = (s.port, s.server.clone(), s.desk.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let fourth = std::thread::spawn(move || {
        let mut c = tls_client(port, &server, Some(&desk));
        tx.send(post(&mut c, TOKEN, PING).0).unwrap();
    });
    assert!(rx.recv_timeout(Duration::from_millis(500)).is_err(), "a newcomer was served while every place was busy");
    for (c, last) in held.iter_mut() {
        c.write_all(last).unwrap();
        assert_eq!(answer(c).0, 200, "a busy connection was pushed out");
    }
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(200), "the newcomer once a place is idle");
    fourth.join().unwrap();
    // Busy again (idle ones give way to these): a newcomer is closed after full_ns, not sooner.
    let mut held = busy(&s);
    auths(7);
    let t0 = Instant::now();
    let mut late = s.plain();
    assert!(ended(&mut late, 5000), "the newcomer was not closed");
    let ms = t0.elapsed().as_millis();
    assert!((1300..4000).contains(&ms), "closed after full_ns, not sooner ({ms} ms)");
    for (c, last) in held.iter_mut() {
        c.write_all(last).unwrap();
        assert_eq!(answer(c).0, 200);
    }
    s.end();
}

/// A client that never reads its 3.5 MB answer holds no other client up.
#[test]
fn a_client_that_never_reads_holds_no_one_up() {
    let s = paired(3, 4, |_| {});
    // Asks for 3.5 MB and reads nothing.
    let mut lazy = s.conn();
    lazy.write_all(request(TOKEN, r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"hw_info","arguments":{"section":"big"}}}"#).as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let t = Instant::now();
    for _ in 0..5 {
        let (st, _, j) = post(&mut s.conn(), TOKEN, CALL);
        assert!(st == 200 && text(&j) == "cpu facts for cpu", "{st}");
    }
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    drop(lazy);
    s.end();
}

/// A connection idle for idle_ns is closed.
#[test]
fn idle_connections_are_closed() {
    let s = paired(3, 4, |l| l.idle_ns = 1_500_000_000);
    let mut c = s.conn();
    assert_eq!(post(&mut c, TOKEN, PING).0, 200);
    let t0 = Instant::now();
    assert!(ended(&mut c, 10_000), "an idle connection stays open");
    assert!(t0.elapsed() >= Duration::from_millis(1400), "idle close after idle_ns ({:?})", t0.elapsed());
    s.end();
}

/// Half heads on every place (V1's slow-loris case for the evict rule): a newcomer gets a place once the oldest
/// half head had `first_ns`, and an idle connection gives way before a half head does.
#[test]
fn half_heads_cannot_hold_the_places() {
    let s = paired(3, 4, |_| {});
    let mut holders: Vec<_> = (0..3).map(|_| s.conn()).collect();
    for h in holders.iter_mut() {
        h.write_all(b"P").unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let end = Instant::now() + Duration::from_secs(2);
    while s.svc.connections() < 3 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(s.svc.connections(), 3);
    let t = Instant::now();
    let mut c = s.conn();
    assert_eq!(post(&mut c, TOKEN, PING).0, 200, "a real client gets a place");
    let ms = t.elapsed().as_millis();
    assert!((700..4000).contains(&ms), "a half head keeps its place for first_ns, then gives way ({ms} ms)");
    assert!(ended(&mut holders[0], 2000), "the oldest half head gave way");
    // An idle connection gives way before a half head does.
    let mut next = s.conn();
    next.write_all(request(TOKEN, PING).as_bytes()).unwrap();
    assert!(ended(&mut c, 3000), "the idle connection gave way");
    assert_eq!(answer(&mut next).0, 200);
    assert!(!ended(&mut holders[1], 100) && !ended(&mut holders[2], 100), "the half heads stay while something is idle");
    s.end();
}

/// The stop ends every connection thread and closes a kept-alive connection.
#[test]
fn stop_ends_the_service() {
    let s = paired(3, 4, |_| {});
    let mut kept = s.conn();
    assert_eq!(post(&mut kept, TOKEN, PING).0, 200);
    s.svc.stop();
    let end = Instant::now() + Duration::from_secs(5);
    while s.svc.threads() > 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(s.svc.threads(), 0, "connection threads still run after the stop");
    assert!(ended(&mut kept, 2000), "the connection kept alive is closed");
    s.end();
}
