//! bitsmcp over real sockets against a fake gate (the kernel's gate commands with two fake tools): the MCP side
//! inside TLS (the token through `auth`, answers built by the kernel's own rpc code, dropped and installer tools,
//! `answered` after each answer, eviction of the idlest connection), the one-time pairing over plain HTTP (asked
//! at the keyboard, the only thing plain HTTP carries) and TLS only after it. The HTTP rules on the wire are in
//! `wire.rs`.

mod common;
use bitsmcp::serve;
use common::*;
use mcp_wire::Json;
use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use std::time::Duration;

#[test]
fn protocol_tools_and_token() {
    let s = paired(3, 4, |_| {});
    let mut c = s.conn();
    let (st, head, j) = post(&mut c, TOKEN, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2099-01-01"}}"#);
    assert!(st == 200 && head.contains("Connection: keep-alive"), "{st} {head}");
    assert_eq!(j.get("result").and_then(|r| r.get("protocolVersion")).and_then(Json::as_str), Some(mcp_wire::rpc::PROTOCOL));
    // A client learns from the instructions that power stays at the machine and that reboot answers first.
    let ins = j.get("result").and_then(|r| r.get("instructions")).and_then(Json::as_str).unwrap();
    assert!(ins.contains("There is no poweroff tool.") && ins.contains("reboot answers before it restarts."), "{ins}");
    let (st, _, j) = post(&mut c, TOKEN, r#"{"jsonrpc":"2.0","id":"two","method":"tools/list"}"#);
    let tools = j.get("result").and_then(|r| r.get("tools")).and_then(Json::as_array).unwrap();
    let names: Vec<&str> = tools.iter().filter_map(|t| t.get("name").and_then(Json::as_str)).collect();
    assert!(st == 200 && names == ["access_status", "hw_info", "reload", "request_access"], "{names:?}");
    assert_eq!(tools[0].get("annotations").unwrap().to_string(), r#"{"readOnlyHint":true,"destructiveHint":false,"owner":"MC","safety":"read"}"#);
    let (_, _, j) = post(&mut c, TOKEN, CALL);
    assert_eq!((text(&j).as_str(), is_error(&j)), ("cpu facts for cpu", Some(false)));
    assert!(s.seen.calls.lock().unwrap()[0].starts_with("hw_info {\"section\":\"cpu\"} 127.0.0.1:"), "{:?}", s.seen.calls.lock().unwrap());
    // The argument check is the kernel server's: a wrong type never reaches the gate.
    let (_, _, j) = post(&mut c, TOKEN, r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"hw_info","arguments":{"section":5}}}"#);
    assert_eq!(j.get("error").and_then(|e| e.get("code")).and_then(Json::as_f64), Some(-32602.0));
    let (_, _, j) = post(&mut c, TOKEN, r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"reload","arguments":{"url":"http://10.0.2.2/"}}}"#);
    assert!(is_error(&j) == Some(true) && text(&j).starts_with("Refused: reload goes to the installer") && text(&j).contains("EPERM"), "{}", text(&j));
    let (_, _, j) = post(&mut c, TOKEN, r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"run","arguments":{"path":"/bin/sh"}}}"#);
    assert!(is_error(&j) == Some(true) && text(&j).starts_with("Refused: run is not offered by the user-space MCP service"), "{}", text(&j));
    assert!(!text(&j).contains("mcp=kernel") && text(&j).contains("full access"), "the refusal names the way that exists: {}", text(&j));
    let (_, _, j) = post(&mut c, TOKEN, r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"typo","arguments":{}}}"#);
    assert!(j.get("error").and_then(|e| e.get("message")).and_then(Json::as_str).unwrap().starts_with("Unknown tool: typo"));
    assert_eq!(answered_reaches(&s.seen, 7), 7, "answered after each authenticated answer");
    // A wrong token: 401 and closed, nothing answered.
    let mut bad = s.conn();
    let (st, head, _) = post(&mut bad, "wrong-token-12345", r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
    assert!(st == 401 && head.contains("WWW-Authenticate: Bearer") && head.contains("Connection: close"), "{st} {head}");
    let mut nf = s.conn();
    nf.write_all(b"GET /other HTTP/1.1\r\n\r\n").unwrap();
    assert_eq!(answer(&mut nf).0, 404);
    // Pipelining: two requests in one write, answered in order.
    let two = format!("{}{}", request(TOKEN, r#"{"jsonrpc":"2.0","id":10,"method":"ping"}"#), request(TOKEN, r#"{"jsonrpc":"2.0","id":11,"method":"ping"}"#));
    c.write_all(two.as_bytes()).unwrap();
    assert!(answer(&mut c).2.contains("\"id\":10") && answer(&mut c).2.contains("\"id\":11"));
    assert_eq!(answered_reaches(&s.seen, 9), 9);
    s.end();
}

/// B5 (audit, wave 64): a head of many Authorization lines (from anyone in the network, before any sign-in) is a
/// malformed head: 400 and closed, and the gate is not asked once; one line is asked once. On plain HTTP before
/// the pairing (the one plain thing left) and inside TLS after it: the same parser judges both.
#[test]
fn many_authorization_lines_are_400_without_a_check() {
    let guesses: String = (0..300).map(|i| format!("Authorization: Bearer guess-{i:06}-token\r\n")).collect();
    let many = format!("POST /mcp HTTP/1.1\r\nHost: bitsos\r\n{guesses}Content-Length: {}\r\n\r\n{PING}", PING.len());
    let twice = format!("POST /mcp HTTP/1.1\r\nHost: bitsos\r\nAuthorization: Bearer {TOKEN}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {}\r\n\r\n{PING}", PING.len());
    let s = unpaired(3, 4, |_| {});
    let (st, h, closed) = ask(&mut s.plain(), many.as_bytes());
    assert!(st == 400 && h.contains("Connection: close") && closed, "{st} {h}");
    assert_eq!(s.seen.auths.load(Ordering::SeqCst), 0, "a malformed head asks the gate nothing");
    assert_eq!(ask(&mut s.plain(), twice.as_bytes()).0, 400, "the right token twice is a malformed head too");
    assert_eq!(s.seen.auths.load(Ordering::SeqCst), 0);
    // Plain HTTP carries only the pairing: anything else is 403 before its token is checked; a pairing's one
    // line is one check.
    assert_eq!(ask(&mut s.plain(), request(TOKEN, PING).as_bytes()).0, 403);
    assert_eq!(s.seen.auths.load(Ordering::SeqCst), 0, "a plain request that is no pairing asks the gate nothing");
    assert_eq!(post(&mut s.plain(), "wrong-token-12345", &pair_body(&s.desk.1)).0, 401);
    assert_eq!(s.seen.auths.load(Ordering::SeqCst), 1, "one line, one check");
    s.end();
    let s = paired(3, 4, |_| {});
    let (st, _, closed) = ask(&mut s.conn(), many.as_bytes());
    assert!(st == 400 && closed, "{st}");
    assert_eq!(ask(&mut s.conn(), twice.as_bytes()).0, 400);
    assert_eq!(s.seen.auths.load(Ordering::SeqCst), 0, "inside TLS neither asks the gate");
    assert_eq!(post(&mut s.conn(), TOKEN, PING).0, 200);
    assert_eq!(s.seen.auths.load(Ordering::SeqCst), 1);
    s.end();
}

/// Audit point 4 (wave 65, bitsmcp the only way in): before the pairing, hosts that loop plain requests with a
/// wrong token on every other place take no gate session and cause no token check; the pairing on the free place
/// gets the one gate session at once.
#[test]
fn plain_requests_before_the_pairing_hold_no_gate_session() {
    let s = unpaired(3, 1, |_| {});
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let refused = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let loops: Vec<_> = (0..2)
        .map(|_| {
            let (stop, refused, port) = (stop.clone(), refused.clone(), s.port);
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let mut c = Conn::new(std::net::TcpStream::connect(("127.0.0.1", port)).unwrap());
                    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                    // After the pairing plain HTTP gets no byte: the loop goes on until it is stopped.
                    if c.write_all(request("wrong-token-12345", CALL).as_bytes()).is_ok() && answer_or_end(&mut c).is_ok_and(|a| a.0 == 403) {
                        refused.fetch_add(1, Ordering::SeqCst);
                    }
                }
            })
        })
        .collect();
    let end = std::time::Instant::now() + Duration::from_secs(3);
    while refused.load(Ordering::SeqCst) < 20 && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(refused.load(Ordering::SeqCst) >= 20, "the loops were not refused with 403");
    assert_eq!(s.seen.auths.load(Ordering::SeqCst), 0, "a plain request that is no pairing caused a token check");
    let t = std::time::Instant::now();
    let (st, _, j) = post(&mut s.plain(), TOKEN, &pair_body(&s.desk.1));
    assert!(st == 200 && j.get("result").is_some() && s.tls.on(), "{st} {}", j.to_string());
    assert!(t.elapsed() < Duration::from_secs(2), "the pairing waited {:?} for the gate session", t.elapsed());
    assert_eq!(s.seen.auths.load(Ordering::SeqCst), 1, "only the pairing's token was checked");
    stop.store(true, Ordering::SeqCst);
    for l in loops {
        l.join().unwrap();
    }
    s.end();
}

