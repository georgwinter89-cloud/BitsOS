//! Wave 70 (TB, plan/spec/tv-block.md): the TV item of the top bar as fritzd states it. fritzd's protocol (section
//! 4.1) read and written here: its state line, its answers, the request lines; what each state shows (label, look,
//! tooltip) and what a click on it does; the list of free times. Pure: the link (`tv_link`), the bar (`tv_app`) and
//! the settings page (`tv_page`) build on it. The bar shows only what fritzd's state line says (the box's truth),
//! never what bitscomp last sent.

use mcpreg::Json;

use crate::install_dialog::{Dur, dur_label, until_of};

/// The longest name drawn of a device (the box lets names be long).
pub const NAME_MAX: usize = 64;

/// A device of the box's host list (also the chosen TV in the state line).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub mac: String,
    pub ip: Option<String>,
    pub online: bool,
}

/// fritzd's `state`: set up (a login and a TV chosen), the TV as the box last named it (None: the box has not named
/// it yet, it was not reached or does not know the TV), whether the box blocks it (None: not known yet), until when
/// a free time runs (None with `blocked` false: until further notice), and the grey state's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub set_up: bool,
    pub tv: Option<Device>,
    pub blocked: Option<bool>,
    pub until: Option<i64>,
    pub error: Option<String>,
}

/// The item as the bar draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub label: String,
    /// The icon crossed out (blocked, also as the last confirmed state behind the grey one).
    pub crossed: bool,
    /// Greyed: the box is not reachable, the last command failed, or nothing is known yet.
    pub grey: bool,
    /// Shown while the pointer is on the grey item: the error and the state the box last confirmed.
    pub tip: Option<String>,
}

/// What a click on the item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    /// Blocked: the list of free times opens (or closes).
    List,
    /// Free: block at once.
    Block,
    /// Nothing known to act on yet.
    Nothing,
}

pub const GREY: &str = "TV: Fritzbox nicht erreichbar";
pub const ASKING: &str = "TV: wird abgefragt";
/// "bis auf Weiteres": free until Georg blocks again (fritzd's `until` null).
pub const FOREVER: &str = "bis auf Weiteres";
/// The list's choices: 30 min, 1 h, 2 h (install_dialog's `Dur`), then until further notice (no "bis 8 Uhr").
pub const FREE: [Option<Dur>; 4] = [Some(Dur::Secs(1800)), Some(Dur::Secs(3600)), Some(Dur::Secs(7200)), None];

pub fn free_label(d: Option<Dur>) -> String {
    d.map_or_else(|| FOREVER.to_string(), dur_label)
}

/// The `until` a choice sends at Unix time `now`: None for until further notice.
pub fn free_until(d: Option<Dur>, now: i64) -> Option<i64> {
    d.map(|d| until_of(d, now, 0))
}

