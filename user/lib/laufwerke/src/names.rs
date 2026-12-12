//! Which names Windows can carry (Microsoft's file naming rules: reserved characters, control characters,
//! trailing dot or space, the device names). A name that breaks a rule is reported, never changed.

use std::ffi::OsStr;
use std::fmt;

/// Why a name cannot be shown in the Windows form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    NotUtf8,
    Empty,
    /// `.` or `..`: a step, not a name.
    Dot,
    /// One of `< > : " | ? * \` (the backslash is an ordinary character in Linux names but Windows' separator).
    Char(char),
    /// A control character 0x01..0x1F.
    Control(u8),
    TrailingDot,
    TrailingSpace,
    /// A device name (CON, PRN, AUX, NUL, CONIN$, CONOUT$, COM0..9, LPT0..9, also with an extension: NUL.txt).
    Reserved,
    /// Longer than 255 UTF-16 units.
    TooLong(usize),
}

const FORBIDDEN: [char; 9] = ['<', '>', ':', '"', '|', '?', '*', '\\', '/'];
/// The names of Wine 11.22's `RtlIsDosDeviceName_U` (its ntdll.dll holds exactly these beside COM and LPT; the
/// old `CLOCK$` is not among them).
const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
const PORTS: [&str; 2] = ["COM", "LPT"];
/// The port numbers Windows reserves, the superscripts included.
const PORT_DIGITS: &str = "0123456789¹²³";
const MAX_UNITS: usize = 255;

/// `name` as text if Windows can carry it.
pub fn check_name(name: &OsStr) -> Result<&str, Why> {
    let s = name.to_str().ok_or(Why::NotUtf8)?;
    if s.is_empty() {
        return Err(Why::Empty);
    }
    if s == "." || s == ".." {
        return Err(Why::Dot);
    }
    if let Some(c) = s.chars().find(|c| FORBIDDEN.contains(c)) {
        return Err(Why::Char(c));
    }
    if let Some(b) = s.bytes().find(|b| (1..0x20).contains(b)) {
        return Err(Why::Control(b));
    }
    if s.ends_with('.') {
        return Err(Why::TrailingDot);
    }
    if s.ends_with(' ') {
        return Err(Why::TrailingSpace);
    }
    if reserved(s) {
        return Err(Why::Reserved);
    }
    let units = s.encode_utf16().count();
    if units > MAX_UNITS {
        return Err(Why::TooLong(units));
    }
    Ok(s)
}

/// Windows takes the part before the first dot, spaces before that dot dropped, as the device name: `NUL.tar.gz`
/// and `con .txt` are reserved, `CONSOLE` and `NULL.txt` are not.
fn reserved(s: &str) -> bool {
    let stem = s.split_once('.').map_or(s, |(stem, _)| stem).trim_end_matches(' ');
    if DEVICES.iter().any(|d| stem.eq_ignore_ascii_case(d)) {
        return true;
    }
    let mut chars = stem.chars();
    let head: String = chars.by_ref().take(3).collect();
    let rest: Vec<char> = chars.collect();
    PORTS.iter().any(|p| head.eq_ignore_ascii_case(p)) && rest.len() == 1 && PORT_DIGITS.contains(rest[0])
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Why::NotUtf8 => write!(f, "der Name ist kein gültiger Text"),
            Why::Empty => write!(f, "der Name ist leer"),
            Why::Dot => write!(f, "„.“ und „..“ sind keine Namen"),
            Why::Char(c) => write!(f, "das Zeichen „{c}“ ist unter Windows in Namen nicht erlaubt"),
            Why::Control(b) => write!(f, "ein Steuerzeichen (0x{b:02x}) ist unter Windows in Namen nicht erlaubt"),
            Why::TrailingDot => write!(f, "Windows erlaubt keinen Punkt am Ende eines Namens"),
            Why::TrailingSpace => write!(f, "Windows erlaubt kein Leerzeichen am Ende eines Namens"),
            Why::Reserved => write!(f, "der Name gehört unter Windows einem Gerät (wie CON oder NUL)"),
            Why::TooLong(n) => write!(f, "der Name ist für Windows zu lang ({n} Zeichen, höchstens {MAX_UNITS})"),
        }
    }
}
