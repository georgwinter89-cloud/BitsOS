//! B6 event lines: `bitsbench <event> k=v ...` through svcevents, to /dev/kmsg when it may be written (root) and
//! always to stderr. As uid 1000 under bitscomp, stderr is bitscomp's, which reaches the journal.

use std::path::Path;

/// A value as one word: quoted when it holds a space, a quote, an equals sign or a line break (a line break
/// becomes a space). Not svcevents::q: that one leaves a line break to emit, which makes it a space unquoted, and
/// bitsbench's lines always had it quoted.
pub fn q(v: &str) -> String {
    if !v.is_empty() && !v.contains([' ', '"', '=', '\n']) {
        return v.to_string();
    }
    format!("{:?}", v.replace('\n', " "))
}

/// One event at Info, the level the lines always had (no prefix is Info, crates/vfs-sys/src/kmsg.rs).
pub fn event(name: &str, fields: &str) {
    svcevents::shared("bitsbench").emit(svcevents::Level::Info, name, fields);
}

/// Removes a file no longer needed: not there is fine, anything else is said (it stays behind).
pub fn tidy_file(p: impl AsRef<Path>) {
    gone(std::fs::remove_file(p.as_ref()), p.as_ref());
}

/// `tidy_file` for a folder and all in it.
pub fn tidy_dir(p: impl AsRef<Path>) {
    gone(std::fs::remove_dir_all(p.as_ref()), p.as_ref());
}

fn gone(r: std::io::Result<()>, p: &Path) {
    if let Err(e) = r
        && e.kind() != std::io::ErrorKind::NotFound
    {
        event("tidy.failed", &format!("path={} error={}", q(&p.display().to_string()), q(&e.to_string())));
    }
}

/// An error said as `name` with its text, for the places that go on as before.
pub fn failed(name: &str, what: &str, e: impl std::fmt::Display) {
    event(name, &format!("what={} error={}", q(what), q(&e.to_string())));
}

#[cfg(test)]
mod tests {
    #[test]
    fn values_with_spaces_are_quoted() {
        assert_eq!(super::q("abc"), "abc");
        assert_eq!(super::q("a b"), "\"a b\"");
        assert_eq!(super::q(""), "\"\"");
        assert_eq!(super::q("x\ny"), "\"x y\"");
    }
}
