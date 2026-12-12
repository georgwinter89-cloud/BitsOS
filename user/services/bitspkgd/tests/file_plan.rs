//! PK-F through the service: a package file is read with the asker's rights into the service's copy, planned
//! (what it is and brings, said to be no Arch package), and installed only by a peer that may change: a process
//! MCP's `run` started reads only, also when it holds the plan's number.

#[path = "../../../tools/bitspkg/tests/common/pkgfile.rs"]
mod pkgfile;

use bitspkgd::peer::Right;
use settingsd::json::Json;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn setup(name: &str) -> (PathBuf, Arc<bitspkgd::Ctx>) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    if d.exists() {
        let _ = std::process::Command::new("chmod").args(["-R", "u+w"]).arg(&d).status();
        std::fs::remove_dir_all(&d).unwrap();
    }
    std::fs::create_dir_all(d.join("root/apps")).unwrap();
    let src = d.join("src.toml");
    std::fs::write(&src, "[[source]]\nname = \"fixture\"\nservers = [\"http://127.0.0.1:9/$repo\"]\nsig_db = \"optional\"\nkeyring = \"archlinux\"\n").unwrap();
    let cx = Arc::new(bitspkgd::Ctx::new(d.join("root"), Some(None), Some(src)));
    (d, cx)
}

fn ask(cx: &Arc<bitspkgd::Ctx>, right: Right, uid: Option<u32>, req: &Json) -> Json {
    lines(cx, right, uid, req).pop().expect("an answer")
}

/// Every line of one request, the progress lines and the answer.
fn lines(cx: &Arc<bitspkgd::Ctx>, right: Right, uid: Option<u32>, req: &Json) -> Vec<Json> {
    let mut got = Vec::new();
    bitspkgd::ops::handle(cx, &|| right.clone(), uid, &req.to_text(), &mut |j| {
        got.push(j.clone());
        true
    });
    got
}

fn plan_of(f: &Path) -> Json {
    Json::obj().with("op", "plan").with("action", "install").with("file", f.to_str().unwrap())
}

fn file_in(d: &Path, name: &str, bytes: Vec<u8>) -> PathBuf {
    let f = d.join("in").join(name);
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, bytes).unwrap();
    f
}

fn me() -> u32 {
    usys::geteuid().unwrap() as u32
}

fn copies(root: &Path) -> usize {
    std::fs::read_dir(bitspkg::repo::localpkg::copies_dir(root)).map(|r| r.count()).unwrap_or(0)
}

/// The plan shows the file (name, version, starters with X-BitsOS-Window, not from the Arch sources); a process of
/// MCP's `run` is refused at `do`; the desktop's `do` installs it, the copy goes, and `list` names it from a file.
#[test]
fn a_file_is_planned_then_installed_only_by_a_peer_that_may_change() {
    let (d, cx) = setup("bitspkgd-file");
    let f = d.join("in/pfdemo-1.0-1-x86_64.pkg.tar.zst");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, pkgfile::program("pfdemo", "1.0-1", "X-BitsOS-Window=pfdemo\nX-BitsOS-Serve=wayland\n", "")).unwrap();
    let desk = Right::Change("bitscomp".into());
    let plan = Json::obj().with("op", "plan").with("action", "install").with("file", f.to_str().unwrap());
    let r = ask(&cx, desk.clone(), Some(me()), &plan);
    assert_eq!(r.get("installable").and_then(Json::as_bool), Some(true), "{}", r.to_text());
    assert_eq!(r.get("from_file").and_then(Json::as_bool), Some(true));
    let file = r.get("file").expect("the file's facts");
    assert_eq!((file.str("name"), file.str("version"), file.str("filename")), (Some("pfdemo"), Some("1.0-1"), Some("pfdemo-1.0-1-x86_64.pkg.tar.zst")));
    assert!(file.str("origin").is_some_and(|o| o.starts_with("nicht aus den Arch-Quellen")), "{}", file.to_text());
    let Some(Json::Arr(l)) = file.get("launchers") else { panic!("{}", file.to_text()) };
    assert_eq!((l[0].str("window"), l[0].get("serve")), (Some("pfdemo"), Some(&Json::Arr(vec![Json::Str("wayland".into())]))));
    assert_eq!(file.get("commands"), Some(&Json::Arr(vec![Json::Str("pfdemo".into())])));
    let id = r.str("plan_id").expect("a plan id for the desktop").to_string();
    assert_eq!(copies(&cx.root), 1, "the service's copy");

    let run = Json::obj().with("op", "do").with("plan_id", id.as_str());
    let mcp = Right::Read("pid 9 (uid 1000) wurde über MCP gestartet; Änderungen nur über den Installer mit Bestätigung am Gerät".into());
    let e = ask(&cx, mcp, Some(me()), &run);
    assert_eq!(e.str("error"), Some("read_only"), "{}", e.to_text());
    assert!(!cx.root.join("apps/pfdemo").exists());

    let done = ask(&cx, desk.clone(), Some(me()), &run);
    assert_eq!(done.get("done").and_then(Json::as_bool), Some(true), "{}", done.to_text());
    assert_eq!(done.str("version"), Some("1.0-1+1"));
    assert_eq!(copies(&cx.root), 0, "the copy goes after its install");
    assert!(f.is_file(), "Georg's file stays");
    let list = ask(&cx, Right::Read("test".into()), None, &Json::obj().with("op", "list"));
    let Some(Json::Arr(ps)) = list.get("programs") else { panic!("{}", list.to_text()) };
    let p = ps.iter().find(|p| p.str("name") == Some("pfdemo")).expect("listed");
    assert_eq!((p.get("from_file").and_then(Json::as_bool), p.get("clash")), (Some(true), Some(&Json::Null)));
    let _ = std::process::Command::new("chmod").args(["-R", "u+w"]).arg(&d).status();
    let _ = std::fs::remove_dir_all(&d);
}