fn short(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// A device object as fritzd writes it; Err names the field that is missing or of another type.
pub fn device(j: &Json) -> Result<Device, String> {
    let name = j.get("name").and_then(Json::as_str).ok_or("device without name")?;
    let mac = j.get("mac").and_then(Json::as_str).ok_or("device without mac")?;
    let ip = match j.get("ip") {
        Some(Json::Null) => None,
        Some(v) => Some(v.as_str().ok_or("device ip neither text nor null")?.to_string()),
        None => return Err("device without ip".into()),
    };
    let online = j.get("online").and_then(Json::as_bool).ok_or("device without online")?;
    Ok(Device { name: short(name, NAME_MAX), mac: short(mac, 32), ip: ip.map(|i| short(&i, 64)), online })
}

/// A field that is either `kind` or null.
fn nullable<'a, T>(j: &'a Json, k: &str, kind: impl Fn(&'a Json) -> Option<T>) -> Result<Option<T>, String> {
    match j.get(k) {
        Some(Json::Null) => Ok(None),
        Some(v) => kind(v).map(Some).ok_or_else(|| format!("state field {k} of another type")),
        None => Err(format!("state without {k}")),
    }
}

/// The state object of a `watch` line (`{"state":{...}}`, also with `"ok":true`). Err: why it is not understood,
/// or fritzd's own refusal (`{"ok":false,"error":...}`).
pub fn parse_state(line: &str) -> Result<State, String> {
    let j = Json::parse(line.trim())?;
    if j.get("ok").and_then(Json::as_bool) == Some(false) {
        return Err(format!("fritzd refused: {}", error_of(&j)));
    }
    let s = j.get("state").ok_or("a line without state")?;
    let set_up = s.get("set_up").and_then(Json::as_bool).ok_or("state without set_up")?;
    let tv = match s.get("tv") {
        Some(Json::Null) => None,
        Some(d) => Some(device(d)?),
        None => return Err("state without tv".into()),
    };
    Ok(State {
        set_up,
        tv,
        blocked: nullable(s, "blocked", Json::as_bool)?,
        until: nullable(s, "until", Json::as_i64)?,
        error: nullable(s, "error", Json::as_str)?.map(|e| short(e, 300)),
    })
}

fn error_of(j: &Json) -> String {
    short(j.get("error").and_then(Json::as_str).unwrap_or("ohne Grund"), 300)
}

/// An answer line: Ok(the object) for `"ok":true`, Err(fritzd's plain German reason) else.
pub fn answer(j: &Json) -> Result<Json, String> {
    match j.get("ok").and_then(Json::as_bool) {
        Some(true) => Ok(j.clone()),
        Some(false) => Err(error_of(j)),
        None => Err("Der Fritzbox-Dienst gab eine Antwort, die BitsOS nicht versteht.".into()),
    }
}

/// The state the box confirmed last, in words for the tooltip.
fn confirmed(s: &State, hm: &dyn Fn(i64) -> String) -> String {
    match (s.blocked, s.until) {
        (Some(true), _) => "gesperrt".into(),
        (Some(false), Some(t)) => format!("frei bis {}", hm(t)),
        (Some(false), None) => "frei".into(),
        (None, _) => "noch keiner".into(),
    }
}

/// What the bar shows for `s`; None: no item (not set up). Set up alone decides: a TV the box has not named yet (a
/// wrong password, the box not reached at boot) is the grey item with fritzd's error, not a missing one. `hm`
/// writes a Unix time as "20:30".
pub fn shown(s: &State, hm: &dyn Fn(i64) -> String) -> Option<Shown> {
    if !s.set_up {
        return None;
    }
    let crossed = s.blocked == Some(true);
    if let Some(e) = &s.error {
        let tip = format!("{e} Zuletzt bestätigter Stand: {}.", confirmed(s, hm));
        return Some(Shown { label: GREY.into(), crossed, grey: true, tip: Some(tip) });
    }
    let label = match (s.blocked, s.until) {
        (None, _) => return Some(Shown { label: ASKING.into(), crossed: false, grey: true, tip: None }),
        (Some(true), _) => "TV gesperrt".to_string(),
        (Some(false), Some(t)) => format!("TV frei bis {}", hm(t)),
        (Some(false), None) => "TV frei".to_string(),
    };
    Some(Shown { label, crossed, grey: false, tip: None })
}

/// What a click does in `s`: by the state the box confirmed last (also behind the grey state, where fritzd retries).
pub fn click(s: &State) -> Click {
    match s.blocked {
        Some(true) => Click::List,
        Some(false) => Click::Block,
        None => Click::Nothing,
    }
}

fn line(v: Vec<(&str, Json)>) -> String {
    let mut s = String::new();
    Json::obj(v).write_to(&mut s);
    s.push('\n');
    s
}

/// A request without arguments: `watch`, `block`, `devices`, `probe`, `trust`, `looking`.
pub fn request(op: &str) -> String {
    line(vec![("op", Json::str(op))])
}

/// `free` with its end (Unix seconds), or null for until further notice.
pub fn free(until: Option<i64>) -> String {
    line(vec![("op", Json::str("free")), ("until", until.map_or(Json::Null, |t| Json::Num(t as f64)))])
}

/// `devices`' list.
pub fn devices(j: &Json) -> Result<Vec<Device>, String> {
    let a = j.get("devices").and_then(Json::as_array).ok_or("an answer without devices")?;
    a.iter().map(device).collect()
}

/// `probe`'s answer: the box, whether the user may change settings, the pinned certificate's SHA-256.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    pub model: String,
    pub os: String,
    pub may_change: bool,
    pub cert: String,
}

pub fn probe(j: &Json) -> Result<Probe, String> {
    let s =
        |k: &str| j.get(k).and_then(Json::as_str).map(|v| short(v, 120)).ok_or_else(|| format!("probe without {k}"));
    Ok(Probe {
        model: s("model")?,
        os: s("os")?,
        may_change: j.get("may_change").and_then(Json::as_bool).ok_or("probe without may_change")?,
        cert: s("cert_sha256")?,
    })
}

/// A SHA-256 in hex as groups of eight, so it can be read against the box's own page.
pub fn cert_words(hex: &str) -> String {
    let h: Vec<char> = hex.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_lowercase()).collect();
    h.chunks(8).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
#[path = "tv_tests.rs"]
pub(crate) mod tests;
