use super::*;

/// A fresh folder for one test (absolute: the restore tests move the working directory).
fn scratch(what: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("bitssnap-{what}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    base
}

#[test]
fn only_paths_below_data() {
    assert_eq!(below_data("/data/home/1000/a.txt").unwrap(), "home/1000/a.txt");
    assert_eq!(below_data("/data/appdata//brave/").unwrap(), "appdata/brave");
    for bad in ["/data", "/data/", "/etc/passwd", "data/x", "/data/../etc", "/data/a/./b", "/database/x"] {
        assert!(below_data(bad).is_err(), "{bad}");
    }
}

#[test]
fn copy_keeps_modes_times_links() {
    let base = scratch("copy");
    let src = base.join("src");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("a"), b"alpha").unwrap();
    fs::write(src.join("sub/b"), vec![7u8; 3 << 20]).unwrap();
    fs::set_permissions(src.join("a"), fs::Permissions::from_mode(0o640)).unwrap();
    std::os::unix::fs::symlink("a", src.join("l")).unwrap();
    let old = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    fs::File::open(src.join("a")).unwrap().set_times(fs::FileTimes::new().set_modified(old)).unwrap();
    fs::File::open(src.join("sub")).unwrap().set_times(fs::FileTimes::new().set_modified(old)).unwrap();
    let t = (1_700_000_000, 0);
    usys::utimensat(-100, Some(src.join("l").to_str().unwrap()), Some([t, t]), 0x100).unwrap();
    let mut r = Report::default();
    copy_tree(&src, &base.join("dst"), &mut r).unwrap();
    assert_eq!((r.files, r.dirs, r.links, r.bytes), (2, 2, 1, 5 + (3 << 20)));
    let d = base.join("dst");
    assert_eq!(fs::read(d.join("a")).unwrap(), b"alpha");
    assert_eq!(fs::metadata(d.join("a")).unwrap().mode() & 0o777, 0o640);
    assert_eq!(fs::metadata(d.join("a")).unwrap().modified().unwrap(), old);
    assert_eq!(fs::metadata(d.join("sub")).unwrap().modified().unwrap(), old, "a folder's time after its content");
    assert_eq!(fs::read_link(d.join("l")).unwrap(), Path::new("a"));
    assert_eq!(fs::symlink_metadata(d.join("l")).unwrap().modified().unwrap(), old, "a symlink's own time");
    assert_eq!(fs::read(d.join("sub/b")).unwrap().len(), 3 << 20);
    // A second copy onto an existing name refuses (the restore always copies to a fresh hidden name).
    assert!(copy_tree(&src.join("a"), &d.join("a"), &mut r).is_err());
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn setuid_hard_links_holes_and_specials() {
    let base = scratch("faithful");
    let src = base.join("src");
    fs::create_dir_all(src.join("x")).unwrap();
    fs::write(src.join("suid"), b"#!").unwrap();
    fs::set_permissions(src.join("suid"), fs::Permissions::from_mode(0o4755)).unwrap();
    fs::write(src.join("one"), b"shared").unwrap();
    fs::hard_link(src.join("one"), src.join("x/two")).unwrap();
    let sparse = fs::File::create(src.join("sparse")).unwrap();
    sparse.set_len(16 << 20).unwrap();
    std::os::unix::fs::FileExt::write_at(&sparse, b"middle", 8 << 20).unwrap();
    drop(sparse);
    let _sock = std::os::unix::net::UnixListener::bind(src.join("sock")).unwrap();
    let mut r = Report::default();
    copy_tree(&src, &base.join("dst"), &mut r).unwrap();
    let d = base.join("dst");
    assert_eq!(fs::metadata(d.join("suid")).unwrap().mode() & 0o7777, 0o4755, "setuid lost");
    let (a, b) = (fs::metadata(d.join("one")).unwrap(), fs::metadata(d.join("x/two")).unwrap());
    assert_eq!((a.ino(), a.nlink(), r.hardlinks), (b.ino(), 2, 1), "hard link not kept");
    let s = fs::metadata(d.join("sparse")).unwrap();
    assert_eq!(s.len(), 16 << 20);
    assert!(s.blocks() * 512 < 1 << 20, "holes filled: {} blocks", s.blocks());
    let got = fs::read(d.join("sparse")).unwrap();
    assert_eq!(&got[8 << 20..(8 << 20) + 6], b"middle");
    assert_eq!(got.iter().filter(|&&b| b != 0).count(), 6);
    assert_eq!(r.skipped, 1);
    assert!(r.special[0].ends_with("/sock"), "{:?}", r.special);
    fs::remove_dir_all(&base).unwrap();
}

/// A snapshot folder and a live folder: `in_place` as `restore` runs it.
fn two_sides(what: &str) -> (PathBuf, PathBuf, PathBuf) {
    let base = scratch(what);
    let (snap, live) = (base.join("snap"), base.join("live"));
    fs::create_dir_all(snap.join("home/u/brave")).unwrap();
    fs::write(snap.join("home/u/brave/prefs"), b"old prefs").unwrap();
    fs::write(snap.join("home/u/brave/state"), b"old state").unwrap();
    fs::create_dir_all(live.join("home/u/brave")).unwrap();
    fs::write(live.join("home/u/brave/prefs"), b"broken").unwrap();
    fs::write(live.join("home/u/other"), b"untouched").unwrap();
    (base, snap, live)
}

fn place(live: &Path, snap: &Path, rel: &str) -> Result<Report, String> {
    place_with(live, snap, rel, SYSTEM)
}

fn place_with(live: &Path, snap: &Path, rel: &str, ops: DirOps) -> Result<Report, String> {
    let _one = one();
    let src = in_snapshot(snap, rel)?;
    let mut rep = Report::default();
    in_place(live.to_str().unwrap(), &src, rel, snap, ops, &mut rep).map(|_| rep)
}

#[test]
fn folder_and_file_swapped_in() {
    let (base, snap, live) = two_sides("swap");
    let r = place(&live, &snap, "home/u/brave").unwrap();
    assert!(r.replaced && r.files == 2 && r.dirs == 1 && r.problems.is_empty(), "{r:?}");
    assert_eq!(fs::read(live.join("home/u/brave/prefs")).unwrap(), b"old prefs");
    assert_eq!(fs::read(live.join("home/u/brave/state")).unwrap(), b"old state");
    assert_eq!(fs::read(live.join("home/u/other")).unwrap(), b"untouched");
    // Nothing hidden left, nothing pending, the working directory back at /.
    let left: Vec<_> = fs::read_dir(live.join("home/u")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left.len(), 2, "{left:?}");
    assert_eq!(fs::read(live.join(PENDING)).unwrap(), b"");
    {
        let _one = one();
        assert_eq!(std::env::current_dir().unwrap(), Path::new("/"));
    }
    // A file whose parents are missing: made, then the file placed (no old one).
    fs::remove_dir_all(live.join("home")).unwrap();
    let r = place(&live, &snap, "home/u/brave/prefs").unwrap();
    assert!(!r.replaced && r.files == 1 && r.problems.is_empty(), "{r:?}");
    assert_eq!(fs::read(live.join("home/u/brave/prefs")).unwrap(), b"old prefs");
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn symlinked_parents_are_never_followed() {
    let (base, snap, live) = two_sides("links");
    let outside = base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("prefs"), b"outside").unwrap();
    // Live side: /data/home/u/brave is a link out of /data.
    fs::remove_dir_all(live.join("home/u/brave")).unwrap();
    std::os::unix::fs::symlink(&outside, live.join("home/u/brave")).unwrap();
    let e = place(&live, &snap, "home/u/brave/prefs").unwrap_err();
    assert!(e.contains("never followed"), "{e}");
    assert_eq!(fs::read(outside.join("prefs")).unwrap(), b"outside");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1, "something was made outside");
    // The last part itself may be a link: it is swapped out as a link, its target untouched.
    let r = place(&live, &snap, "home/u/brave").unwrap();
    assert!(r.replaced, "{r:?}");
    assert!(fs::symlink_metadata(live.join("home/u/brave")).unwrap().is_dir());
    assert_eq!(fs::read(outside.join("prefs")).unwrap(), b"outside");
    // Snapshot side: an absolute link in the snapshot is refused as a parent.
    std::os::unix::fs::symlink(&outside, snap.join("home/u/esc")).unwrap();
    let e = in_snapshot(&snap, "home/u/esc/prefs").unwrap_err();
    assert!(e.contains("never followed"), "{e}");
    assert!(in_snapshot(&snap, "home/u/esc").is_ok(), "the last part may be a link");
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn long_names_and_left_overs() {
    let (base, snap, live) = two_sides("names");
    let long = "n".repeat(250);
    fs::write(snap.join("home/u").join(&long), b"long").unwrap();
    place(&live, &snap, &format!("home/u/{long}")).unwrap();
    assert_eq!(fs::read(live.join("home/u").join(&long)).unwrap(), b"long");
    // A restore cut off: its copy and its line remain; the next restore removes them.
    let cut = live.join("home/u").join(tmp_name("brave"));
    fs::create_dir_all(cut.join("deep")).unwrap();
    fs::write(cut.join("deep/big"), vec![1u8; 1 << 16]).unwrap();
    // A pid no process has (above the kernel's pid_max).
    fs::write(live.join(PENDING), format!("{} {}\n", 1u32 << 30, hex(&format!("home/u/{}", tmp_name("brave"))))).unwrap();
    {
        let _one = one();
        let gone = sweep_locked(live.to_str().unwrap()).unwrap();
        assert_eq!(gone.len(), 1, "{gone:?}");
    }
    assert!(fs::symlink_metadata(&cut).is_err(), "the cut-off copy stays");
    assert_eq!(fs::read(live.join(PENDING)).unwrap(), b"");
    // A live one (this test's parent process) is kept, and blocks a restore of the same target.
    let other = std::os::unix::process::parent_id();
    fs::write(live.join(PENDING), format!("{other} {}\n", hex(&format!("home/u/{}", tmp_name("brave"))))).unwrap();
    let e = place(&live, &snap, "home/u/brave").unwrap_err();
    assert!(e.contains("another restore"), "{e}");
    assert_eq!(fs::read(live.join("home/u/brave/prefs")).unwrap(), b"broken");
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn pending_lines_survive_odd_names() {
    for s in ["a/b", "with space", "new\nline", ""] {
        assert_eq!(unhex(&hex(s)).as_deref(), Some(s));
    }
    assert_eq!(unhex("zz"), None);
    assert_eq!(unhex("abc"), None);
    assert!(tmp_name(&"x".repeat(255)).len() < 40);
}

/// Way A (cleanup-survey.md 39): a folder whose fsync fails is restored all the same, and every such folder is
/// named, the copy's own folders, the top one and the parent the swap changed; the restore runs to its end.
#[test]
fn folders_not_synced_are_named_and_the_restore_finishes() {
    let (base, snap, live) = two_sides("unsynced");
    fs::create_dir_all(snap.join("home/u/brave/cache/deep")).unwrap();
    fs::write(snap.join("home/u/brave/cache/deep/x"), b"cached").unwrap();
    let ops = DirOps { sync: |_| Err(Errno(5)), ..SYSTEM };
    let r = place_with(&live, &snap, "home/u/brave", ops).unwrap();
    assert_eq!((r.files, r.dirs, r.replaced), (3, 3, true), "{r:?}");
    assert_eq!(fs::read(live.join("home/u/brave/prefs")).unwrap(), b"old prefs");
    assert_eq!(fs::read(live.join("home/u/brave/cache/deep/x")).unwrap(), b"cached");
    let named: Vec<(String, Lack)> = r.problems.iter().map(|p| (p.path.clone(), p.lack)).collect();
    let at = |rel: &str| live.join(rel).display().to_string();
    let want = [at("home/u/brave/cache/deep"), at("home/u/brave/cache"), at("home/u/brave"), at("home/u")];
    assert_eq!(named, want.iter().map(|p| (p.clone(), Lack::NotSynced)).collect::<Vec<_>>());
    assert!(r.problems.iter().all(|p| p.why == "errno 5"));
    let l = problems::lines(&r.problems);
    assert_eq!(l[0], "finished with problems: 4 folder(s) not safe");
    assert_eq!(l[3], format!("  {}: not written safely (fsync failed) (errno 5)", at("home/u/brave")));
    // Nothing hidden left, nothing pending: the restore is whole.
    assert_eq!(fs::read_dir(live.join("home/u")).unwrap().count(), 2);
    assert_eq!(fs::read(live.join(PENDING)).unwrap(), b"");
    fs::remove_dir_all(&base).unwrap();
}

/// A parent the restore makes whose owner or mode cannot be set stays root's 0700 and is named; the file is
/// restored below it all the same.
#[test]
fn parents_without_owner_and_mode_are_named() {
    let (base, snap, live) = two_sides("owner");
    fs::remove_dir_all(live.join("home")).unwrap();
    let ops = DirOps { owner: |_, _, _| Err(Errno(1)), ..SYSTEM };
    let r = place_with(&live, &snap, "home/u/brave/prefs", ops).unwrap();
    assert_eq!(fs::read(live.join("home/u/brave/prefs")).unwrap(), b"old prefs");
    let at = |rel: &str| live.join(rel).display().to_string();
    let named: Vec<(String, Lack, &str)> = r.problems.iter().map(|p| (p.path.clone(), p.lack, p.why.as_str())).collect();
    assert_eq!(named, ["home", "home/u", "home/u/brave"].map(|p| (at(p), Lack::OwnerMode, "errno 1")).to_vec());
    // The mode is still tried after the owner (as before), so each parent got the snapshot's mode.
    assert_eq!(fs::metadata(live.join("home/u")).unwrap().mode() & 0o7777, fs::metadata(snap.join("home/u")).unwrap().mode() & 0o7777);
    // A mode that cannot be set either: the parent stays 0700.
    fs::remove_dir_all(live.join("home")).unwrap();
    let ops = DirOps { owner: |_, _, _| Err(Errno(1)), mode: |_, _| Err(Errno(1)), ..SYSTEM };
    let r = place_with(&live, &snap, "home/u/brave/prefs", ops).unwrap();
    assert_eq!(r.problems.len(), 3);
    assert_eq!(fs::metadata(live.join("home/u")).unwrap().mode() & 0o7777, 0o700);
    assert_eq!(fs::read(live.join("home/u/brave/prefs")).unwrap(), b"old prefs");
    fs::remove_dir_all(&base).unwrap();
}

/// What the callers show: the MCP answer and the desktop's socket get `problems` and `result` only when there
/// are problems, so an everyday answer is the same as before.
#[test]
fn the_answer_names_the_problems() {
    let mut r = Report { path: "/data/home/u/brave".into(), ..Report::default() };
    let plain = crate::restore_tool::report_json(&r).to_string();
    assert!(!plain.contains("problems") && !plain.contains("result"), "{plain}");
    r.problems.push(Problem { path: "/data/home/u/brave".into(), lack: Lack::NotSynced, why: "errno 5".into() });
    let j = crate::restore_tool::report_json(&r);
    assert_eq!(j.get("result").and_then(mcpreg::Json::as_str), Some("finished with problems: 1 folder(s) not safe"));
    let p = &j.get("problems").and_then(mcpreg::Json::as_array).unwrap()[0];
    assert_eq!((p.get("path").and_then(mcpreg::Json::as_str), p.get("what").and_then(mcpreg::Json::as_str)), (Some("/data/home/u/brave"), Some("not_synced")));
    let pr = program::ProgramReport { name: "brave".into(), before: 9, package: "1.2 is current already".into(), data: Some(r), ..Default::default() };
    assert_eq!(pr.problems().len(), 1);
    assert!(pr.text().contains("restored (0 files, 0 folders), finished with problems: 1 folder(s) not safe: /data/home/u/brave: not written safely (fsync failed) (errno 5)."), "{}", pr.text());
}