/// Audit point 4, the pairing's own path: a host that loops pairings with a wrong token on every place holds at most
/// one place and gate session at a time (each wrong token holds the session `AUTH_FAIL_NS` in the kernel, then its
/// address waits as long and gets 429 meanwhile), so the pairing from another address gets a place and the one
/// session at once, and the token checks stay bounded.
#[test]
fn wrong_pairings_from_one_address_hold_one_place() {
    use std::net::Ipv4Addr;
    let s = unpaired(3, 1, |_| {});
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let statuses = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let other = bitsmcp::cert::generate(&ring::rand::SystemRandom::new(), "not-the-desk").unwrap().1;
    let t0 = std::time::Instant::now();
    let loops: Vec<_> = (0..3)
        .map(|_| {
            let (stop, statuses, port, body) = (stop.clone(), statuses.clone(), s.port, pair_body(&other));
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let mut c = connect_from(Ipv4Addr::new(127, 0, 0, 2), port);
                    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                    // After the pairing plain HTTP gets no byte: the loop goes on until it is stopped.
                    if c.write_all(request("wrong-token-12345", &body).as_bytes()).is_ok()
                        && let Ok(a) = answer_or_end(&mut c)
                    {
                        statuses.lock().unwrap().push(a.0);
                    }
                }
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(1500));
    let (seen, auths, ms) = (statuses.lock().unwrap().clone(), s.seen.auths.load(Ordering::SeqCst), t0.elapsed().as_millis() as usize);
    assert!(seen.iter().filter(|&&st| st == 401).count() >= 3, "the wrong pairings did not reach the gate: {seen:?}");
    assert!(seen.iter().all(|&st| st == 401 || st == 429) && seen.contains(&429), "the address was not kept back: {seen:?}");
    // One check per address at a time, each followed by as long a pause: about one per 200 ms.
    assert!(auths <= ms / 200 + 2, "{auths} token checks in {ms} ms");
    let t = std::time::Instant::now();
    let (st, _, j) = post(&mut connect_from(Ipv4Addr::LOCALHOST, s.port), TOKEN, &pair_body(&s.desk.1));
    assert!(st == 200 && j.get("result").is_some() && s.tls.on(), "{st} {}", j.to_string());
    assert!(t.elapsed() < Duration::from_secs(1), "the pairing waited {:?} for a place and the session", t.elapsed());
    stop.store(true, Ordering::SeqCst);
    for l in loops {
        l.join().unwrap();
    }
    s.end();
}

