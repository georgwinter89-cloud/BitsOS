//! Host tests of the search for the lane, on a scratch git repository with three lanes' merges (no cargo build: the
//! fake test reads a file of the tree).
use super::*;

fn sh(dir: &Path, script: &str) {
    let st = Command::new("sh")
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(st.success(), "{script}");
}

/// main with one commit; int/w1 merges L1 (harmless), L2 (adds the file that breaks the test), L3 (edits `f`, which
/// the tip edits again, so its revert conflicts).
fn repo(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("xt-bisect-{what}-{}", std::process::id()));
    crate::util::unstick(&d);
    std::fs::create_dir_all(d.join("repo")).unwrap();
    sh(
        &d.join("repo"),
        "git init -q -b main && echo a > f && git add f && git commit -qm base && git branch int/w1 && \
         git checkout -qb lane/L1-w1 main && echo x > one && git add one && git commit -qm l1 && \
         git checkout -qb lane/L2-w1 main && echo bad > broken && git add broken && git commit -qm l2 && \
         git checkout -qb lane/L3-w1 main && echo b > f && git commit -qam l3 && \
         git checkout -q int/w1 && for l in L1 L2 L3; do git merge -q --no-ff lane/$l-w1 -m \"Merge lane/$l-w1 into int/w1 (wave 1)\"; done && \
         echo c > f && git commit -qam 'int: f again'",
    );
    d
}

fn fake_test(tree: &Path) -> Try {
    if tree.join("broken").exists() { Try::Red } else { Try::Green }
}

/// The lane whose merge broke the test is named, a harmless lane is not, a conflicting revert is said as such, and the
/// worktree is back at the tip with the prebuilt trees copied in.
#[test]
fn the_lane_that_broke_it_is_named() {
    let d = repo("guilty");
    let r = d.join("repo");
    let m = merges(&r, "main", "int/w1").unwrap();
    assert_eq!(m.iter().map(|m| m.lane.as_str()).collect::<Vec<_>>(), ["L1", "L2", "L3"]);
    let src = d.join("src");
    std::fs::create_dir_all(src.join("user/sysroot/out")).unwrap();
    std::fs::write(src.join("user/sysroot/out/libc.a"), "x").unwrap();
    let wt = worktree(&r, &d.join("results/bisect"), "int/w1", &src).unwrap();
    assert!(wt.join("user/sysroot/out/libc.a").exists());
    let mut tries = 0;
    let s = search(&wt, "main", "int/w1", &m, &mut |t| {
        tries += 1;
        fake_test(t)
    })
    .unwrap();
    assert_eq!(s.base, Try::Green);
    assert_eq!(s.lanes, [("L1".to_string(), Try::Red), ("L2".to_string(), Try::Green), ("L3".to_string(), Try::Conflicts)]);
    assert_eq!((s.guilty(), tries), (vec!["L2"], 3));
    assert!(wt.join("broken").exists() && std::fs::read_to_string(wt.join("f")).unwrap() == "c\n", "back at the tip");
    // The worktree is there for the next search: made once.
    assert_eq!(worktree(&r, &wt, "int/w1", &src).unwrap(), wt);
    // Its size and the line that removes it are said; that line removes it.
    let f = footprint(&r, &wt);
    let remove = format!("git -C {} worktree remove --force {}", r.display(), wt.display());
    assert!(f.starts_with(&format!("der Suchbaum {} belegt ", wt.display())) && f.ends_with(&format!("; entfernen: {remove}")) && !f.contains("unbekannt"), "{f}");
    sh(&r, &remove);
    assert!(!wt.exists());
    crate::util::unstick(&d);
}

/// A test red on the base already is no lane's: no lane is tried.
#[test]
fn a_red_on_the_base_tries_no_lane() {
    let d = repo("base");
    let r = d.join("repo");
    let m = merges(&r, "main", "int/w1").unwrap();
    let wt = worktree(&r, &d.join("results/bisect"), "int/w1", &d).unwrap();
    let s = search(&wt, "main", "int/w1", &m, &mut |_| Try::Red).unwrap();
    assert_eq!((s.base, s.lanes.len()), (Try::Red, 0));
    sh(&r, &format!("git worktree remove --force {}", wt.display()));
    crate::util::unstick(&d);
}

/// A merge's lane comes from its subject.
#[test]
fn a_merges_lane_comes_from_its_subject() {
    assert_eq!(lane_of("Merge lane/KS-w53 into int/w53 (wave 53, by the desk)"), "KS");
    assert_eq!(lane_of("Merge lane/RB into int/w30"), "RB");
    assert_eq!(lane_of("Merge fix/wine-configure: a new window"), "fix/wine-configure");
    assert_eq!(lane_of("Merge branch 'lane/IM-w59'"), "IM");
}

/// A revert that fails without a conflict (a commit that is not there) ends the search with its error, never as a
/// conflict.
#[test]
fn a_revert_that_fails_otherwise_is_no_conflict() {
    let d = repo("other");
    let r = d.join("repo");
    let wt = worktree(&r, &d.join("results/bisect"), "int/w1", &d).unwrap();
    let ghost = [Merge { commit: "0123456789abcdef0123456789abcdef01234567".into(), lane: "XX".into() }];
    let e = search(&wt, "main", "int/w1", &ghost, &mut fake_test).unwrap_err();
    assert!(e.contains("git revert"), "{e}");
    sh(&r, &format!("git worktree remove --force {}", wt.display()));
    crate::util::unstick(&d);
}

/// A search needs about the target folder's bytes, less what its worktree inside it holds already; a disk with less
/// free is an error that names both numbers, so the search never fills it.
#[test]
fn a_search_needs_room_for_a_tree() {
    let d = std::env::temp_dir().join(format!("xt-reds-room-{}", std::process::id()));
    crate::util::unstick(&d);
    let wt = d.join("xtask/reds/bisect");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(d.join("own"), vec![0u8; 1 << 20]).unwrap();
    std::fs::write(wt.join("held"), vec![0u8; 1 << 20]).unwrap();
    room(&d, &wt).unwrap();
    room(&d, &d.join("gone/bisect")).unwrap();
    assert_eq!(enough(5 << 30, 5 << 30, Path::new("/x")), Ok(()));
    let e = enough((7 << 30) + 1, 3 << 30, Path::new("/x")).unwrap_err();
    assert!(e.contains("/x") && e.contains("3 GB frei") && e.contains("etwa 8 GB"), "{e}");
    crate::util::unstick(&d);
}
