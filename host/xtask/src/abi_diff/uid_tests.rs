//! Host tests of the uid guard and the pass in the user's home.
use super::super::{Case, parse_cases};
use super::*;

fn t(end: &str, out: &str) -> Transcript {
    Transcript { end: end.into(), stdout: out.into(), stderr: String::new() }
}

/// abi-whoami's line is read into ids, groups and /data's state, and a line missing a part is refused.
#[test]
fn the_guard_line_reads_ids_groups_and_the_data_state() {
    let ids = parse_ids("uid=1000 euid=1000 gid=1000 egid=1000 groups=1000,3,90 data-state=mounted pool rw created\n").unwrap();
    assert_eq!(ids, Ids { uid: 1000, euid: 1000, gid: 1000, egid: 1000, groups: vec![1000, 3, 90], data_state: "mounted pool rw created".into() });
    assert_eq!(parse_ids("uid=1000 euid=1000 gid=1000 egid=1000 groups=- data-state=none").unwrap().groups, Vec::<u32>::new());
    for bad in ["uid=1000 euid=1000 gid=1000 egid=1000 groups=-", "uid=x euid=1000 gid=1000 egid=1000 groups=- data-state=none", "euid=1000 gid=1000 egid=1000 groups=- data-state=none", "uid=1000 euid=1000 gid=1000 egid=1000 data-state=none", "uid=1000 euid=1000 gid=1000 egid=1000 groups=- who=me data-state=none"] {
        assert!(parse_ids(bad).is_err(), "{bad}");
    }
}

/// uid 1000 on a side passes; root, a set-uid euid, another gid or a guard that did not end well are refused.
#[test]
fn the_guard_takes_only_the_normal_user() {
    let ok = "uid=1000 euid=1000 gid=1000 egid=1000 groups=- data-state=none";
    assert_eq!(guard("V2", &t("exit 0", ok)).unwrap().uid, 1000);
    for bad in ["uid=0 euid=0 gid=0 egid=0 groups=- data-state=none", "uid=1000 euid=0 gid=1000 egid=1000 groups=- data-state=none", "uid=1000 euid=1000 gid=100 egid=100 groups=- data-state=none"] {
        assert!(guard("CachyOS", &t("exit 0", bad)).unwrap_err().contains("not as the normal user 1000"), "{bad}");
    }
    assert!(guard("V2", &t("signal 11", ok)).unwrap_err().contains("ended with signal 11"));
}

/// The uid guard never runs as a compared case, and a cases.txt line naming it is refused.
#[test]
fn the_guard_is_never_a_case() {
    let progs = vec!["abi-a".to_string(), GUARD.to_string()];
    let c = parse_cases("abi-a\n", &progs).unwrap();
    assert_eq!(c.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["abi-a"]);
    assert!(parse_cases("abi-whoami x\n", &progs).unwrap_err().contains("the uid guard, not a case"));
}

/// The second pass runs in the user's home with his HOME and runtime folder, its cases are `@user`, and a known line holds for both passes or, with `@user`, for the second only.
#[test]
fn the_user_room_names_its_cases_and_known_lines() {
    let c = Case { name: "abi-x#2".into(), program: "abi-x".into(), argv: vec!["abi-x".into(), "y".into()], stdin: vec![] };
    let (plain, user) = (Room::plain(), Room::user(V2_HOME));
    assert_eq!((plain.name(&c), user.name(&c)), ("abi-x#2".to_string(), "abi-x#2@user".to_string()));
    assert_eq!((plain.cwd.as_str(), user.cwd.as_str()), ("/", V2_HOME));
    assert_eq!(user.env, ["PATH=/bin", "HOME=/data/home/1000", "XDG_RUNTIME_DIR=/run/user/1000", "ABI_TEST=1"]);
    assert!(plain.known_key("abi-x y", &c) && user.known_key("abi-x y", &c));
    assert!(!plain.known_key("abi-x y @user", &c) && user.known_key("abi-x y @user", &c));
}

