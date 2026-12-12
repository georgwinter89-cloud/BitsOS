//! bitspkgd on the host: the socket's ops on a scratch root (no mirror: R9), the peer rule (this test runs as a
//! user that is not root and not the compositor: it may only read), the keys registered with settingsd, and a
//! reader answering while a changing run holds the service.

use bitspkg::clean::{SockDir, start_settingsd};
use settingsd::json::{self, Json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn tmp(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bitspkgd").join(name);
    let _ = std::fs::remove_dir_all(&d);
    dir(&d);
    d
}

/// A folder with its mode set, not left to the umask: settingsd's bind in another test of this binary sets the
/// process's umask to 0111 for a moment (its socket's 0666), and a folder made then could not be entered.
fn dir(p: &Path) {
    std::fs::create_dir_all(p).unwrap();
    std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(root: &Path, sock: &Path, settings: &str, sources: &Path) -> Server {
    let c = Command::new(env!("CARGO_BIN_EXE_bitspkgd"))
        .args(["serve", "--stderr", "--no-mcp", "--no-timer", "--root"])
        .arg(root)
        .arg("--socket")
        .arg(sock)
        .args(["--settings", settings, "--sources"])
        .arg(sources)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while std::os::unix::net::UnixStream::connect(sock).is_err() {
        assert!(Instant::now() < end, "bitspkgd did not listen");
        std::thread::sleep(Duration::from_millis(50));
    }
    Server(c)
}

fn ask(sock: &Path, req: &str) -> (Vec<Json>, bool) {
    let mut lines = Vec::new();
    let ok = bitspkgd::client::call(sock, req, Duration::from_secs(20), &mut |l| lines.push(json::parse(l).unwrap())).unwrap();
    (lines, ok)
}

fn last(sock: &Path, req: &str) -> Json {
    ask(sock, req).0.pop().unwrap()
}

#[test]
fn ops_peer_rule_and_keys() {
    let d = tmp("ops");
    let sd = SockDir::new().unwrap();
    let ssock = sd.join("s.sock");
    start_settingsd(&d.join("settings"), &ssock).unwrap();
    let src = d.join("src.toml");
    std::fs::write(&src, "[[source]]\nname = \"fixture\"\nservers = [\"http://127.0.0.1:9/$repo\"]\nsig_db = \"optional\"\nkeyring = \"archlinux\"\n").unwrap();
    let sock = sd.join("pkg.sock");
    let root = d.join("root");
    dir(&root);
    let _srv = start(&root, &sock, ssock.to_str().unwrap(), &src);

    let l = last(&sock, r#"{"op":"list"}"#);
    assert_eq!(l.get("ok").and_then(Json::as_bool), Some(true), "{l:?}");
    assert_eq!(l.get("programs"), Some(&Json::Arr(vec![])));
    let s = last(&sock, r#"{"op":"sources"}"#);
    assert_eq!(s.get("sources").and_then(|v| if let Json::Arr(a) = v { a.first()?.str("name") } else { None }), Some("fixture"), "{s:?}");
    // Nothing loaded: search and plan say so in German, nothing was fetched.
    // CR-PK-7a-8: the kind says it without the German text.
    let q = last(&sock, r#"{"op":"search","query":"jq"}"#);
    assert_eq!((q.str("error"), q.str("kind")), (Some("refused"), Some("not_loaded")), "{q:?}");
    assert!(q.str("message").unwrap().contains("keine Quelle geladen"), "{q:?}");
    let p = last(&sock, r#"{"op":"plan","action":"install","name":"jq"}"#);
    assert_eq!((p.str("error"), p.str("kind")), (Some("refused"), Some("not_loaded")), "{p:?}");
    let r = last(&sock, r#"{"op":"plan","action":"remove","name":"jq"}"#);
    assert_eq!((r.get("installable").and_then(Json::as_bool), r.str("summary")), (Some(false), Some("jq: nicht installiert")), "{r:?}");
    let refused_kind = |j: &Json| match j.get("refused") {
        Some(Json::Arr(a)) => a.first().and_then(|x| x.str("kind")).map(String::from),
        _ => None,
    };
    assert_eq!(refused_kind(&r).as_deref(), Some("not_found"), "{r:?}");
    // Not installed and no source loaded: `not_loaded`, as search and plan say (not "in no source").
    let i = last(&sock, r#"{"op":"info","name":"jq"}"#);
    assert_eq!((i.str("error"), i.str("kind")), (Some("refused"), Some("not_loaded")), "{i:?}");
    // This test is neither root nor the compositor: the changing ops are refused, the reading ones answer.
    for op in [r#"{"op":"do","plan_id":"p1-1"}"#, r#"{"op":"switch","name":"jq","version":"1"}"#, r#"{"op":"rollback","name":"jq"}"#, r#"{"op":"refresh"}"#, r#"{"op":"clean"}"#, r#"{"op":"clean","name":"jq"}"#] {
        let e = last(&sock, op);
        if running_as_root() {
            // Root may change: each op gets past the peer rule to its own answer (no plan, nothing installed, the
            // mirror at port 9 refuses, clean of everything runs and frees nothing).
            if op == r#"{"op":"clean"}"# {
                assert_eq!((e.get("ok").and_then(Json::as_bool), e.get("freed").and_then(Json::as_i64)), (Some(true), Some(0)), "root cleans: {e:?}");
                continue;
            }
            let want: &[&str] = if op.contains("\"do\"") { &["unknown_plan"] } else if op.contains("refresh") { &["refused", ""] } else { &["refused"] };
            assert!(want.contains(&e.str("error").unwrap_or("")), "root may change: {op} {e:?}");
        } else {
            assert_eq!((e.str("error"), e.str("kind")), (Some("read_only"), Some("read_only")), "{op}: {e:?}");
            assert!(e.str("message").unwrap().contains("Compositor"), "{e:?}");
        }
    }
    for (bad, code) in [("[1]", "bad_request"), ("nicht json", "bad_request"), (r#"{"op":"frob"}"#, "bad_request"), (r#"{"op":"plan","action":"purge","name":"jq"}"#, "bad_request")] {
        let e = last(&sock, bad);
        assert_eq!((e.str("error"), e.str("kind")), (Some(code), Some(code)), "{bad}");
    }
    let long = format!(r#"{{"op":"search","query":"{}"}}"#, "x".repeat(70 * 1024));
    assert_eq!(last(&sock, &long).str("error"), Some("bad_request"));
    let st = last(&sock, r#"{"op":"status"}"#);
    assert_eq!(st.get("busy"), Some(&Json::Null), "{st:?}");
    let features: Vec<Json> = ["keep_data", "with", "clean", "file"].iter().map(|f| Json::Str(f.to_string())).collect();
    assert_eq!(st.get("features"), Some(&Json::Arr(features)), "{st:?}");
    // keep_data (CR-PK-7a-1): a removal only, a boolean only. with (CR-PK-7a-2): an install only, a list of
    // texts only.
    for bad in [
        r#"{"op":"plan","action":"remove","name":"jq","keep_data":"ja"}"#,
        r#"{"op":"plan","action":"install","name":"jq","keep_data":true}"#,
        r#"{"op":"plan","action":"remove","name":"jq","with":["oniguruma"]}"#,
        r#"{"op":"plan","action":"update","name":"jq","with":["oniguruma"]}"#,
        r#"{"op":"plan","action":"install","name":"jq","with":"oniguruma"}"#,
        r#"{"op":"plan","action":"install","name":"jq","with":[1]}"#,
        r#"{"op":"plan","action":"install","name":"jq","with":[""]}"#,
    ] {
        let e = last(&sock, bad);
        assert_eq!((e.str("error"), e.str("kind")), (Some("bad_request"), Some("bad_request")), "{bad}: {e:?}");
    }
    let p = last(&sock, r#"{"op":"plan","action":"install","name":"jq","with":[]}"#);
    assert_eq!(p.str("kind"), Some("not_loaded"), "an empty with is no with: {p:?}");
    let r = last(&sock, r#"{"op":"plan","action":"remove","name":"jq","keep_data":true}"#);
    assert_eq!(r.str("summary"), Some("jq: nicht installiert"), "{r:?}");
    // The keys of plan 1.10 are registered by the service (owner bitspkg).
    let s = bitspkg::settings::Settings::new(ssock.clone());
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let got = s.request(&Json::obj().with("op", "get").with("key", "pkg.optional.ask")).unwrap();
        if let Ok(j) = got {
            assert_eq!(j.get("value").and_then(Json::as_bool), Some(true));
            break;
        }
        assert!(Instant::now() < end, "pkg.optional.ask not registered");
        std::thread::sleep(Duration::from_millis(200));
    }
    for k in ["pkg.updates.check", "pkg.updates.install", "pkg.space.max_gb", "pkg.cpu_level", "pkg.sources.order"] {
        assert!(s.request(&Json::obj().with("op", "get").with("key", k)).unwrap().is_ok(), "{k}");
    }
}

/// Root runs the tests in some setups: the peer rule then lets it change (checked the other way round).
fn running_as_root() -> bool {
    std::fs::read_to_string("/proc/self/status").ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix("Uid:").map(|v| v.split_whitespace().next() == Some("0")))).unwrap_or(false)
}

#[test]
fn a_reader_answers_while_a_run_holds_the_service() {
    let d = tmp("busy");
    let root = d.join("root");
    dir(&root);
    let src = d.join("src.toml");
    std::fs::write(&src, "[[source]]\nname = \"fixture\"\nservers = [\"http://127.0.0.1:9/$repo\"]\n").unwrap();
    let cx = std::sync::Arc::new(bitspkgd::Ctx::new(root, Some(None), Some(src)));
    let c = cx.clone();
    let slow = std::thread::spawn(move || {
        bitspkgd::work::run(&c, "slow mirror", Duration::from_secs(30), Duration::from_secs(1), |_| std::thread::sleep(Duration::from_secs(3)), &mut |_| {})
    });
    let end = Instant::now() + Duration::from_secs(2);
    while cx.work.busy().is_none() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    let t = Instant::now();
    let mut got = Vec::new();
    bitspkgd::ops::handle(&cx, &|| bitspkgd::peer::Right::Read("test".into()), None, r#"{"op":"list"}"#, &mut |j| {
        got.push(j.clone());
        true
    });
    assert!(t.elapsed() < Duration::from_secs(1), "list waited for the run: {:?}", t.elapsed());
    assert_eq!(got.last().and_then(|j| j.get("ok")).and_then(Json::as_bool), Some(true));
    // The right is judged for each changing request: a peer that may change at first and lost its grant since is
    // refused at its next one (the compositor that gave fb0 away).
    let changes = std::sync::atomic::AtomicBool::new(true);
    let peer = || {
        if changes.swap(false, std::sync::atomic::Ordering::AcqRel) { bitspkgd::peer::Right::Change("bitscomp".into()) } else { bitspkgd::peer::Right::Read("Freigabe abgegeben".into()) }
    };
    let mut first = Vec::new();
    bitspkgd::ops::handle(&cx, &peer, None, r#"{"op":"do","plan_id":"p0-0"}"#, &mut |j| {
        first.push(j.clone());
        true
    });
    assert_eq!(first.last().and_then(|j| j.str("error")), Some("unknown_plan"), "{first:?}");
    let mut second = Vec::new();
    bitspkgd::ops::handle(&cx, &peer, None, r#"{"op":"do","plan_id":"p0-0"}"#, &mut |j| {
        second.push(j.clone());
        true
    });
    assert_eq!(second.last().and_then(|j| j.str("error")), Some("read_only"), "{second:?}");
    // A second run waits at most its wait, then says who is working.
    let e = bitspkgd::work::run(&cx, "second", Duration::from_secs(5), Duration::from_millis(300), |_| (), &mut |_| {}).unwrap_err();
    assert!(e.text.contains("arbeitet gerade an: slow mirror") && e.code == "busy", "{e:?}");
    assert!(slow.join().unwrap().is_ok());
    assert_eq!(cx.work.busy(), None);
    // Progress items reach the run's client in order.
    let mut seen = Vec::new();
    let r = bitspkgd::work::run(&cx, "phases", Duration::from_secs(5), Duration::from_secs(1), |_| {
        for p in bitspkg::progress::PHASES {
            bitspkg::cut::step(p);
        }
        7
    }, &mut |i| seen.push(i));
    assert_eq!(r, Ok(7));
    let phases: Vec<String> = seen.iter().map(|i| match i { bitspkg::progress::Item::Phase(p) => p.clone(), _ => String::new() }).collect();
    assert_eq!(phases, bitspkg::progress::PHASES.map(String::from));
}

/// RV-11: a client that trickles its request a byte every two seconds (each byte well inside `IDLE`) is closed
/// `LINE_WAIT` after its first byte, and the service answers the next client meanwhile.
/// Judges time: the close comes within 3 s after the deadline (the client thread's wakeup on a loaded host).
#[test]
fn a_trickling_client_is_closed_at_the_line_deadline() {
    use std::io::{Read, Write};
    let d = tmp("trickle");
    let sd = SockDir::new().unwrap();
    let ssock = sd.join("s.sock");
    start_settingsd(&d.join("settings"), &ssock).unwrap();
    let src = d.join("src.toml");
    std::fs::write(&src, "").unwrap();
    let sock = sd.join("pkg.sock");
    let root = d.join("root");
    dir(&root);
    let _srv = start(&root, &sock, ssock.to_str().unwrap(), &src);
    let slow = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    let mut w = slow.try_clone().unwrap();
    let t = Instant::now();
    let feeder = std::thread::spawn(move || {
        for b in br#"{"op":"list"}"#.iter() {
            if w.write_all(&[*b]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    let l = last(&sock, r#"{"op":"list"}"#);
    assert_eq!(l.get("ok").and_then(Json::as_bool), Some(true), "another client while one trickles: {l:?}");
    let line = usys::paced::LINE_WAIT;
    slow.set_read_timeout(Some(line + Duration::from_secs(10))).unwrap();
    let mut buf = [0u8; 64];
    let n = (&slow).read(&mut buf).expect("the service never closed the trickling client");
    let took = t.elapsed();
    assert_eq!(n, 0, "the trickle got an answer: {:?}", String::from_utf8_lossy(&buf[..n]));
    assert!(took >= line - Duration::from_millis(100) && took < line + Duration::from_secs(3), "closed after {took:?}");
    feeder.join().unwrap();
}
