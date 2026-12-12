//! What the tests that run bitspkg in a child process of their own share.

use std::process::Command;

/// The test `child` when it is not the child: checks that the helper process (this test binary again, `child`
/// alone, its arguments in `var`) really runs bitspkg, so that test never passes empty.
pub fn helper_runs_bitspkg(var: &str) {
    let o = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture", "--test-threads=1"])
        .env(var, format!("{}\u{1f}vercmp\u{1f}1:1-1\u{1f}2-1", std::env::temp_dir().join("bitsrun-child-probe").display()))
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.code() == Some(0) && out.trim_end().rsplit(char::is_whitespace).next() == Some("1"), "the helper process did not run bitspkg: {out}");
}
