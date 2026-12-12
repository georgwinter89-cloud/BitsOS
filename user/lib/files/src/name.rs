//! A name exactly as the file system stores it, and how it is shown. The stored bytes (`raw`) are the truth for
//! opening, renaming and copying; a name that is not UTF-8 is shown losslessly: each byte that is no part of valid
//! UTF-8 as `\xNN`, each backslash as `\\`, and `is_text` false, so two different names never look the same and
//! the shown form leads back to the bytes (`from_shown`).

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Name {
    pub raw: OsString,
    pub shown: String,
    /// The name is valid UTF-8 and `shown` is it, byte for byte.
    pub is_text: bool,
}

impl Name {
    pub fn new(raw: &OsStr) -> Name {
        match raw.to_str() {
            Some(s) => Name { raw: raw.to_os_string(), shown: s.to_string(), is_text: true },
            None => Name { raw: raw.to_os_string(), shown: escaped(raw.as_bytes()), is_text: false },
        }
    }

    /// The bytes of a shown name: as it is when `is_text`, else `\xNN` and `\\` undone. None: not such a form.
    pub fn from_shown(shown: &str, is_text: bool) -> Option<OsString> {
        if is_text {
            return Some(OsString::from(shown));
        }
        let mut out = Vec::with_capacity(shown.len());
        let b = shown.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] != b'\\' {
                out.push(b[i]);
                i += 1;
                continue;
            }
            match b.get(i + 1) {
                Some(b'\\') => {
                    out.push(b'\\');
                    i += 2;
                }
                Some(b'x') => {
                    let hex = std::str::from_utf8(b.get(i + 2..i + 4)?).ok()?;
                    out.push(u8::from_str_radix(hex, 16).ok()?);
                    i += 4;
                }
                _ => return None,
            }
        }
        Some(OsString::from_vec(out))
    }
}

/// The shown form of any name (for error lines).
pub fn shown(raw: &OsStr) -> String {
    Name::new(raw).shown
}

/// A path's own name as shown, or the whole path where it has none (`/`).
pub fn shown_file(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), shown)
}

fn escaped(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.push_str(&s.replace('\\', "\\\\"));
                break;
            }
            Err(e) => {
                let (good, bad) = rest.split_at(e.valid_up_to());
                // `good` is valid UTF-8 up to `valid_up_to`, so the lossy reading changes nothing.
                out.push_str(&String::from_utf8_lossy(good).replace('\\', "\\\\"));
                // No error length: the input ends inside a sequence, so the rest is the bad part.
                let n = e.error_len().unwrap_or(bad.len());
                for byte in &bad[..n] {
                    out.push_str(&format!("\\x{byte:02x}"));
                }
                rest = &bad[n..];
            }
        }
    }
    out
}
