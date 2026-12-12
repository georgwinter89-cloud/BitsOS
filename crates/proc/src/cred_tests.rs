//! Host tests of `cred`: the set*id rules, the published ids, and what execve leaves (`Cred::for_exec`).

use super::*;

#[test]
fn published_ids_are_one_set_under_a_writer() {
    extern crate std;
    use core::sync::atomic::AtomicBool;
    let set = |n: u32| Cred { fsuid: n, fsgid: n, euid: n, ..Cred::new(n, n) };
    let ids = Arc::new(PublishedIds::new(&set(1), false));
    let stop = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..3)
        .map(|_| {
            let (ids, stop) = (ids.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if let Some(c) = ids.read() {
                        assert!(c.fs.uid == c.fs.gid && c.fs.uid == c.euid, "a torn set: {c:?}");
                    }
                }
            })
        })
        .collect();
    for n in 0..200_000 {
        ids.publish(&set(n % 7 + 1));
    }
    stop.store(true, Ordering::Relaxed);
    for r in readers {
        r.join().unwrap();
    }
    assert_eq!(ids.read(), Some(CallIds::of(&set(199_999 % 7 + 1))));
}

fn c(r: u32, e: u32, s: u32) -> Cred {
    Cred { uid: r, euid: e, suid: s, fsuid: e, ..Cred::new(r, r) }
}
fn ids(c: &Cred) -> [u32; 4] {
    [c.uid, c.euid, c.suid, c.fsuid]
}

#[test]
fn setuid_root_sets_all_user_only_effective() {
    assert_eq!(ids(&set_uid(&c(0, 0, 0), 1000).unwrap().unwrap()), [1000; 4]);
    // seteuid-style root (ruid 0, euid 1000): not capable, may go back to its saved 0 (effective only).
    assert_eq!(ids(&set_uid(&c(0, 1000, 0), 0).unwrap().unwrap()), [0, 0, 0, 0]);
    assert_eq!(ids(&set_uid(&c(1000, 1000, 0), 0).unwrap().unwrap()), [1000, 0, 0, 0]);
    assert_eq!(set_uid(&c(1000, 1000, 1000), 0), Err(EPERM));
    assert_eq!(set_uid(&c(0, 0, 0), NO_ID), Err(EINVAL));
    assert_eq!(ids(&set_uid(&c(1000, 1000, 1000), 1000).unwrap().unwrap()), [1000; 4]);
}

#[test]
fn setreuid_rules() {
    // Unprivileged swap of real and effective: suid follows the new euid (ruid given).
    assert_eq!(ids(&set_reuid(&c(1000, 1001, 1001), 1001, 1000).unwrap().unwrap()), [1001, 1000, 1000, 1000]);
    // Only euid, to the real id: suid unchanged.
    assert_eq!(ids(&set_reuid(&c(1000, 1001, 1002), NO_ID, 1000).unwrap().unwrap()), [1000, 1000, 1002, 1000]);
    // Only euid, to the saved id (not the real one): suid = new euid.
    assert_eq!(ids(&set_reuid(&c(1000, 1001, 1002), NO_ID, 1002).unwrap().unwrap()), [1000, 1002, 1002, 1002]);
    // The real id may not become the saved id.
    assert_eq!(set_reuid(&c(1000, 1001, 1002), 1002, NO_ID), Err(EPERM));
    assert_eq!(set_reuid(&c(1000, 1000, 1000), NO_ID, 0), Err(EPERM));
    assert_eq!(ids(&set_reuid(&c(0, 0, 0), 5, 6).unwrap().unwrap()), [5, 6, 6, 6]);
}

#[test]
fn setresuid_rules() {
    assert_eq!(set_resuid(&c(1000, 1000, 1000), NO_ID, NO_ID, NO_ID), Ok(None));
    assert_eq!(set_resuid(&c(1000, 1000, 1000), 0, NO_ID, NO_ID), Err(EPERM));
    assert_eq!(ids(&set_resuid(&c(1000, 1001, 1002), 1002, 1000, 1001).unwrap().unwrap()), [1002, 1000, 1001, 1000]);
    assert_eq!(ids(&set_resuid(&c(0, 0, 0), 1, 2, 3).unwrap().unwrap()), [1, 2, 3, 2]);
    // euid equal but fsuid differs: not a no-op, fsuid follows euid.
    let mut x = c(1000, 1000, 1000);
    x.fsuid = 7;
    assert_eq!(ids(&set_resuid(&x, NO_ID, 1000, NO_ID).unwrap().unwrap()), [1000; 4]);
    assert_eq!(set_resuid(&c(0, 0, 0), NO_ID, 5, NO_ID).unwrap().map(|n| capable(&n, Cap::Setuid)), Some(false));
}

#[test]
fn setfsuid_and_fs_caps() {
    assert_eq!(set_fsuid(&c(1000, 1000, 1000), 0), None);
    let root = c(0, 0, 0);
    let n = set_fsuid(&root, 1000).unwrap();
    assert!(!capable(&n, Cap::DacOverride) && capable(&n, Cap::Setuid));
    let full = (1u64 << 41) - 1;
    assert_eq!(cap_sets(&n, full), (full, full & !CAP_FS_MASK));
    assert_eq!(cap_sets(&root, full), (full, full));
    assert_eq!(cap_sets(&c(1000, 1000, 0), full), (full, 0), "a saved root keeps the permitted set");
    assert_eq!(set_fsuid(&root, NO_ID), None);
    assert_eq!(set_fsuid(&c(1000, 1001, 0), 0).map(|n| capable(&n, Cap::Fowner)), Some(true));
}