/// The file is read with the asker's rights only: no peer, or another uid than this (unprivileged) service's,
/// is refused before anything is read; a reader's plan gets no number and leaves no copy.
#[test]
fn the_file_is_read_with_the_askers_rights() {
    let (d, cx) = setup("bitspkgd-file-rights");
    let f = d.join("in/pfdemo-1.0-1-x86_64.pkg.tar.zst");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, pkgfile::program("pfdemo", "1.0-1", "", "")).unwrap();
    let plan = Json::obj().with("op", "plan").with("action", "install").with("file", f.to_str().unwrap());
    let desk = Right::Change("bitscomp".into());
    let e = ask(&cx, desk.clone(), None, &plan);
    assert!(e.str("message").is_some_and(|m| m.contains("mit den Rechten des Fragenden")), "{}", e.to_text());
    if me() != 0 {
        let e = ask(&cx, desk.clone(), Some(me() + 1), &plan);
        assert!(e.str("message").is_some_and(|m| m.contains(&format!("kann nicht als uid {}", me() + 1))), "{}", e.to_text());
    }
    let r = ask(&cx, Right::Read("test".into()), Some(me()), &plan);
    assert_eq!((r.get("plan_id"), r.get("from_file").and_then(Json::as_bool)), (Some(&Json::Null), Some(true)), "{}", r.to_text());
    assert_eq!(copies(&cx.root), 0, "a reader's copy is not kept");
    let e = ask(&cx, desk, Some(me()), &Json::obj().with("op", "plan").with("action", "remove").with("file", f.to_str().unwrap()));
    assert_eq!(e.str("error"), Some("bad_request"), "{}", e.to_text());
    let _ = std::fs::remove_dir_all(&d);
}

/// Every plan has a copy of its own: a reader's plan of the same file, and a second plan of the desktop, leave the
/// first plan runnable (a shared copy was deleted by whoever finished first, and Georg's click ended stale).
#[test]
fn every_plan_of_one_file_keeps_its_own_copy() {
    let (d, cx) = setup("bitspkgd-file-own-copy");
    let f = file_in(&d, "pfdemo-1.0-1-x86_64.pkg.tar.zst", pkgfile::program("pfdemo", "1.0-1", "", ""));
    let desk = Right::Change("bitscomp".into());
    let first = ask(&cx, desk.clone(), Some(me()), &plan_of(&f));
    let id = first.str("plan_id").expect("a plan id").to_string();
    let second = ask(&cx, desk.clone(), Some(me()), &plan_of(&f));
    assert!(second.str("plan_id").is_some_and(|i| i != id), "{}", second.to_text());
    assert_eq!(copies(&cx.root), 2, "one copy per plan");
    let r = ask(&cx, Right::Read("test".into()), Some(me()), &plan_of(&f));
    assert_eq!(r.get("plan_id"), Some(&Json::Null), "{}", r.to_text());
    assert_eq!(copies(&cx.root), 2, "the reader's plan wrote no copy and took none away");
    let done = ask(&cx, desk.clone(), Some(me()), &Json::obj().with("op", "do").with("plan_id", id.as_str()));
    assert_eq!(done.get("done").and_then(Json::as_bool), Some(true), "{}", done.to_text());
    assert_eq!(copies(&cx.root), 1, "only the run plan's copy went");
    let _ = std::process::Command::new("chmod").args(["-R", "u+w"]).arg(&d).status();
    let _ = std::fs::remove_dir_all(&d);
}

