//! Wave 62 (plan/spec/windows-raeume.md step 56): a text copied in one room and pasted in the other is converted
//! when the whole text is one path the map knows, both ways by the map's own rules (`Map::to_windows`,
//! `Map::to_linux`). Anything else passes unchanged: a sentence with a path inside, several lines (one line end
//! counts as a second line), spaces around the path, a path on no drive or in a hidden folder, a name Windows
//! cannot carry. One pair of double quotes around the path stays around the converted one, as the file view's
//! "Pfad kopieren" writes them. Lexical like the map: the disk is never asked whether the path exists.

use crate::{Map, PathError};
use std::path::Path;

/// The form a pasted path takes: the receiving room's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// `/data/Bilder/Hafen.jpg` (a BitsOS room).
    Linux,
    /// `D:\Bilder\Hafen.jpg` (a Windows room).
    Windows,
}

/// The longest text that can be one path: a Windows path has at most 32,767 UTF-16 units (each at most 3 bytes
/// of UTF-8, a pair of them 4), a Linux one at most 4,096 bytes (PATH_MAX), and a pair of quotes may stand around
/// it. A longer text is no path, so a paste passing through bitscomp needs to hold no more of it than this.
pub const PATH_TEXT_MAX: usize = 3 * 32_767 + 2;

/// `text` in the form `to` when it is one path the map converts; None: it passes unchanged.
pub fn paste_path(map: &Map, to: Form, text: &str) -> Option<String> {
    if text.len() > PATH_TEXT_MAX || text.contains(['\n', '\r']) {
        return None;
    }
    let (inner, quoted) = match text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        Some(inner) => (inner, true),
        None => (text, false),
    };
    // Every refusal of the map (and a Linux path that is no text) only says the text is not one such path.
    let converted = match converted(map, to, inner) {
        Ok(Some(c)) => c,
        Ok(None) | Err(_) => return None,
    };
    Some(if quoted { format!("\"{converted}\"") } else { converted })
}

/// The map's answer for `inner`; Ok(None): a Windows target for a text that does not start as a Linux path
/// (`to_windows` alone would take a relative one's refusal for the same), or a Linux path that is no UTF-8.
fn converted(map: &Map, to: Form, inner: &str) -> Result<Option<String>, PathError> {
    Ok(match to {
        Form::Windows if inner.starts_with('/') => Some(map.to_windows(Path::new(inner))?),
        Form::Windows => None,
        Form::Linux => map.to_linux(inner)?.into_os_string().into_string().ok(),
    })
}