/// A plain pairing's body comes through the reader every request uses: `100 Continue` first when the client waits
/// for it, and 408 (then the end) when the body is not whole within `slow_ns` from the first byte.
#[test]
fn a_plain_pairing_gets_100_continue_and_408() {
    let s = unpaired(3, 4, |l| l.slow_ns = 600_000_000);
    let body = pair_body(&s.desk.1);
    let head = |expect: &str| format!("POST /mcp HTTP/1.1\r\nHost: bitsos\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\n{expect}Content-Length: {}\r\n\r\n", body.len());
    let mut c = s.plain();
    let t = std::time::Instant::now();
    c.write_all(head("").as_bytes()).unwrap();
    c.write_all(&body.as_bytes()[..10]).unwrap();
    let (st, _, _) = answer(&mut c);
    assert!(st == 408 && (500..3000).contains(&t.elapsed().as_millis()), "{st} after {:?}", t.elapsed());
    assert!(ended(&mut c, 3000) && !s.tls.on() && s.seen.pairs.load(Ordering::SeqCst) == 0, "a pairing without its whole body went on");
    let mut c = s.plain();
    c.write_all(head("Expect: 100-continue\r\n").as_bytes()).unwrap();
    assert_eq!(answer(&mut c).0, 100, "no 100 Continue before the body");
    c.write_all(body.as_bytes()).unwrap();
    let (st, _, b) = answer(&mut c);
    assert!(st == 200 && b.contains("\"paired\"") && s.tls.on(), "{st} {b}");
    s.end();
}

