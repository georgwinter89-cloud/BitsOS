//! The desktop's services over a program's line beside its window (Georg 08.12.): a notification under the
//! program's name, a file Georg picks in BitsOS's file dialog, a PDF made into pictures outside the program's view.
//! The requests and their bounds, checked at both ends (the client before it sends, bitscomp before any work). A
//! request with an id is answered by that id (`Event::Picked`, `Page`, `Cancelled`, `Refused`); a notification is
//! not answered. Each bound says why it is that.

use serde::{Deserialize, Serialize};

use crate::check::id_ok;
use crate::frame::MAX_FRAME;

/// Bytes of a notification's title: the notice line under the address bar holds one line of about 150
/// characters at its 13 px, and the program's name stands before it.
pub const MAX_NOTE_TITLE: usize = 64;
/// Bytes of a notification's text after its title (the rest of that one line).
pub const MAX_NOTE_TEXT: usize = 192;
/// Bytes of a file dialog's title: the dialog's header line.
pub const MAX_PICK_TITLE: usize = 128;
/// The largest file or PDF that crosses the line: its base64 (4 bytes for 3) fills one frame with 64 KiB left
/// for the message around it (its id, its name).
pub const MAX_FILE: usize = (MAX_FRAME - (64 << 10)) / 4 * 3;
/// The longest side of a page as a picture, in pixels: the largest whose page, even as a square that does not
/// compress at all (8-bit RGB, 3 bytes and a filter byte a row), still fits `MAX_FILE` as one PNG.
pub const MAX_SIDE: u32 = 2000;
const _: () = assert!(page_png_max(MAX_SIDE) <= MAX_FILE);

/// The most bytes a page's PNG of `long_side` pixels can have: a square page that does not compress at all (8-bit
/// RGB, 3 bytes and a filter byte a row, in deflate's stored blocks of at most 65535 bytes with 5 bytes each),
/// zlib's 6 bytes and the PNG's signature, header and end around it (57). A program that hands the pages on to a
/// smaller bound (the AI's picture) asks for a long side whose pages fit it.
pub const fn page_png_max(long_side: u32) -> usize {
    let side = long_side as usize;
    let rows = side * (1 + 3 * side);
    rows + rows.div_ceil(65535) * 5 + 6 + 57
}
/// The shortest long side asked for: a page smaller than this shows nothing anyone could read.
pub const MIN_SIDE: u32 = 16;

/// A notification: the program's name from its `.desktop` file goes before it, never words of the program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// A kind of file a program takes, known by its first bytes (never by its name).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Png,
    Jpeg,
    Pdf,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Png, Kind::Jpeg, Kind::Pdf];

    /// The kind of `bytes` by their first bytes. A PDF's header may follow up to 1024 bytes of something else
    /// (ISO 32000-1, annex H.3, note 13), as readers take it.
    pub fn of(bytes: &[u8]) -> Option<Kind> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Kind::Png)
        } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            Some(Kind::Jpeg)
        } else if bytes[..bytes.len().min(1024)].windows(5).any(|w| w == b"%PDF-") {
            Some(Kind::Pdf)
        } else {
            None
        }
    }

    /// Its name in Georg's words.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Png => "PNG",
            Kind::Jpeg => "JPEG",
            Kind::Pdf => "PDF",
        }
    }

    /// The file name patterns the dialog lists it by (its content decides, these only sort the folder).
    pub fn globs(self) -> &'static [&'static str] {
        match self {
            Kind::Png => &["*.png", "*.PNG"],
            Kind::Jpeg => &["*.jpg", "*.jpeg", "*.JPG", "*.JPEG"],
            Kind::Pdf => &["*.pdf", "*.PDF"],
        }
    }
}

/// The kinds in Georg's words: "PNG, JPEG oder PDF".
pub fn kinds_words(kinds: &[Kind]) -> String {
    let w: Vec<&str> = kinds.iter().map(|k| k.word()).collect();
    match w.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} oder {last}", rest.join(", ")),
        _ => w.join(""),
    }
}

/// A file Georg picks in BitsOS's file dialog: its title, the kinds the program takes and the most bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    pub id: String,
    pub title: String,
    pub kinds: Vec<Kind>,
    pub max_bytes: u64,
}

/// A PDF (its bytes as base64) made into PNG pictures, one per page, each `long_side` pixels on its longer side.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pages {
    pub id: String,
    pub pdf: String,
    pub long_side: u32,
}

fn one_line(what: &str, t: &str, max: usize) -> Result<(), String> {
    if t.len() > max {
        return Err(format!("{what} is {} bytes long (at most {max})", t.len()));
    }
    if t.chars().any(char::is_control) {
        return Err(format!("{what} holds a control character"));
    }
    Ok(())
}

/// Bytes as the base64 a file, a PDF or a page crosses the line in.
pub fn base64(bytes: &[u8]) -> String {
    bitsact::base64::encode(bytes)
}

/// Whether a notification keeps its bounds.
pub fn note(n: &Note) -> Result<(), String> {
    if n.title.trim().is_empty() {
        return Err("a notification without a title".into());
    }
    one_line("a notification's title", &n.title, MAX_NOTE_TITLE)?;
    one_line("a notification's text", &n.text, MAX_NOTE_TEXT)
}

/// Whether a request's id can name it (an id that cannot is answered by nobody: the line ends).
pub fn request_id(id: &str) -> Result<(), String> {
    if id_ok(id) { Ok(()) } else { Err(format!("{:?} is no request id (letters, digits, . _ -, at most 64 bytes)", id.chars().take(64).collect::<String>())) }
}

/// Whether a file request keeps its bounds; the reason (German, for the program to show) when not.
pub fn pick(p: &Pick) -> Result<(), String> {
    if p.title.len() > MAX_PICK_TITLE || p.title.chars().any(char::is_control) {
        return Err(format!("Der Titel der Dateiauswahl ist länger als {MAX_PICK_TITLE} Bytes oder enthält Steuerzeichen."));
    }
    if p.kinds.is_empty() {
        return Err("Die Dateiauswahl nennt keine Art von Datei (PNG, JPEG oder PDF).".into());
    }
    if p.max_bytes == 0 || p.max_bytes > MAX_FILE as u64 {
        return Err(format!("Eine Datei über die Programmverbindung hat 1 bis {MAX_FILE} Bytes, nicht {}.", p.max_bytes));
    }
    Ok(())
}

/// The PDF of a page request, when the request keeps its bounds; the reason (German) when not.
pub fn pages(p: &Pages) -> Result<Vec<u8>, String> {
    if !(MIN_SIDE..=MAX_SIDE).contains(&p.long_side) {
        return Err(format!("Die lange Seite eines Bildes hat {MIN_SIDE} bis {MAX_SIDE} Pixel, nicht {}.", p.long_side));
    }
    if p.pdf.len() > MAX_FILE.div_ceil(3) * 4 {
        return Err(format!("Das PDF ist größer als {MAX_FILE} Bytes."));
    }
    let b = bitsact::base64::decode(&p.pdf).map_err(|e| format!("Das PDF kam nicht als Base64 an ({e})."))?;
    if b.len() > MAX_FILE {
        return Err(format!("Das PDF ist größer als {MAX_FILE} Bytes."));
    }
    if Kind::of(&b) != Some(Kind::Pdf) {
        return Err("Das ist kein PDF: sein Kopf „%PDF-“ fehlt.".into());
    }
    Ok(b)
}