/// The host side really runs in the room: the guard as this host's user (the gate's user is 1000, as V2's `run`),
/// and what the guard reports is who the room runs as (the owner of a file this test made and of the fresh home),
/// so a guard that printed 1000 for another user would fail here; then a shell in the fresh home with the user's
/// HOME and runtime folder.
#[test]
fn the_host_runs_the_guard_and_the_user_pass_in_the_users_home() {
    crate::util::need_tools("the_host_runs_the_guard_and_the_user_pass_in_the_users_home", &[("cc", "gcc")]);
    let dir = std::env::temp_dir().join(format!("xt-abi-uid-{}", std::process::id()));
    crate::util::unstick(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(GUARD);
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../../user/abi-tests/c/whoami.c");
    let st = std::process::Command::new("cc").args(["-O1", "-o"]).arg(&exe).arg(src).status().unwrap();
    assert!(st.success());
    let home = host(&exe, &dir).unwrap();
    assert_eq!(home, dir.join("home"));
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let home_meta = std::fs::metadata(&home).unwrap();
    assert_eq!(home_meta.permissions().mode() & 0o777, 0o700);
    let mine = dir.join("mine");
    std::fs::write(&mine, "").unwrap();
    let me = std::fs::metadata(&mine).unwrap();
    let ids = parse_ids(&run_host(&exe, &guard_case(), &Room::plain()).unwrap().stdout).unwrap();
    assert_eq!((ids.uid, ids.euid, ids.gid, ids.egid), (me.uid(), me.uid(), me.gid(), me.gid()), "the guard reports another user than the one the room runs as");
    assert_eq!((home_meta.uid(), ids.uid), (1000, 1000), "the host's room is not the normal user 1000");
    let room = Room::user(&home.to_string_lossy());
    let sh = Case { name: "sh".into(), program: "sh".into(), argv: vec!["sh".into(), "-c".into(), "pwd; echo $HOME $XDG_RUNTIME_DIR".into()], stdin: vec![] };
    let out = run_host(std::path::Path::new("/bin/sh"), &sh, &room).unwrap();
    assert_eq!(out.stdout, format!("{0}\n{0} /run/user/1000\n", home.display()));
    crate::util::unstick(&dir);
}

/// The wait for /data ends on a writable mount, refuses a read-only or absent one, a state that stands still for
/// `STILL`, and a state that goes back (waiting after creating), which would otherwise reset the clock for ever.
#[test]
fn the_data_wait_ends_on_rw_and_refuses_still_backwards_and_bad_states() {
    let t0 = Instant::now();
    let at = |s: u64| t0 + Duration::from_secs(s);
    let mut w = DataWait::default();
    assert!(!w.see("waiting", at(0)).unwrap());
    assert!(!w.see("waiting", at(250)).unwrap());
    assert!(!w.see("creating", at(290)).unwrap());
    assert!(!w.see("creating", at(580)).unwrap());
    assert!(w.see("mounted pool rw created", at(590)).unwrap());
    for bad in ["mounted pool ro", "none", "failed no room", "skipped turned off"] {
        assert!(DataWait::default().see(bad, at(0)).unwrap_err().contains("needs a writable /data"), "{bad}");
    }
    let still = DataWait::STILL.as_secs();
    let mut w = DataWait::default();
    assert!(!w.see("waiting", at(0)).unwrap());
    assert!(!w.see("waiting", at(still)).unwrap());
    assert!(w.see("waiting", at(still + 1)).unwrap_err().contains("stayed \"waiting\""));
    let mut w = DataWait::default();
    assert!(!w.see("waiting", at(0)).unwrap());
    assert!(!w.see("creating", at(10)).unwrap());
    assert!(w.see("waiting", at(20)).unwrap_err().contains("went back from \"creating\" to \"waiting\""));
}