#[test]
fn the_idlest_gives_way() {
    let s = paired(3, 4, |l| l.first_ns = 200_000_000);
    let mut cs: Vec<_> = (0..3).map(|_| s.conn()).collect();
    for c in cs.iter_mut() {
        assert_eq!(post(c, TOKEN, PING).0, 200);
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let mut fourth = s.conn();
    assert_eq!(post(&mut fourth, TOKEN, PING).0, 200);
    // The first (idle longest) was closed; the others still answer.
    assert!(ended(&mut cs[0], 3000), "the idlest connection is still open");
    assert_eq!(post(&mut cs[2], TOKEN, PING).0, 200);
    s.end();
}

#[test]
fn a_request_waiting_for_a_session_is_not_evicted() {
    // One gate session, two connections: the second request waits for the session the slow first one holds.
    let s = paired(2, 1, |l| {
        l.conns = 2;
        l.first_ns = 100_000_000;
    });
    let slow = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"hw_info","arguments":{"section":"slow"}}}"#;
    let ping = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
    let mut a = s.conn();
    a.write_all(request(TOKEN, slow).as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let mut b = s.conn();
    b.write_all(request(TOKEN, ping).as_bytes()).unwrap();
    // b's head is complete and it waits for the session; a third connection must not push it out.
    std::thread::sleep(Duration::from_millis(300));
    let mut c = s.conn();
    assert_eq!(answer(&mut a).0, 200);
    assert_eq!(answer(&mut b).0, 200, "the waiting request was dropped");
    // a is idle now and gave way to c.
    assert_eq!(post(&mut c, TOKEN, ping).0, 200);
    s.end();
}

#[test]
fn public_peers_and_private_ones() {
    use std::net::IpAddr;
    for ok in ["10.1.2.3", "127.0.0.1", "172.16.0.1", "172.31.255.255", "192.168.0.7", "169.254.1.1"] {
        assert!(serve::private(ok.parse::<IpAddr>().unwrap()), "{ok}");
    }
    for no in ["8.8.8.8", "172.32.0.1", "192.169.0.1", "100.64.0.1"] {
        assert!(!serve::private(no.parse::<IpAddr>().unwrap()), "{no}");
    }
}

// --- MC-8b: mutual TLS with pinned keys and the one-time pairing ------------------------------------------------