/// A copy whose bytes changed after the plan is not installed (stale_plan, nothing in /apps), and the copy of a
/// plan that ran goes also when its run was refused.
#[test]
fn a_changed_copy_is_not_installed_and_a_refused_run_leaves_no_copy() {
    let (d, cx) = setup("bitspkgd-file-stale");
    let f = file_in(&d, "pfdemo-1.0-1-x86_64.pkg.tar.zst", pkgfile::program("pfdemo", "1.0-1", "", ""));
    let desk = Right::Change("bitscomp".into());
    let r = ask(&cx, desk.clone(), Some(me()), &plan_of(&f));
    let id = r.str("plan_id").expect("a plan id").to_string();
    let copy = std::fs::read_dir(bitspkg::repo::localpkg::copies_dir(&cx.root)).unwrap().next().unwrap().unwrap().path();
    std::fs::write(&copy, pkgfile::program("pfdemo", "1.0-2", "", "")).unwrap();
    let e = ask(&cx, desk.clone(), Some(me()), &Json::obj().with("op", "do").with("plan_id", id.as_str()));
    assert_eq!(e.str("error"), Some("stale_plan"), "{}", e.to_text());
    assert!(e.str("message").is_some_and(|m| m.contains("nicht mehr die geplante Prüfsumme")), "{}", e.to_text());
    assert!(!cx.root.join("apps/pfdemo").exists(), "nothing installed");
    assert_eq!(copies(&cx.root), 0, "the refused run's copy is gone");
    let _ = std::process::Command::new("chmod").args(["-R", "u+w"]).arg(&d).status();
    let _ = std::fs::remove_dir_all(&d);
}

/// The plan of a file streams: progress lines of the reading (bytes so far of the whole) before the answer, so a
/// large file is waited for while it moves; a client that left stops it, and its copy and plan are not kept.
#[test]
fn a_file_plan_streams_its_reading_and_stops_when_nobody_waits() {
    let (d, cx) = setup("bitspkgd-file-stream");
    let bytes = pkgfile::program("pfdemo", "1.0-1", "", "");
    let size = bytes.len() as i64;
    let f = file_in(&d, "pfdemo-1.0-1-x86_64.pkg.tar.zst", bytes);
    let desk = Right::Change("bitscomp".into());
    let got = lines(&cx, desk.clone(), Some(me()), &plan_of(&f));
    let (last, before) = got.split_last().unwrap();
    assert!(last.str("plan_id").is_some(), "{}", last.to_text());
    let read: Vec<i64> = before.iter().filter(|j| j.str("progress") == Some("file")).map(|j| j.get("done_bytes").and_then(Json::as_i64).unwrap()).collect();
    assert_eq!(read.last(), Some(&size), "the whole file read: {before:?}");
    assert!(before.iter().all(|j| j.str("progress") != Some("file") || j.get("total_bytes").and_then(Json::as_i64) == Some(size)));
    assert_eq!(before.last().and_then(|j| j.str("progress")), Some("plan"), "{before:?}");
    let kept = cx.plans().len();
    let mut answered = 0;
    bitspkgd::ops::handle(&cx, &|| desk.clone(), Some(me()), &plan_of(&f).to_text(), &mut |_| {
        answered += 1;
        false
    });
    assert_eq!(answered, 2, "the first progress line found nobody, then the answer was offered");
    // The reader thread hears nobody waits on its next line; the plan's answer comes after that.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while copies(&cx.root) != 1 && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!((copies(&cx.root), cx.plans().len()), (1, kept), "no copy and no plan kept for nobody");
    let _ = std::process::Command::new("chmod").args(["-R", "u+w"]).arg(&d).status();
    let _ = std::fs::remove_dir_all(&d);
}
