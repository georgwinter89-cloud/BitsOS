//! Small text files the pages read (/proc, /sys, the benchmark's reports): at most `max` bytes, UTF-8. A file that
//! is not there is a state the pages show ("no source", "no run yet"); every other error is reported once per path
//! until the path reads again, and the page shows the same as for a missing file.

use std::io::{self, Read};
use std::path::Path;

use super::Latch;

static FILES: Latch = Latch::new();

/// Whether `e` says the thing is not there (no file, or the process of a /proc/<pid> file is gone).
pub fn absent(e: &io::Error) -> bool {
    super::not_found(e) || e.raw_os_error() == Some(libc::ESRCH)
}

/// The PID of a path under `/proc/PID`.
fn proc_pid(p: &Path) -> Option<&str> {
    let pid = p.strip_prefix("/proc").ok()?.components().next()?.as_os_str().to_str()?;
    (!pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())).then_some(pid)
}

/// A file of another user's process the kernel does not show us (/proc/PID/io, fdinfo: EACCES, EPERM): its
/// value is not there for this desktop, as for a missing file.
fn not_ours(p: &Path, e: &io::Error) -> bool {
    proc_pid(p).is_some() && matches!(e.raw_os_error(), Some(libc::EACCES | libc::EPERM))
}

/// The text, or None for a missing file and (reported) for any other failure.
pub fn read(p: &Path, max: u64) -> Option<String> {
    let mut s = String::new();
    found(p, std::fs::File::open(p).and_then(|f| f.take(max).read_to_string(&mut s)))?;
    Some(s)
}

/// The bytes (/proc/PID/cmdline), like [`read`].
pub fn read_bytes(p: &Path, max: u64) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    found(p, std::fs::File::open(p).and_then(|f| f.take(max).read_to_end(&mut v)))?;
    Some(v)
}

/// The value of an I/O result about `p` (an open, a metadata, a read): a missing `p` is None quietly, any other
/// error None and reported once per path until it works again.
pub fn found<T>(p: &Path, r: io::Result<T>) -> Option<T> {
    let key = p.to_string_lossy();
    match r {
        Ok(v) => {
            FILES.works(&key);
            Some(v)
        }
        Err(e) if absent(&e) || not_ours(p, &e) => {
            FILES.works(&key);
            None
        }
        Err(e) => {
            failed(&key, &e);
            None
        }
    }
}

/// A kernel file of `kind` ("/proc/PID/stat") whose text has not the shape its documentation gives: the parse's
/// result is handed through, a None reported once per kind until one parses again.
pub fn shape<T>(kind: &str, parsed: Option<T>) -> Option<T> {
    match parsed {
        Some(_) => SHAPES.works(kind),
        None => SHAPES.fail(kind, "file.bad_shape", || format!("file={}", svcevents::q(kind))),
    }
    parsed
}

static SHAPES: Latch = Latch::new();

/// The program file of process `pid` (`/proc/PID/exe`). A process that is gone, or one of another user whose exe
/// the kernel does not show us (EACCES), has none; any other error is reported like [`read`]'s.
pub fn exe_of(pid: u32) -> Option<String> {
    let path = format!("/proc/{pid}/exe");
    match std::fs::read_link(&path) {
        Ok(p) => Some(p.to_string_lossy().into_owned()),
        Err(e) if absent(&e) || e.raw_os_error() == Some(libc::EACCES) => None,
        Err(e) => {
            failed(&path, &e);
            None
        }
    }
}

/// A read of `p` outside [`read`] failed with `e` (a directory, a link, a whole file): reported like [`read`]'s.
/// A failing /proc/PID path is never read again once its process ended, so before one fails, the failing paths
/// of ended processes are forgotten: the list holds no more than the living processes' paths.
pub fn failed(path: &str, e: &dyn std::fmt::Display) {
    if proc_pid(Path::new(path)).is_some() {
        FILES.forget(|k| proc_pid(Path::new(k)).is_some_and(|pid| !Path::new("/proc").join(pid).exists()));
    }
    FILES.fail(path, "file.read_failed", || svcevents::io_fields(Path::new(path), e));
}

/// A read of `path` outside [`read`] worked: its next failure is reported again.
pub fn works(path: &str) {
    FILES.works(path);
}

#[cfg(test)]
mod tests {
    use super::super::tests::{capture, lines};

    #[test]
    fn a_missing_file_is_quiet_and_an_unreadable_one_is_reported_once() {
        let c = capture();
        let d = std::env::temp_dir().join(format!("bitscomp-text-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(super::read(&d.join("none"), 64), None);
        let bad = d.join("bad");
        std::fs::write(&bad, [0xff, 0xfe]).unwrap();
        assert_eq!(super::read(&bad, 64), None);
        assert_eq!(super::read(&bad, 64), None);
        std::fs::write(&bad, "ok\n").unwrap();
        assert_eq!(super::read(&bad, 64).as_deref(), Some("ok\n"));
        let l = lines(&c);
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].starts_with("bitscomp file.read_failed path=") && l[0].contains("valid UTF-8"), "{l:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