#[test]
fn pairing_once_then_tls_only() {
    use bitsmcp::{cert, keys};
    let s = unpaired(3, 4, |_| {});
    let stranger = cert::generate(&ring::rand::SystemRandom::new(), "bitsos-desk").unwrap();
    // Unpaired: plain HTTP carries only the pairing, which needs the token and Georg's yes at the keyboard.
    let mut c = s.plain();
    assert_eq!(post(&mut c, TOKEN, CALL).0, 403, "a tool call over plain HTTP");
    let mut w = s.plain();
    assert_eq!(post(&mut w, "wrong", &pair_body(&s.desk.1)).0, 401);
    assert!(!s.tls.on() && s.seen.pairs.load(Ordering::SeqCst) == 0, "a wrong token asks nobody");
    // The address waits that long after a wrong token (its 429 meanwhile: access.rs).
    std::thread::sleep(Duration::from_nanos(mcp_wire::gate::AUTH_FAIL_NS));
    let mut c = s.plain();
    let (st, head, j) = post(&mut c, TOKEN, &pair_body(&s.desk.1));
    let r = j.get("result").unwrap_or_else(|| panic!("{}", j.to_string()));
    assert!(st == 200 && head.contains("Connection: close"), "{st} {head}");
    assert_eq!(s.seen.pairs.load(Ordering::SeqCst), 1, "asked at the keyboard before anything was written");
    assert_eq!(r.get("paired").and_then(Json::as_str), Some(cert::fingerprint(&s.desk.1).as_str()));
    assert_eq!(r.get("server_certificate").and_then(Json::as_str).and_then(mcp_wire::b64::decode), Some(s.server.clone()));
    assert_eq!(r.get("server_fingerprint").and_then(Json::as_str), Some(s.tls.fingerprint().as_str()));
    assert!(s.tls.on());
    // From now: plain HTTP gets no byte, not even a status.
    assert_eq!(all_after(&mut s.plain(), request(TOKEN, CALL).as_bytes()), b"", "plain HTTP after the pairing");
    // The paired key: MCP as before, the token still the kernel's to judge.
    let mut t = s.conn();
    assert_eq!(text(&post(&mut t, TOKEN, CALL).2), "cpu facts for cpu");
    assert_eq!(post(&mut t, "wrong", CALL).0, 401);
    // A second pairing over TLS is refused (MC-9 confirms more), and the stranger's key stays unpaired.
    let mut t = s.conn();
    let (_, _, j) = post(&mut t, TOKEN, &pair_body(&stranger.1));
    assert!(j.get("error").and_then(|e| e.get("message")).and_then(Json::as_str).is_some_and(|m| m.starts_with("pairing is closed")), "{}", j.to_string());
    // A key that is not paired, or none: the handshake fails and no HTTP byte comes.
    for who in [Some(&stranger), None] {
        let mut x = tls_client(s.port, &s.server, who);
        let got = all_after(&mut x, request(TOKEN, CALL).as_bytes());
        assert!(got.is_empty(), "an unpaired client got {:?}", String::from_utf8_lossy(&got));
    }
    // A client pinned to another server key refuses this one.
    let mut x = tls_client(s.port, &stranger.1, Some(&s.desk));
    assert!(x.write_all(request(TOKEN, CALL).as_bytes()).and_then(|()| x.flush()).is_err() || x.read(&mut [0u8; 16]).is_err());
    // The next start: the pairing kept, TLS from the first connection, no second one-time pairing.
    let k = keys::open(&s.dir).unwrap();
    assert!(k.paired == vec![s.desk.1.clone()] && k.slot.is_none() && k.cert == s.server);
    s.end();
}

