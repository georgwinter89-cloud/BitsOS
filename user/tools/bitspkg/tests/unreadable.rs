//! Stop instead of guess (cleanup-survey.md 31, 36): what an install or a rewind step decides by is read, and
//! only "not there" counts as nothing. Every other failed read stops the command before it changes anything,
//! and says why. The faults are real ones that hold for root too: a folder where a file belongs, garbage, a
//! path too long to look at.

mod common;

use bitspkg::history::{self, ProgramAt, SnapRoot, Step, Then};
use bitspkg::install;
use bitspkg::snapshot;
use bitspkg::store::{FIRST_ID, Store};
use common::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn zed(d: &Path) -> PathBuf {
    let t = d.join("zed-tree");
    write(&t.join("package.toml"), "format = 1\nname = \"zed\"\nversion = \"1\"\nprogram = \"bin/zed\"\n", 0o644);
    write(&t.join("bin/zed"), "#!/bin/sh\n", 0o755);
    let out = d.join("zed-pkg");
    bitspkg::build::build(&t, None, Some(&out)).unwrap();
    out
}

/// `file` replaced by `what`: a folder ("dir") or that text.
fn replace(file: &Path, what: &str) {
    if let Some(p) = file.parent() {
        fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
    }
    match fs::symlink_metadata(file) {
        Ok(m) if m.is_dir() => fs::remove_dir(file).unwrap(),
        Ok(_) => fs::remove_file(file).unwrap(),
        Err(_) => {}
    }
    if what == "dir" { fs::create_dir(file).unwrap() } else { fs::write(file, what).unwrap() }
}

/// An install refused with `want` in its reason, the store exactly as before.
fn refused(st: &Store, root: &Path, pkg: &Path, want: &str) {
    let before = snapshot::take(root).unwrap();
    let e = install::install(st, pkg).err().unwrap_or_else(|| panic!("installed although {want}"));
    assert!(e.contains(want), "{e}");
    assert_eq!(snapshot::take(root).unwrap(), before, "the refused install changed the store ({e})");
}

#[test]
fn an_unreadable_id_or_counter_stops_the_install_before_any_change() {
    let d = tmp("w51-ids");
    let root = d.join("root");
    let st = Store::new(&root);
    // No counter yet (NotFound): the first program gets the first id.
    assert_eq!(install::install(&st, &package(&d, "1.0")).unwrap().program_id, FIRST_ID);
    let (counter, id) = (root.join("apps/.next-id"), root.join("apps/demo/id"));
    let other = zed(&d);
    replace(&counter, "abc\n");
    refused(&st, &root, &other, "the program id counter is no number (\"abc\")");
    replace(&counter, "dir");
    refused(&st, &root, &other, "the program id counter cannot be read");
    replace(&counter, &format!("{}\n", FIRST_ID + 1));
    // An installed program's own id: never handed out anew.
    let two = package(&d, "2.0");
    replace(&id, "x1\n");
    refused(&st, &root, &two, "the program id is no number");
    replace(&id, "dir");
    refused(&st, &root, &two, "the program id cannot be read");
    assert!(st.program_id("demo").unwrap_err().contains("cannot be read"));
    replace(&id, &format!("{FIRST_ID}\n"));
    assert_eq!(install::install(&st, &two).unwrap().program_id, FIRST_ID, "the same program keeps its id");
    assert_eq!(install::install(&st, &other).unwrap().program_id, FIRST_ID + 1);
    assert_eq!(st.program_id("nothing-here"), Ok(None));
}

/// `<base>/<pad>/` padded so that the folder path is exactly `len` bytes long (each part below NAME_MAX).
fn deep(base: &Path, len: usize) -> PathBuf {
    let mut p = base.to_path_buf();
    while p.as_os_str().len() + 2 < len {
        let room = len - p.as_os_str().len() - 1;
        p.push("p".repeat(room.min(200)));
    }
    assert_eq!(p.as_os_str().len(), len, "{}", p.display());
    fs::create_dir_all(&p).unwrap();
    p
}

/// PATH_MAX (linux-7.3.1/include/uapi/linux/limits.h): a path of this many bytes or more cannot be looked at
/// (ENAMETOOLONG), while a shorter one beside it can: a failed look that root gets too.
const PATH_MAX: usize = 4096;

