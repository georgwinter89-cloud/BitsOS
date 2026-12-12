//! UL-5: the glibc library set against `user/packaging/libset.lock` (CachyOS is a rolling release: a changed set is
//! a loud note, an error only with V2_PKG_STRICT_LOCK=1).
use super::*;

/// The lock's lines (without comments). No lock yet, or one that cannot be read (reported), has none: every library
/// then shows as drift.
fn lock_lines(root: &Path) -> Vec<String> {
    let text = report_absent(std::fs::read_to_string(root.join(LOCK)), || format!("library lock {LOCK}")).unwrap_or_default();
    text.lines().map(body).filter(|l| !l.is_empty()).map(String::from).collect()
}

/// What differs between the set and the lock, by path (empty: the same set).
pub fn lock_drift(lock: &[String], libs: &[String]) -> Vec<String> {
    let key = |l: &String| l.split_whitespace().nth(1).unwrap_or("").to_string();
    let locked: BTreeMap<String, &String> = lock.iter().map(|l| (key(l), l)).collect();
    let mut d = Vec::new();
    for l in libs {
        match locked.get(&key(l)) {
            Some(x) if *x == l => {}
            Some(x) => d.push(format!("changed: {} (lock: {})", l, x.split_whitespace().skip(4).take(2).collect::<Vec<_>>().join(" "))),
            None => d.push(format!("not in the lock: {l}")),
        }
    }
    d
}

/// Only the libraries this image carries are compared: a lock line for a library no program of this image needs
/// (libcap of AB-8's dyn-ls) is no drift.
pub(super) fn check_lock(root: &Path, libs: &[String]) -> Result<(), String> {
    let d = lock_drift(&lock_lines(root), libs);
    if d.is_empty() {
        return Ok(());
    }
    note(format!("the glibc library set differs from {LOCK} (CachyOS updated?); `cargo xtask initrd --lock` accepts it:"));
    for l in &d {
        note(format!("  {l}"));
    }
    if strict_lock() {
        return Err(format!("V2_PKG_STRICT_LOCK=1: the library set differs from {LOCK} in {} lines", d.len()));
    }
    Ok(())
}

/// V2_PKG_STRICT_LOCK=1: a library set that differs from the lock is an error.
pub(super) fn strict_lock() -> bool {
    env_var("V2_PKG_STRICT_LOCK").is_some_and(|v| v == "1")
}

/// Writes `libset.lock` from the library lines of an initramfs list.
pub fn write_lock(root: &Path, list: &str) -> Result<usize, String> {
    let libs: Vec<&str> = list.lines().filter(|l| l.starts_with("lib ")).collect();
    if libs.is_empty() {
        return Err("this build has no glibc library set; nothing to lock".into());
    }
    let mut s = String::from(
        "# UL-5: the glibc library set of the image, as the build host (CachyOS) gave it. Written by `cargo xtask initrd\n\
         # --lock`; every image build compares its set with this file and notes what differs.\n\
         # lib <path on V2> <size> <sha256> <package> <version> <licences, ' | ' between pacman's entries>\n\
         # A build compares only the libraries it carries (a needed one, like libcap for AB-8's dyn-ls, may be absent);\n\
         # V2_PKG_STRICT_LOCK=1 makes a difference an error.\n",
    );
    for l in &libs {
        s.push_str(l);
        s.push('\n');
    }
    std::fs::write(root.join(LOCK), s).map_err(|e| format!("{LOCK}: {e}"))?;
    Ok(libs.len())
}
