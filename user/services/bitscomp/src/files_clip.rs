//! Wave 60: files on the clipboard as Linux file managers put them there, so they paste between file view
//! windows and into other programs: `x-special/gnome-copied-files` (`copy` or `cut`, then one `file://` URI per
//! line; Nautilus's and GTK's), `text/uri-list` (RFC 2483: URIs with CRLF) and the paths as plain text. A URI
//! carries every byte of a Linux name (RFC 3986 percent-encoding), so a name that is no text survives.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

pub const GNOME: &str = "x-special/gnome-copied-files";
pub const URIS: &str = "text/uri-list";
pub const TEXT: &str = "text/plain;charset=utf-8";
/// What a text paste takes, best first (wl_data_offer's types as programs give them).
pub const TEXTS: [&str; 4] = [TEXT, "text/plain", "UTF8_STRING", "STRING"];

/// A path as a `file://` URI, byte for byte as GLib's g_filename_to_uri writes it (GTK, Nautilus and the portal
/// backends): RFC 3986's unreserved set, `/` and the sub-delims a path may carry (`!$&'()*+,=:@`) stay, every other
/// byte is percent-encoded (`;` too, as GLib does).
pub fn uri(p: &Path) -> String {
    let mut s = String::from("file://");
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~!$&'()*+,=:@".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// The path of a local `file://` URI (`file:///x` or `file://localhost/x`); None for anything else.
pub fn path_of(u: &str) -> Option<PathBuf> {
    let rest = u.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(OsString::from_vec(out)))
}

/// The bytes a type offers for these files.
pub fn encode(mime: &str, cut: bool, paths: &[PathBuf]) -> Option<Vec<u8>> {
    match mime {
        GNOME => {
            let mut s = String::from(if cut { "cut" } else { "copy" });
            for p in paths {
                s.push('\n');
                s.push_str(&uri(p));
            }
            Some(s.into_bytes())
        }
        URIS => Some(paths.iter().map(|p| uri(p) + "\r\n").collect::<String>().into_bytes()),
        m if TEXTS.contains(&m) => {
            let mut b = Vec::new();
            for (i, p) in paths.iter().enumerate() {
                if i > 0 {
                    b.push(b'\n');
                }
                b.extend_from_slice(p.as_os_str().as_bytes());
            }
            Some(b)
        }
        _ => None,
    }
}

/// Files from the clipboard: (cut, paths). The GNOME type says whether they were cut; a URI list is a copy.
/// Lines that are no local file URI (`#` comments of RFC 2483, other schemes) are left out.
pub fn decode(mime: &str, data: &[u8]) -> Option<(bool, Vec<PathBuf>)> {
    let text = String::from_utf8_lossy(data);
    let mut lines = text.split(['\n', '\r']).map(str::trim).filter(|l| !l.is_empty());
    let cut = match mime {
        GNOME => match lines.next()? {
            "cut" => true,
            "copy" => false,
            _ => return None,
        },
        URIS => false,
        _ => return None,
    };
    let paths: Vec<PathBuf> = lines.filter(|l| !l.starts_with('#')).filter_map(path_of).collect();
    Some((cut, paths))
}

/// The best type of an offer for files (None: it holds none).
pub fn files_type(offered: &[String]) -> Option<&'static str> {
    [GNOME, URIS].into_iter().find(|t| offered.iter().any(|o| o == t))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names with spaces, umlauts, `%` and bytes that are no UTF-8 go there and back unchanged.
    #[test]
    fn uris_carry_every_byte_of_a_name() {
        let odd = PathBuf::from(OsString::from_vec(b"/data/a\xffb".to_vec()));
        for p in [PathBuf::from("/data/Bilder/Hafen.JPG"), PathBuf::from("/data/Für mich/100%.txt"), odd] {
            assert_eq!(path_of(&uri(&p)).as_ref(), Some(&p), "{}", uri(&p));
        }
        assert_eq!(uri(Path::new("/data/a b")), "file:///data/a%20b");
        assert_eq!(path_of("file://localhost/x"), Some(PathBuf::from("/x")));
        assert_eq!(path_of("https://x/y"), None);
        assert_eq!(path_of("file://host/x"), None);
    }

    /// The URIs are GLib's g_filename_to_uri bytes (taken from the Gaming-PC's glib2 2.90.1), so a program
    /// that compares them with its own gets the same text.
    #[test]
    fn uris_are_glibs() {
        let every: Vec<u8> = b"/".iter().copied().chain((32u8..127).filter(|b| *b != b'/')).collect();
        let p = PathBuf::from(OsString::from_vec(every));
        let glib = "file:///%20!%22%23$%25&'()*+,-.0123456789:%3B%3C=%3E%3F@ABCDEFGHIJKLMNOPQRSTUVWXYZ%5B%5C%5D%5E_%60abcdefghijklmnopqrstuvwxyz%7B%7C%7D~";
        assert_eq!(uri(&p), glib);
        assert_eq!(path_of(glib).as_ref(), Some(&p));
        assert_eq!(uri(Path::new("/a+b (1).txt")), "file:///a+b%20(1).txt");
        assert_eq!(uri(&PathBuf::from(OsString::from_vec(b"/\xff\x01x".to_vec()))), "file:///%FF%01x");
    }

    /// Nautilus's cut and copy lines and a URI list decode to the files and whether they were cut.
    #[test]
    fn the_clipboard_types_decode_as_file_managers_write_them() {
        let paths = vec![PathBuf::from("/data/a"), PathBuf::from("/data/b c")];
        let g = encode(GNOME, true, &paths).unwrap();
        assert_eq!(String::from_utf8(g.clone()).unwrap(), "cut\nfile:///data/a\nfile:///data/b%20c");
        assert_eq!(decode(GNOME, &g), Some((true, paths.clone())));
        let u = encode(URIS, false, &paths).unwrap();
        assert_eq!(decode(URIS, &u), Some((false, paths.clone())));
        assert_eq!(decode(URIS, b"# comment\r\nfile:///x\r\nhttp://y\r\n"), Some((false, vec![PathBuf::from("/x")])));
        assert_eq!(decode(GNOME, b"move\nfile:///x"), None);
        assert_eq!(encode(TEXT, false, &paths).unwrap(), b"/data/a\n/data/b c");
        assert_eq!(files_type(&["text/plain".into(), URIS.into(), GNOME.into()]), Some(GNOME));
        assert_eq!(files_type(&["text/plain".into()]), None);
    }
}