/// 36: a look into the snapshot that fails is a blocked step that says why, never "not installed then" and so
/// never Remove; the same for the live store's side (never Install). Nothing is written.
#[test]
fn a_failed_look_into_a_snapshot_blocks_the_step() {
    let d = tmp("w51-history");
    let name = "z".repeat(64);
    // The snapshot's `apps` reachable, `apps/<name>` one byte past PATH_MAX.
    let mnt = deep(&d.join("snap"), PATH_MAX - name.len() - "/apps/".len());
    fs::create_dir(mnt.join("apps")).unwrap();
    let sr = SnapRoot::volume(&mnt);
    let live_root = d.join("live");
    let st = Store::new(&live_root);
    // Installed now: a "not installed then" read from the failed look would make the step Remove.
    fs::create_dir_all(st.pkg(&name)).unwrap();
    let before = snapshot::take(&live_root).unwrap();
    let at = history::program_at(&sr, &st, &name).unwrap();
    let Then::Unknown(why) = &at.then else { panic!("{at:?}") };
    assert!(why.contains("cannot be looked into") && why.contains(&name), "{why}");
    assert!(matches!(&at.step, Step::Blocked(w) if w == why), "{at:?}");
    assert_eq!(history::bring_back(&st, &at).unwrap_err(), *why);
    assert_eq!(snapshot::take(&live_root).unwrap(), before);
    // Not there (NotFound) stays "not installed then": Remove, as before.
    let near = SnapRoot::volume(&d.join("near"));
    fs::create_dir_all(&near.apps).unwrap();
    assert_eq!(history::program_at(&near, &st, &name).unwrap().step, Step::Remove);
}

#[test]
fn a_failed_look_into_the_live_store_blocks_the_step() {
    let d = tmp("w51-history-live");
    let v = format!("1.{}", "0".repeat(62));
    // The snapshot holds `demo <v>`; the live store has `apps/demo`, but `apps/demo/<v>` is past PATH_MAX.
    let snap = d.join("snap");
    let sv = snap.join("apps/demo").join(&v);
    write(&sv.join("manifest.toml"), &SPEC.replace("VERSION", &v), 0o644);
    std::os::unix::fs::symlink(&v, snap.join("apps/demo/current")).unwrap();
    fs::create_dir(snap.join("appdata")).unwrap();
    let live_root = deep(&d.join("live"), PATH_MAX - v.len() - "/apps/demo/".len());
    let st = Store::new(&live_root);
    fs::create_dir_all(st.pkg("demo")).unwrap();
    let before = snapshot::take(&live_root).unwrap();
    let at = history::program_at(&SnapRoot::volume(&snap), &st, "demo").unwrap();
    assert!(matches!(&at.step, Step::Blocked(w) if w.contains("cannot be looked into")), "never Install: {at:?}");
    assert!(history::bring_back(&st, &at).unwrap_err().contains("cannot be looked into"));
    // A stale answer that said Install is worked out again under the lock: blocked, nothing installed.
    let stale = ProgramAt { step: Step::Install(sv.clone()), ..at };
    let e = history::bring_back(&st, &stale).unwrap_err();
    assert!(e.contains("changed since") && e.contains("cannot be looked into"), "{e}");
    // The lock made the store's layout (.store, .lock, ...); nothing of demo changed.
    let demo = |s: snapshot::Snapshot| s.into_iter().filter(|(k, _)| k.starts_with("apps/demo")).collect::<Vec<_>>();
    assert_eq!(demo(snapshot::take(&live_root).unwrap()), demo(before));
}