#[test]
fn groups_sorted_and_privileged() {
    let n = set_groups(&Cred::new(0, 0), sorted_groups(alloc::vec![30, 10, 20, 10])).unwrap().unwrap();
    assert_eq!(*n.groups, alloc::vec![10, 10, 20, 30]);
    assert!(n.in_group(20) && n.in_group(0) && !n.in_group(25));
    assert_eq!(set_groups(&Cred::new(1000, 1000), sorted_groups(alloc::vec![])), Err(EPERM));
    let g = set_gid(&Cred::new(0, 0), 1000).unwrap().unwrap();
    assert_eq!((g.gid, g.egid, g.sgid, g.fsgid), (1000, 1000, 1000, 1000));
    assert_eq!(set_regid(&Cred::new(1000, 1000), 5, NO_ID), Err(EPERM));
    assert_eq!(set_resgid(&Cred::new(1000, 1000), NO_ID, 1000, NO_ID), Ok(None));
}

#[test]
fn setresuid_noop_keeps_fsuid_as_linux() {
    let x = set_fsuid(&c(0, 0, 0), 1234).unwrap();
    assert_eq!(set_resuid(&x, NO_ID, NO_ID, NO_ID), Ok(None));
    assert_eq!(ids(&set_resuid(&x, NO_ID, 0, NO_ID).unwrap().unwrap()), [0; 4]);
    assert_eq!(set_resuid(&x, 0, NO_ID, NO_ID), Ok(None), "the same real id with eff -1 is a no-op too");
}

/// Credentials are per thread group, and musl/glibc repeat every set*id in each thread (`__synccall`;
/// musl kills the process when a later thread fails). So each call must also succeed when it is repeated
/// on its own result, even when the first one dropped the privilege it needed.
#[test]
fn repeated_calls_succeed_after_a_drop() {
    type F = fn(&Cred) -> Change;
    let calls: [(&str, F); 10] = [
        ("setuid", |o| set_uid(o, 1000)),
        ("setgid", |o| set_gid(o, 1000)),
        ("setreuid", |o| set_reuid(o, 1000, 2000)),
        ("setreuid -1", |o| set_reuid(o, NO_ID, 1000)),
        ("setregid", |o| set_regid(o, 1000, 2000)),
        ("setresuid", |o| set_resuid(o, 1000, 2000, 3000)),
        ("seteuid", |o| set_resuid(o, NO_ID, 1000, NO_ID)),
        ("setresgid", |o| set_resgid(o, 1000, 2000, 3000)),
        ("setgroups", |o| set_groups(o, sorted_groups(alloc::vec![5, 1000]))),
        ("setuid back", |o| set_uid(o, 0)),
    ];
    let starts = [c(0, 0, 0), c(1000, 0, 0), c(0, 1000, 0), set_uid(&Cred::new(0, 0), 1000).unwrap().unwrap()];
    for start in &starts {
        for (name, f) in &calls {
            let Ok(first) = f(start) else { continue };
            let once = first.unwrap_or_else(|| start.clone());
            let again = f(&once);
            assert!(again.is_ok(), "{name} from {start:?}: the repeat failed with {again:?}");
            assert_eq!(again.unwrap().unwrap_or_else(|| once.clone()), once, "{name}: the repeat changed the ids");
        }
    }
}

#[test]
fn exec_moves_saved_to_effective() {
    let x = Cred { euid: 0, ..c(1000, 1000, 1000) }.for_exec(FileIds::default(), false);
    assert_eq!(ids(&x.cred), [1000, 0, 0, 0]);
    assert!(x.secure, "euid 0 over uid 1000 is a secure exec even without a set-id file");
    assert!(!c(1000, 1000, 1000).for_exec(FileIds::default(), false).secure);
}

/// Exec of a set-uid file makes its owner the effective, saved and fs uid (a set-gid file its group), and the exec is secure.
#[test]
fn setuid_file_gives_its_owner() {
    let user = c(1000, 1000, 1000);
    let x = user.for_exec(FileIds { uid: Some(0), gid: None }, false);
    assert!(x.secure);
    let x = x.cred;
    assert_eq!(ids(&x), [1000, 0, 0, 0]);
    assert_eq!((x.gid, x.egid, x.sgid, x.fsgid), (1000, 1000, 1000, 1000));
    let g = user.for_exec(FileIds { uid: None, gid: Some(5) }, false);
    assert!(g.secure);
    let g = g.cred;
    assert_eq!((g.gid, g.egid, g.sgid, g.fsgid), (1000, 5, 5, 5));
    assert_eq!(ids(&g), [1000; 4]);
}

/// `id_changed`: euid 0 with uid 1000 runs a set-uid-1000 file. The effective id becomes the real one, and
/// Linux still counts the exec as secure (AT_SECURE 1).
#[test]
fn dropping_to_the_real_id_is_still_secure() {
    let x = Cred { euid: 0, ..c(1000, 1000, 1000) }.for_exec(FileIds { uid: Some(1000), gid: None }, false);
    assert_eq!(ids(&x.cred), [1000; 4]);
    assert!(x.secure);
}

/// With its fs state shared (LSM_UNSAFE_SHARE) a set-uid exec keeps the caller's ids but stays a secure exec; root keeps its own.
#[test]
fn shared_fs_state_takes_the_gain_back() {
    let x = c(1000, 1000, 1000).for_exec(FileIds { uid: Some(0), gid: Some(0) }, true);
    assert!(x.secure, "the gain was taken back, the exec stays a secure one");
    let x = x.cred;
    assert_eq!(ids(&x), [1000; 4]);
    assert_eq!((x.egid, x.sgid), (1000, 1000));
    // Root keeps what the file gives (CAP_SETUID).
    let r = Cred::new(0, 0).for_exec(FileIds { uid: Some(1000), gid: None }, true).cred;
    assert_eq!(ids(&r), [0, 1000, 1000, 1000]);
}
