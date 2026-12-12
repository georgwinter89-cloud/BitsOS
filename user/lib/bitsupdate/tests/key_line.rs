//! `bitsupdate fingerprint` (and `verify`, through the same reading) on key files that are not exactly one key:
//! each is refused with why, and no fingerprint comes out (nothing is cut to a key or taken as none).

use std::process::Command;

const KEY: &str = "ee18b873eb0309dd95e7e170b3bf2dc495b4b99b85e922aef37eea299b675fb8";

/// Exit code, stdout and stderr of `bitsupdate fingerprint` on a file holding `text`.
fn fingerprint(name: &str, text: &str) -> (Option<i32>, String, String) {
    let dir = std::env::temp_dir().join(format!("bitsupdate-key-line-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join(name);
    std::fs::write(&f, text).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_bitsupdate")).arg("fingerprint").arg(&f).env("BITSUPDATE_DIR", dir.join("state")).output().unwrap();
    std::fs::remove_file(&f).unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_committed_key_gives_its_fingerprint() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/keys/release.pub")).unwrap();
    assert_eq!(fingerprint("release.pub", &text), (Some(0), "611f 75b7 c9ac 1066\n".into(), String::new()));
}

#[test]
fn a_file_that_is_not_one_key_is_refused_and_gives_no_fingerprint() {
    let cases = [
        ("bad-pair", format!("{}zz{}\n", &KEY[..30], &KEY[30..]), "the key is exactly 64 hex digits"),
        ("comments", "# The desk's release key\n# only comments\n".to_string(), "no key line"),
        ("two-lines", format!("{KEY}\n{KEY}\n"), "one key line only"),
    ];
    for (name, text, why) in cases {
        let (code, out, err) = fingerprint(name, &text);
        assert_eq!(code, Some(1), "{name}: {err}");
        assert!(out.is_empty(), "{name}: {out}");
        assert!(err.starts_with("bitsupdate: ") && err.contains(": not a public key file: ") && err.contains(why), "{name}: {err}");
    }
    let (code, out, err) = fingerprint("none", "# no key yet\nnone\n");
    assert_eq!((code, out.as_str()), (Some(1), ""), "{err}");
    assert!(err.ends_with(": not a public key file (it says none)\n"), "{err}");
}
