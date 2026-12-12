//! The Linux transcripts the ktests compare with (host/tests/fs/*-linux.txt): blocks that start with
//! `=== <mode>`, then the line the program ended with, then its stdout lines; `#` lines are comments.

use alloc::vec::Vec;

/// The block of `mode` in `text`: (end line, stdout lines). `setup:` lines (what the recording run did before the
/// program) are not the program's stdout and are left out.
pub(crate) fn block(text: &'static str, mode: &str) -> Option<(&'static str, Vec<&'static str>)> {
    let mut inside = false;
    let mut end = None;
    let mut v = Vec::new();
    for l in text.lines().filter(|l| !l.starts_with('#')) {
        if let Some(m) = l.strip_prefix("=== ") {
            if inside {
                break;
            }
            inside = m == mode;
        } else if inside && end.is_none() {
            end = Some(l);
        } else if inside && !l.starts_with("setup:") {
            v.push(l);
        }
    }
    end.map(|e| (e, v))
}
