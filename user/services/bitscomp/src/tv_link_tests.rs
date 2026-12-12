use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

use super::*;

fn label(path: &str) -> Vec<u8> {
    format!("bitsos:program:2:0:init:8:42:{path}").into_bytes()
}

/// Only /bin/fritzd running as uid 1000 is taken: another program at that uid, fritzd as another uid, another
/// file at fritzd's place and a kernel that keeps no record of the program (Linux) are refused.
#[test]
fn a_peer_that_is_not_fritzd_is_refused() {
    let here = |p: &str| (p == FRITZD).then_some((8, 42));
    assert_eq!(judge(Some((300, 1000)), Some(&label(FRITZD)), here), Ok(300));
    assert!(
        judge(Some((300, 1000)), Some(&label("/bin/sh")), |_| Some((8, 42))).unwrap_err().contains("not /bin/fritzd")
    );
    assert!(judge(Some((300, 0)), Some(&label(FRITZD)), here).unwrap_err().contains("uid 0"));
    assert!(judge(Some((300, 1001)), Some(&label(FRITZD)), here).is_err());
    assert!(
        judge(Some((300, 1000)), Some(&label(FRITZD)), |_| Some((8, 43))).is_err(),
        "another file at fritzd's place"
    );
    assert!(judge(Some((300, 1000)), None, here).unwrap_err().contains("keeps no record"));
    assert!(judge(None, Some(&label(FRITZD)), here).is_err());
}

fn drain(rx: &channel::Channel<Msg>) -> Vec<Msg> {
    let mut got = Vec::new();
    while let Ok(m) = rx.try_recv() {
        got.push(m);
    }
    got
}

/// A session asks `watch` first, hands every state line to the main loop (a line it cannot read as one, as
/// not taken), and ends when fritzd closes the link (the thread then says `Down`).
#[test]
fn a_session_watches_hands_on_state_lines_and_ends_when_fritzd_goes() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let (tx, rx) = channel::channel::<Msg>();
    let fake = std::thread::spawn(move || {
        let mut first = String::new();
        BufReader::new(&theirs).read_line(&mut first).unwrap();
        let mut w = &theirs;
        w.write_all(b"{\"state\":{\"set_up\":true,\"tv\":{\"name\":\"TV\",\"mac\":\"AA\",\"ip\":\"192.168.100.20\",\"online\":true},\"blocked\":true,\"until\":null,\"error\":null}}\n{not a state\n").unwrap();
        first
    });
    let why = session(ours, 7, &tx).ok().expect("the main loop is there");
    assert_eq!(fake.join().unwrap(), "{\"op\":\"watch\"}\n");
    assert!(why.contains("closed"), "{why}");
    let got = drain(&rx);
    assert!(
        matches!(got.as_slice(), [Msg::Up(7), Msg::Line(7, Ok(s)), Msg::Line(7, Err(_))] if s.blocked == Some(true)),
        "{got:?}"
    );
}

/// A line without its end that grows past LINE_MAX ends the session; nothing of it reaches the main loop.
#[test]
fn an_endless_line_ends_the_session() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let (tx, rx) = channel::channel::<Msg>();
    let fake = std::thread::spawn(move || {
        let mut first = String::new();
        BufReader::new(&theirs).read_line(&mut first).unwrap();
        let chunk = vec![b'x'; 64 * 1024];
        let mut w = &theirs;
        while w.write_all(&chunk).is_ok() {}
    });
    let why = session(ours, 1, &tx).ok().expect("the main loop is there");
    fake.join().unwrap();
    assert!(why.contains("over"), "{why}");
    assert!(matches!(drain(&rx).as_slice(), [Msg::Up(1)]));
}

/// The watch thread connects again after a link ended, with the back-off, as long as the main loop is there.
/// (The peer here is this test, which the host's kernel cannot name as /bin/fritzd: each link ends at once by the
/// peer check, the same way back as after fritzd drops it.)
#[test]
fn the_watch_thread_connects_again_after_a_link_ends() {
    let dir = std::env::temp_dir().join(format!("bitscomp-tv-link-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fritz.sock");
    let l = UnixListener::bind(&path).unwrap();
    let (tx, _rx) = channel::channel::<Msg>();
    let p = path.clone();
    std::thread::spawn(move || run(&p, &tx));
    let (got, came) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for _ in 0..3 {
            let (s, _) = l.accept().unwrap();
            drop(s);
            got.send(()).unwrap();
        }
    });
    for k in 0..3 {
        // A guard against hanging, not a measure: the back-off stays below 5 s between tries.
        assert!(came.recv_timeout(Duration::from_secs(60)).is_ok(), "connection {k} came");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Both connections go through the peer check: a listener that is not fritzd by the kernel's record (this test,
/// on a host kernel that keeps no record) gets neither the watch nor a command, and the page reads that fritzd
/// is not there instead of waiting for its answer.
#[test]
fn the_watch_and_the_commands_check_their_peer() {
    let dir = std::env::temp_dir().join(format!("bitscomp-tv-peer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fritz.sock");
    let _l = UnixListener::bind(&path).unwrap();
    let why = connect(&path).expect_err("a peer that is not fritzd");
    assert!(why.starts_with("peer refused"), "{why}");
    let (log, german) = ask(&path, &tv::request("probe")).expect_err("no answer from a peer that is not fritzd");
    assert!(log.starts_with("peer refused") && german == NOT_THERE, "{log} / {german}");
    std::fs::remove_dir_all(&dir).unwrap();
}
