//! The client side of a program that owns keys (bitsjournal, bitsaccess, bitssnap): its registration (op
//! `register`, CL-1), one question to settingsd, and the reading of its keys, registered first when settingsd
//! does not know them. Without settingsd the program's defaults hold: a registry that hangs never stops it (B4).

use crate::json::{self, Json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// An int key: (key, min, max, default, German, English).
pub type IntKey = (&'static str, i64, i64, i64, &'static str, &'static str);

/// A key's text in both languages.
pub fn text(de: &str, en: &str) -> Json {
    Json::obj().with("de", de).with("en", en)
}

pub fn bool_key(key: &str, default: bool, de: &str, en: &str) -> Json {
    Json::obj().with("key", key).with("schema", Json::obj().with("type", "bool")).with("default", default).with("text", text(de, en))
}

pub fn int_key(k: &IntKey) -> Json {
    let (key, min, max, d, de, en) = *k;
    Json::obj().with("key", key).with("schema", Json::obj().with("type", "int").with("min", min).with("max", max)).with("default", d).with("text", text(de, en))
}

/// A bool key's value. settingsd checks every value against the schema its owner registered, so another type
/// means the registry and the owner disagree: the error names the key and the value, the caller keeps its own.
pub fn bool_value(key: &str, v: &Json) -> Result<bool, String> {
    v.as_bool().ok_or_else(|| format!("{key}: not a bool: {}", v.to_text()))
}

/// An int key's value, clamped to its range in `ints` (any range for a key not listed); errors as `bool_value`.
pub fn int_value(ints: &[IntKey], key: &str, v: &Json) -> Result<u64, String> {
    let (lo, hi) = ints.iter().find(|k| k.0 == key).map_or((0, i64::MAX), |k| (k.1, k.2));
    v.as_i64().map(|n| n.clamp(lo, hi) as u64).ok_or_else(|| format!("{key}: not a number: {}", v.to_text()))
}

/// A text key's value; errors as `bool_value`.
pub fn text_value<'a>(key: &str, v: &'a Json) -> Result<&'a str, String> {
    v.as_str().ok_or_else(|| format!("{key}: not a text: {}", v.to_text()))
}

/// The registration request of `owner` for `keys`.
pub fn register(owner: &str, keys: Vec<Json>) -> String {
    Json::obj().with("op", "register").with("owner", owner).with("keys", keys).to_text()
}

/// One request line to settingsd and its answer, 3 s at most each way.
pub fn ask(sock: &str, req: &str) -> Result<Json, String> {
    let s = UnixStream::connect(sock).map_err(|e| format!("{sock}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
    let mut w = s.try_clone().map_err(|e| e.to_string())?;
    writeln!(w, "{req}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|e| e.to_string())?;
    json::parse(line.trim()).map_err(|e| format!("settingsd answered {line:?}: {e}"))
}

/// Reads `first`, then `rest`, into `set`: `first` unknown, `register()` is sent and it is asked again. A key of
/// `optional` that settingsd does not answer keeps its default without a note. The note says why defaults (or
/// what was read) are used.
pub fn load(sock: &str, register: &dyn Fn() -> String, first: &str, rest: &[&str], optional: &[&str], set: &mut dyn FnMut(&str, &Json)) -> Option<String> {
    let get = |key: &str| ask(sock, &Json::obj().with("op", "get").with("key", key).to_text());
    let answer = match get(first) {
        Ok(j) if j.str("error") == Some("unknown_key") => match ask(sock, &register()) {
            Ok(r) if r.get("ok").and_then(Json::as_bool) == Some(true) => get(first),
            Ok(r) => return Some(format!("settingsd refused the {}.* keys: {}", first.split_once('.').map_or(first, |(p, _)| p), r.to_text())),
            Err(e) => return Some(e),
        },
        other => other,
    };
    let j = match answer {
        Ok(j) => j,
        Err(e) => return Some(e),
    };
    let mut note = None;
    for key in std::iter::once(first).chain(rest.iter().copied()) {
        let a = if key == first { Ok(j.clone()) } else { get(key) };
        match a {
            Ok(a) if a.get("ok").and_then(Json::as_bool) == Some(true) => {
                if let Some(v) = a.get("value") {
                    set(key, v);
                }
            }
            Ok(_) if optional.contains(&key) => {}
            Ok(a) => note = Some(format!("{key}: {}", a.to_text())),
            Err(e) => note = Some(format!("{key}: {e}")),
        }
    }
    note
}
