//! STB: the sudo password store (`auth`) in a scratch folder, and its first setting over the confirmer's socket:
//! only with real input, only while none is set, never an empty one.

use bitsinstall::auth::{self, NotSet, Secret};
use bitsinstall::confirm::{self, Input};
use bitsinstall::decide::{Confirmer, State};
use bitsinstall::grant::Grants;
use bitsinstall::hub::Hub;
use bitsinstall::store::FileKeep;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const T: i64 = 1_800_000_000;

fn clock() -> i64 {
    T
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bitsinstall-auth-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn keep(d: &PathBuf) -> FileKeep {
    FileKeep::in_dir(d).named(auth::NAME)
}

/// Shadow lines as shadow writes them: the user's hash read and replaced, a locked entry is no password.
#[test]
fn shadow_lines() {
    let t = "root:!*:20000:0:99999:7:::\nuser:$y$j9T$a$b:20000:0:99999:7:::\n";
    assert_eq!(auth::hash_of(t, "user"), Some("$y$j9T$a$b"));
    assert_eq!(auth::hash_of(t, "root"), None, "a locked entry is no password");
    assert_eq!(auth::hash_of(t, "use"), None);
    let n = auth::with_hash(t, "user", "$y$j9T$c$d", 20500);
    assert_eq!(n, "root:!*:20000:0:99999:7:::\nuser:$y$j9T$c$d:20500:0:99999:7:::\n");
    assert_eq!(auth::with_hash("", "user", "$y$x", 3), "user:$y$x:3:0:99999:7:::\n");
    assert_eq!(auth::today(T), 20833);
}

/// The first password is stored once as a yescrypt hash (never the text); a second first password is refused, a change replaces the one line.
#[test]
fn first_password_once_then_change() {
    let d = scratch("once");
    let k = keep(&d);
    assert_eq!(auth::stored(&k), Ok(None));
    assert_eq!(auth::set_first(&k, &Secret::new(Vec::new()), T), Err(NotSet::Empty));
    auth::set_first(&k, &Secret::new(b"erstes".to_vec()), T).unwrap();
    let h = auth::stored(&k).unwrap().expect("a hash is kept");
    assert!(h.starts_with("$y$j9T$"), "{h}");
    let text = std::fs::read_to_string(d.join(auth::NAME)).unwrap();
    assert!(!text.contains("erstes"), "only the hash is written");
    assert_eq!(auth::check(&h, &Secret::new(b"erstes".to_vec())), Ok(true));
    assert_eq!(auth::check(&h, &Secret::new(b"Erstes".to_vec())), Ok(false));
    assert_eq!(auth::set_first(&k, &Secret::new(b"zweites".to_vec()), T), Err(NotSet::Exists), "a second first password is refused");
    auth::change(&k, &Secret::new(b"zweites".to_vec()), T).unwrap();
    let h2 = auth::stored(&k).unwrap().unwrap();
    assert_eq!(auth::check(&h2, &Secret::new(b"zweites".to_vec())), Ok(true));
    assert_eq!(auth::check(&h2, &Secret::new(b"erstes".to_vec())), Ok(false));
    assert_eq!(std::fs::read_to_string(d.join(auth::NAME)).unwrap().lines().count(), 1, "one line for the account");
    std::fs::remove_dir_all(&d).unwrap();
}

/// The confirmer's line with the first password (as bitscomp's install_link::password writes it).
fn password(secret: &str, input: Input) -> String {
    format!("{{\"type\":\"password\",\"password\":\"{secret}\",\"input\":\"{}\"}}\n", input.name())
}

fn line(r: &mut BufReader<UnixStream>) -> String {
    let mut l = String::new();
    r.read_line(&mut l).unwrap();
    l
}

/// The confirmer's hello says whether a password is set, and only a password line from real input sets the first one.
#[test]
fn the_page_sets_it_with_real_input_only() {
    let d = scratch("hub");
    let sock = std::env::temp_dir().join(format!("bitsinstall-auth-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&sock);
    let state = Arc::new(State::new(Grants::default(), None, Duration::from_millis(800)));
    let h = Hub::new(state, Box::new(|_| Ok(String::from("test peer"))), clock, keep(&d));
    h.serve(UnixListener::bind(&sock).unwrap()).unwrap();
    let mut w = UnixStream::connect(&sock).unwrap();
    w.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut r = BufReader::new(w.try_clone().unwrap());
    assert!(line(&mut r).contains("\"password\":false"), "the hello says none is set");
    w.write_all(password("geheim", Input::Injected).as_bytes()).unwrap();
    assert!(line(&mut r).contains("only real input"), "injected input sets nothing");
    w.write_all(password("geheim", Input::None).as_bytes()).unwrap();
    assert!(line(&mut r).contains("only real input"));
    assert_eq!(auth::stored(&keep(&d)), Ok(None));
    w.write_all(password("geheim", Input::Physical).as_bytes()).unwrap();
    assert_eq!(line(&mut r), confirm::password_set());
    let h1 = auth::stored(&keep(&d)).unwrap().unwrap();
    assert_eq!(auth::check(&h1, &Secret::new(b"geheim".to_vec())), Ok(true));
    w.write_all(password("anderes", Input::Physical).as_bytes()).unwrap();
    // One is set: the page is told so (it closes); the first one stays.
    assert_eq!(line(&mut r), confirm::password_set());
    assert_eq!(auth::stored(&keep(&d)).unwrap().unwrap(), h1, "the first one stays");
    drop((w, r));
    // A new confirmer is told a password is set.
    for _ in 0..200 {
        if !h.connected() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let w = UnixStream::connect(&sock).unwrap();
    w.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert!(line(&mut BufReader::new(w)).contains("\"password\":true"));
    std::fs::remove_dir_all(&d).unwrap();
    std::fs::remove_file(&sock).unwrap();
}
