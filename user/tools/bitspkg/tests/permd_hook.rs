//! PK-2 with PM-3: the rules hook asks permd at install and removal (its control socket's lines), says permd's
//! refusal, and refuses a removal while permd cannot be reached. permd here is a socket that records and answers.

use bitspkg::clean::SockDir;
use bitspkg::hooks::{Hook, Hooks};
use bitspkg::permd::Permd;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// permd's stand-in: records each request and answers `answer` to it.
fn fake(sock: PathBuf, answer: &'static str, seen: Arc<Mutex<Vec<String>>>) {
    let l = UnixListener::bind(&sock).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut line = String::new();
            // `ready` only connects: nothing to record or answer.
            if BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap() == 0 {
                continue;
            }
            seen.lock().unwrap().push(line.trim_end().to_string());
            writeln!(s, "{answer}").unwrap();
        }
    });
}

fn manifest(name: &str) -> bitspkg::manifest::Manifest {
    bitspkg::manifest::Manifest::from_text(&format!("format = 1\nname = \"{name}\"\nversion = \"1\"\n")).unwrap()
}

/// Install and removal ask permd over its control socket, every package and with --keep-data's keep.
#[test]
fn install_and_removal_ask_permd() {
    let d = SockDir::new().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    fake(d.join("p.sock"), r#"{"ok":true}"#, seen.clone());
    let h = Permd { socket: d.join("p.sock") };
    assert_eq!(h.what(), "rules");
    assert!(h.needed(&[]), "every package has rules, wanted permissions or not");
    let m = manifest("brave");
    h.ready(&[m.clone()]).unwrap();
    h.install(&m).unwrap();
    h.current(&m, &[], &[]).unwrap();
    h.remove("brave", &[m.clone()], true).unwrap();
    h.remove("brave", &[m], false).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            r#"{"op":"install","name":"brave"}"#,
            r#"{"op":"install","name":"brave"}"#,
            r#"{"op":"forget","name":"brave","keep":true}"#,
            r#"{"op":"forget","name":"brave","keep":false}"#
        ]
    );
}

/// permd's refusal is said, and a removal is refused while permd cannot be reached.
#[test]
fn permds_refusal_and_its_absence_are_said() {
    let d = SockDir::new().unwrap();
    fake(d.join("p.sock"), r#"{"ok":false,"error":"settingsd refused the keys of x"}"#, Arc::new(Mutex::new(Vec::new())));
    let e = Permd { socket: d.join("p.sock") }.install(&manifest("x")).unwrap_err();
    assert!(e.contains("settingsd refused the keys of x"), "{e}");
    let gone = Permd { socket: d.join("none.sock") };
    assert!(gone.ready(&[manifest("x")]).unwrap_err().contains("would stay behind"));
    assert!(gone.remove("x", &[], false).unwrap_err().contains("not reachable"));
}

/// The real root's rules hook is permd's, whatever settingsd it uses; a scratch root asks no permd.
#[test]
fn permd_is_asked_for_bitsos_own_root_only() {
    let real = Hooks::for_root(std::path::Path::new("/"));
    assert_eq!(Hooks::permd_for(std::path::Path::new("/")).as_deref(), Some(std::path::Path::new(bitspkg::permd::SOCKET)));
    let rules = real.list.iter().find(|h| h.what() == "rules").unwrap();
    assert!(rules.needed(&[]), "the real root's rules hook is permd's");
    let no_settings = Hooks::new(None, Hooks::permd_for(std::path::Path::new("/")));
    assert!(no_settings.list.iter().find(|h| h.what() == "rules").unwrap().needed(&[]), "--settings none keeps permd");
    let scratch = Hooks::for_root(std::path::Path::new("/tmp/x"));
    let rules = scratch.list.iter().find(|h| h.what() == "rules").unwrap();
    assert!(Hooks::permd_for(std::path::Path::new("/tmp/x")).is_none() && !rules.needed(&[manifest("x")]), "a scratch root asked the system's permd");
}