/// 36, the other looks of a rewind step: a snapshot's `current` link or version folder that cannot be looked
/// at blocks the step and says so; the live store's `current`, its `apps/<name>`, its id and the snapshot's data
/// folder that cannot be read stop `program_at` with the reason, never a step planned from a guess. Nothing is
/// written.
#[test]
fn the_other_failed_looks_of_a_rewind_stop_or_block() {
    let d = tmp("w51-history-more");
    let live_root = d.join("live");
    let st = Store::new(&live_root);
    fs::create_dir_all(st.pkg("demo")).unwrap();
    let before = snapshot::take(&live_root).unwrap();
    // The snapshot's `apps/demo` readable, its `current` (a) or its version folder (b) one byte past PATH_MAX.
    let v = format!("1.{}", "0".repeat(62));
    for (what, past) in [("current", "current".len()), ("version", v.len())] {
        let mnt = deep(&d.join(format!("snap-{what}")), PATH_MAX - past - "/apps/demo/".len());
        fs::create_dir_all(mnt.join("apps/demo")).unwrap();
        if what == "version" {
            std::os::unix::fs::symlink(&v, mnt.join("apps/demo/current")).unwrap();
        }
        let at = history::program_at(&SnapRoot::volume(&mnt), &st, "demo").unwrap();
        let Then::Installed { problem: Some(p), .. } = &at.then else { panic!("{what}: {at:?}") };
        assert!(p.contains("cannot be looked into"), "{what}: {p}");
        assert!(matches!(&at.step, Step::Blocked(w) if w == p), "{what}: never Remove or Install: {at:?}");
    }
    // Not installed then (no `apps/demo` in the snapshot), and the live store cannot be looked into (its `apps`
    // is a file, ENOTDIR): no Remove, `program_at` stops.
    let snap = d.join("snap");
    fs::create_dir_all(snap.join("apps")).unwrap();
    fs::create_dir_all(snap.join("appdata")).unwrap();
    let sr = SnapRoot::volume(&snap);
    let flat = d.join("flat");
    fs::create_dir_all(&flat).unwrap();
    fs::write(flat.join("apps"), b"not a folder").unwrap();
    let e = history::program_at(&sr, &Store::new(&flat), "demo").unwrap_err();
    assert!(e.contains("apps/demo/current"), "{e}");
    // The live id is a folder (EISDIR).
    fs::create_dir(st.pkg("demo").join("id")).unwrap();
    assert!(history::program_at(&sr, &st, "demo").unwrap_err().contains("the program id cannot be read"));
    fs::remove_dir(st.pkg("demo").join("id")).unwrap();
    assert_eq!(history::program_at(&sr, &st, "demo").unwrap().step, Step::Remove, "everything read: Remove, as before");
    // The snapshot's data folders below a file (ENOTDIR).
    let odd = SnapRoot { data: flat.join("apps/appdata"), ..sr.clone() };
    assert!(history::program_at(&odd, &st, "demo").unwrap_err().contains("cannot be looked into"));
    assert_eq!(snapshot::take(&live_root).unwrap(), before);
}

/// The live `current` that cannot be read (one byte past PATH_MAX) is no "not current": `program_at` stops,
/// and a stale answer that said Switch is refused under the lock with nothing switched.
#[test]
fn an_unreadable_live_current_plans_no_switch() {
    let d = tmp("w51-history-current");
    let snap = d.join("snap");
    write(&snap.join("apps/demo/1.0/manifest.toml"), &SPEC.replace("VERSION", "1.0"), 0o644);
    std::os::unix::fs::symlink("1.0", snap.join("apps/demo/current")).unwrap();
    fs::create_dir(snap.join("appdata")).unwrap();
    let live_root = deep(&d.join("live"), PATH_MAX - "current".len() - "/apps/demo/".len());
    let st = Store::new(&live_root);
    fs::create_dir_all(st.pkg("demo")).unwrap();
    let sr = SnapRoot::volume(&snap);
    let e = history::program_at(&sr, &st, "demo").unwrap_err();
    assert!(e.contains("current"), "{e}");
    let then = Then::Installed { current: Some("1.0".into()), previous: None, versions: vec!["1.0".into()], program_id: None, current_dir: Some(snap.join("apps/demo/1.0")), problem: None };
    let stale = ProgramAt { name: "demo".into(), then, data_then: None, data_now: st.data_dir("demo"), current_now: None, id_now: None, step: Step::Switch("1.0".into()) };
    let demo = |s: snapshot::Snapshot| s.into_iter().filter(|(k, _)| k.starts_with("apps/demo")).collect::<Vec<_>>();
    let before = demo(snapshot::take(&live_root).unwrap());
    assert!(history::bring_back(&st, &stale).unwrap_err().contains("current"));
    assert_eq!(demo(snapshot::take(&live_root).unwrap()), before);
}
