//! The desk's scripts (host/desk/*.sh) start xtask's commands and copy its result records; their own tests run them
//! against a fake cargo, so only this test sees that the names they use are xtask's.
use std::collections::BTreeSet;

/// The xtask commands a desk script names: `cargo xtask <cmd>` with a plain word, and gate.sh's `cmd=<cmd>` choices.
fn named_commands(text: &str) -> BTreeSet<String> {
    let word = |r: &str| r.split([' ', ';', '"', ')']).next().unwrap_or("").to_string();
    let mut out = BTreeSet::new();
    for l in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
        for (at, _) in l.match_indices("cargo xtask ") {
            let r = &l[at + "cargo xtask ".len()..];
            if !r.starts_with('"') && !r.starts_with('$') {
                out.insert(word(r));
            }
        }
        if let Some((_, r)) = l.split_once(" cmd=") {
            out.insert(word(r));
        }
    }
    out
}

/// Every command gate.sh, fullrun.sh, build.sh and release.sh start is an arm of xtask's command match and a line of
/// its usage; the gate's three parts are among them. lib.sh's records folder is the one xtask's runs write.
#[test]
fn the_desk_scripts_name_xtasks_own_commands_and_records() {
    let root = crate::util::root();
    let main = include_str!("main.rs");
    let mut named = BTreeSet::new();
    for f in ["gate.sh", "fullrun.sh", "build.sh", "release.sh"] {
        let text = std::fs::read_to_string(root.join("host/desk").join(f)).unwrap();
        named.extend(named_commands(&text));
    }
    for c in ["test-host", "test-qemu", "test", "fullrun", "image", "update-release"] {
        assert!(named.contains(c), "the desk scripts no longer start {c}: {named:?}");
    }
    for c in &named {
        assert!(main.contains(&format!("\"{c}\" =>")), "desk script command {c:?} is no xtask command");
        assert!(crate::USAGE.lines().any(|l| l.trim_start().starts_with(&format!("{c} ")) || l.trim() == c), "{c} is not in xtask's usage");
    }
    let lib = std::fs::read_to_string(root.join("host/desk/lib.sh")).unwrap();
    let records = lib.lines().find_map(|l| l.strip_prefix("RECORDS=")).expect("lib.sh names its records folder");
    let tmp = std::env::temp_dir().join(format!("xt-desk-rec-{}", std::process::id()));
    crate::util::unstick(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let run = crate::testreg::record::Run::open(&tmp, crate::testreg::record::RunKind::Gate).unwrap();
    // lib.sh copies the files at depth 1 of `<target>/<RECORDS>`.
    assert_eq!(run.path().parent(), Some(tmp.join("target").join(records).as_path()));
    crate::util::unstick(&tmp);
}