/// host/mcp's own tools against the service (node:tls against rustls): pair.mjs pairs and pins, mcp-call.mjs
/// --tls calls, plain HTTP is off, another client key gets nothing, another server key is refused loudly.
#[test]
fn the_host_tools_pair_pin_and_refuse() {
    use bitsmcp::{keys, tls::Tls};
    use std::process::Command;
    use std::sync::Arc;
    let node = Command::new("node").arg("--version").output();
    assert!(node.is_ok(), "node is needed for host/mcp's pair.mjs and mcp-call.mjs (pacman -S nodejs): {node:?}");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let (store, other) = (key_dir("node-store"), key_dir("node-other"));
    let st = store.to_str().unwrap();
    let run = |args: &[&str]| -> (i32, String) {
        let o = Command::new("node").current_dir(&root).env("BITSOS_TOKEN", TOKEN).args(args).output().unwrap();
        (o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let s = unpaired(3, 4, |_| {});
    let host = format!("127.0.0.1:{}", s.port);
    let (rc, out) = run(&["host/mcp/mcp-call.mjs", &host, "hw_info", "{}", "--tls", st]);
    assert!(rc == 2 && out.contains("pair first"), "--tls before the pairing: {rc} {out}");
    let (rc, out) = run(&["host/mcp/pair.mjs", &host, "--store", st]);
    assert!(rc == 2 && out.contains("--expect <sha256> is needed") && !s.tls.on(), "pair.mjs without --expect: {rc} {out}");
    let (rc, out) = run(&["host/mcp/pair.mjs", &host, "--store", st, "--expect", "00"]);
    assert!(rc == 1 && out.contains("not the expected 00") && !s.tls.on(), "a wrong --expect pairs nothing: {rc} {out}");
    let (rc, out) = run(&["host/mcp/pair.mjs", &host, "--store", st, "--expect", &s.tls.fingerprint()]);
    assert!(rc == 0 && out.contains(&s.tls.fingerprint()) && s.tls.on(), "pair.mjs: {rc} {out}");
    let (rc, out) = run(&["host/mcp/mcp-call.mjs", &host, "hw_info", r#"{"section":"cpu"}"#, "--tls", st]);
    assert!(rc == 0 && out.contains("cpu facts for cpu"), "mcp-call.mjs --tls: {rc} {out}");
    let (rc, out) = run(&["host/mcp/mcp-call.mjs", &host, "hw_info", "{}"]);
    assert!(rc == 2 && !out.contains("cpu facts"), "plain after the pairing: {rc} {out}");
    let (rc, out) = run(&["host/mcp/pair.mjs", &host, "--store", st]);
    assert!(rc == 2 && out.contains("paired already"), "a second pairing: {rc} {out}");
    // Another client key with the right pin: the handshake fails, nothing answers.
    std::fs::create_dir_all(other.join("pins")).unwrap();
    for e in std::fs::read_dir(store.join("pins")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), other.join("pins").join(e.file_name())).unwrap();
    }
    let o = other.to_str().unwrap();
    let (rc, out) = run(&["-e", "import('./host/mcp/mcp-keys.mjs').then((m) => m.clientKey(process.argv[1], { make: true }))", o]);
    assert_eq!(rc, 0, "{out}");
    let (rc, out) = run(&["host/mcp/mcp-call.mjs", &host, "hw_info", "{}", "--tls", o]);
    assert!(rc == 2 && !out.contains("cpu facts"), "an unpaired client key: {rc} {out}");
    let dir = s.dir.clone();
    s.svc.stop();
    // The service's key made anew (the paired client kept): the host tool refuses it before sending anything.
    let dir2 = key_dir("node-new");
    std::fs::create_dir_all(dir2.join(keys::PAIRED)).unwrap();
    std::fs::copy(dir.join(keys::PAIRED).join(keys::FIRST), dir2.join(keys::PAIRED).join(keys::FIRST)).unwrap();
    let tls2 = Arc::new(Tls::new(keys::open(&dir2).unwrap()).unwrap());
    assert!(tls2.on() && tls2.cert() != s.tls.cert());
    let s2 = serving(tls2, dir2.clone(), 3, 4, |_| {});
    let (rc, out) = run(&["host/mcp/mcp-call.mjs", &format!("127.0.0.1:{}", s2.port), "hw_info", "{}", "--tls", st]);
    assert!(rc == 2 && out.contains("ANOTHER KEY") && out.contains("Nothing was sent"), "a changed server key: {rc} {out}");
    assert!(s2.seen.calls.lock().unwrap().is_empty(), "nothing reached the gate");
    s2.end();
    for d in [&dir, &dir2, &store, &other] {
        let _ = std::fs::remove_dir_all(d);
    }
}

fn pair_error(j: &Json) -> String {
    j.get("error").and_then(|e| e.get("message")).and_then(Json::as_str).map(String::from).unwrap_or_else(|| format!("no error: {}", j.to_string()))
}

/// Hostile or unusable pairing requests are answered with a JSON-RPC error, ask nobody at the keyboard and do not
/// spend the one pairing; a failed write spends it and says so (no false "a client is paired").
#[test]
fn hostile_pairings_spend_nothing() {
    use bitsmcp::{cert, keys, tls::Tls};
    let s = unpaired(3, 4, |_| {});
    let desk = &s.desk;
    let mut forged = desk.1.clone();
    *forged.last_mut().unwrap() ^= 1;
    let mut huge = desk.1.clone();
    huge.resize(cert::CERT_MAX + 1, 0);
    let own = s.tls.cert().to_vec();
    let bodies = [
        String::from(r#"{"jsonrpc":"2.0","id":7,"method":"bitsos/pair"}"#),
        String::from(r#"{"jsonrpc":"2.0","id":7,"method":"bitsos/pair","params":{"certificate":"%%% not base64 %%%"}}"#),
        String::from(r#"{"jsonrpc":"2.0","id":7,"method":"bitsos/pair","params":{"certificate":""}}"#),
        String::from(r#"{"jsonrpc":"2.0","id":7,"method":"bitsos/pair","params":{"certificate":17}}"#),
        pair_body(b"no certificate at all"),
        pair_body(&forged),
        pair_body(&huge),
        pair_body(&own),
    ];
    for b in &bodies {
        let (st, _, j) = post(&mut s.plain(), TOKEN, b);
        let m = pair_error(&j);
        assert!(st == 200 && !m.starts_with("no error"), "{st} {m}");
        assert!(!s.tls.on(), "a hostile pairing paired: {}", &b[..b.len().min(120)]);
    }
    assert_eq!(s.seen.pairs.load(Ordering::SeqCst), 0, "nobody was asked about a pairing that cannot be made");
    let (_, _, j) = post(&mut s.plain(), TOKEN, &pair_body(&desk.1));
    assert!(j.get("result").is_some() && s.tls.on(), "the right pairing after the hostile ones: {}", j.to_string());
    let desk1 = desk.1.clone();
    s.end();

    // A slot that cannot be written (opened read-only here): the write fails, the slot is spent and the next
    // pairing is told that, not that a client is paired.
    let dir = key_dir("hostile-write");
    let mut k = keys::open(&dir).unwrap();
    k.slot = Some(std::fs::File::open(dir.join(keys::PAIRED).join(keys::FIRST)).unwrap());
    let tls = Tls::new(k).unwrap();
    let e = tls.pair(&desk1).unwrap_err();
    assert!(matches!(e, bitsmcp::tls::Refused::Write(_)), "{e:?}");
    assert_eq!(tls.pair(&desk1).unwrap_err(), bitsmcp::tls::Refused::Spent);
    assert!(!tls.on() && tls.pair(&desk1).unwrap_err().text().contains("restart"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// After the pairing: clients that stall in the handshake (3 bytes of a TLS record and silence) give way like
/// idle plain ones, garbage that starts like TLS is closed silently, and the paired client is still served.
#[test]
fn stalled_and_garbage_handshakes_give_way() {
    let s = paired(3, 4, |l| l.first_ns = 200_000_000);
    let rng = ring::rand::SystemRandom::new();
    let stalled: Vec<Plain> = (0..4)
        .map(|_| {
            let mut x = s.plain();
            x.write_all(&[0x16, 0x03, 0x01]).unwrap();
            x
        })
        .collect();
    std::thread::sleep(Duration::from_millis(400));
    let mut t = s.conn();
    assert_eq!(text(&post(&mut t, TOKEN, CALL).2), "cpu facts for cpu", "the paired client behind stalled handshakes");
    drop(t);
    for _ in 0..3 {
        let mut g = s.plain();
        let mut junk = vec![0x16u8];
        let mut more = [0u8; 300];
        ring::rand::SecureRandom::fill(&rng, &mut more).unwrap();
        junk.extend_from_slice(&more);
        // At most a TLS alert record (content type 21), never an HTTP byte.
        let got = all_after(&mut g, &junk);
        assert!(got.is_empty() || (got[0] == 0x15 && got.len() <= 64), "garbage got {got:?}");
    }
    let mut t = s.conn();
    assert_eq!(text(&post(&mut t, TOKEN, CALL).2), "cpu facts for cpu", "the service after the garbage");
    assert!(s.svc.connections() <= 3, "more connections than allowed: {}", s.svc.connections());
    drop(stalled);
    s.end();
}

/// A plain request whose head came in before another connection paired, and whose body only after: no answer.
#[test]
fn a_plain_request_in_flight_ends_with_the_pairing() {
    let s = unpaired(3, 4, |_| {});
    let req = request(TOKEN, CALL);
    let cut = req.find("\r\n\r\n").unwrap() + 4;
    let mut p = s.plain();
    p.write_all(&req.as_bytes()[..cut]).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(post(&mut s.plain(), TOKEN, &pair_body(&s.desk.1)).2.get("result").is_some() && s.tls.on());
    let calls = s.seen.calls.lock().unwrap().len();
    assert_eq!(all_after(&mut p, &req.as_bytes()[cut..]), b"" as &[u8], "the plain request was answered after the pairing");
    assert_eq!(s.seen.calls.lock().unwrap().len(), calls, "the plain request reached the gate");
    s.end();
}
