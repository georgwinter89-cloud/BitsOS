//! `set.json`, schema v1 (spec §1, as built §7.1): read and checked whole before any shader is looked at. Anything the
//! schema does not name is refused, not ignored: a set is input, and a key a later schema adds must not pass here
//! unseen. The reason is one English line for the journal and the settings page.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::curve::Curve;
use super::{Event, Part, Shape};

/// The longest `ms` (and `ms_out`) of a one-shot event at real speed. Spec §1 said 600; Georg's A-2 (04.12.) caps a
/// one-shot event at 0.6 s at `calm`, so at `medium` a set may be longer (absicht's wipe is the design's 1 s).
pub const MS_MOST: u32 = 2000;
/// The farthest a shader may draw outside its place (`reach`, px at a 1440 px high output).
pub const REACH_MOST: u32 = 512;
/// The longest shader file the runner reads.
pub const SHADER_MOST: usize = 64 * 1024;

/// One event's (or variant's) program and timing.
#[derive(Clone, Debug, PartialEq)]
pub struct Def {
    /// The shader file in the set's folder.
    pub shader: String,
    /// The one-shot part's length at real speed; 0 for a continuous event, and for a boot without a leave.
    pub ms: u32,
    /// The notice's way out (u_p 1..0).
    pub ms_out: u32,
    pub curve: Curve,
    /// How far (px at a 1440 px high output) the shader draws outside its place.
    pub reach: u32,
    /// The boot only: its start screen stands (another picture lies under it, absicht's design-v2 scene), so only its
    /// leave is drawn and the start asks for no frames.
    pub still: bool,
    /// A continuous event only: the parts its program draws (all of the event's when set.json names none). At the
    /// others design v2's still picture stays (A-4).
    pub parts: Vec<Part>,
}

/// A program of the set that no event plays by itself: it takes the inputs of `of` and plays through `ctl fx play` and
/// the page's preview (absicht's glitch, carousel, morph and title reveal).
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub of: Event,
    pub def: Def,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name_de: String,
    pub name_en: String,
    pub events: BTreeMap<Event, Def>,
    pub variants: BTreeMap<String, Variant>,
}

/// A set's id and a variant's name: `[a-z0-9-]{1,32}` (shared with settingsd, which checks the list of sets).
pub use animsetid::id_ok;

/// A shader's file name: a plain name in the set's folder ending in `.frag`, no path.
fn file_ok(s: &str) -> bool {
    let Some(stem) = s.strip_suffix(".frag") else { return false };
    (1..=64).contains(&stem.len()) && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn keys(o: &Map<String, Value>, allowed: &[&str], what: &str) -> Result<(), String> {
    match o.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("{what}: unknown key \"{k}\"")),
        None => Ok(()),
    }
}

fn name(o: &Map<String, Value>, key: &str) -> Result<String, String> {
    let s = o.get(key).and_then(Value::as_str).ok_or_else(|| format!("\"{key}\" is missing or no text"))?;
    if !animsetid::name_ok(s) {
        return Err(format!("\"{key}\" must be 1 to {} characters", animsetid::NAME_MOST));
    }
    Ok(s.trim().to_string())
}

fn number(o: &Map<String, Value>, key: &str, most: u32, what: &str) -> Result<Option<u32>, String> {
    match o.get(key) {
        None => Ok(None),
        Some(v) => match v.as_u64() {
            Some(n) if n <= u64::from(most) => Ok(Some(n as u32)),
            _ => Err(format!("{what}: \"{key}\" must be a whole number 0..{most}")),
        },
    }
}

/// One event's or variant's object, checked against what `shape` (of `event`) needs.
fn def(v: &Value, event: Event, what: &str) -> Result<Def, String> {
    let o = v.as_object().ok_or_else(|| format!("{what}: not an object"))?;
    keys(o, &["shader", "ms", "ms_out", "curve", "reach", "still", "parts"], what)?;
    let shader = o.get("shader").and_then(Value::as_str).ok_or_else(|| format!("{what}: \"shader\" is missing"))?;
    if !file_ok(shader) {
        return Err(format!("{what}: shader \"{shader}\" is no plain file name ending in .frag"));
    }
    let ms = number(o, "ms", MS_MOST, what)?;
    let ms_out = number(o, "ms_out", MS_MOST, what)?;
    let curve = match o.get("curve") {
        None => None,
        Some(c) => {
            let c = c.as_str().unwrap_or("");
            Some(Curve::from_name(c).ok_or_else(|| format!("{what}: curve \"{c}\" is none of {}", curve_names()))?)
        }
    };
    let reach = number(o, "reach", REACH_MOST, what)?.unwrap_or(0);
    let still = match (event, o.get("still")) {
        (_, None) => false,
        (Event::Boot, Some(Value::Bool(b))) => *b,
        (Event::Boot, Some(_)) => return Err(format!("{what}: \"still\" is true or false")),
        (_, Some(_)) => return Err(format!("{what}: only the boot has \"still\"")),
    };
    let timed = |ms: Option<u32>, least: u32| -> Result<(u32, Curve), String> {
        match (ms, curve) {
            (Some(m), Some(c)) if m >= least => Ok((m, c)),
            (Some(_), Some(_)) => Err(format!("{what}: \"ms\" must be {least}..{MS_MOST}")),
            _ => Err(format!("{what}: needs \"ms\" and \"curve\"")),
        }
    };
    let (ms, curve) = match event.shape() {
        Shape::OneShot | Shape::Held => timed(ms, 1)?,
        Shape::Boot => timed(ms, 0)?,
        Shape::Continuous => {
            if ms.is_some() || curve.is_some() {
                return Err(format!("{what}: a continuous event has no \"ms\" or \"curve\""));
            }
            (0, Curve::Linear)
        }
    };
    let ms_out = match (event, ms_out) {
        (Event::Notice, Some(m)) if m >= 1 => m,
        (Event::Notice, _) => return Err(format!("{what}: the notice needs \"ms_out\" 1..{MS_MOST}")),
        (_, Some(_)) => return Err(format!("{what}: only the notice has \"ms_out\"")),
        (_, None) => 0,
    };
    let parts = parts(o.get("parts"), event, what)?;
    Ok(Def { shader: shader.to_string(), ms, ms_out, curve, reach, still, parts })
}

/// A continuous event's `parts`: names of its own parts, none twice; all of them when the key is left out.
fn parts(v: Option<&Value>, event: Event, what: &str) -> Result<Vec<Part>, String> {
    let own: Vec<Part> = Part::ALL.into_iter().filter(|p| p.event() == Some(event)).collect();
    let Some(v) = v else { return Ok(own) };
    if own.is_empty() {
        return Err(format!("{what}: only ambient and assistant have \"parts\""));
    }
    let names = || own.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ");
    let list = v.as_array().ok_or_else(|| format!("{what}: \"parts\" is a list of {}", names()))?;
    let mut got = Vec::new();
    for n in list {
        let p = own.iter().find(|p| n.as_str() == Some(p.name()));
        match p {
            Some(p) if !got.contains(p) => got.push(*p),
            Some(p) => return Err(format!("{what}: part \"{}\" twice", p.name())),
            None => return Err(format!("{what}: part {n} is none of {}", names())),
        }
    }
    Ok(got)
}

fn curve_names() -> String {
    Curve::ALL.iter().map(|c| c.name()).collect::<Vec<_>>().join(", ")
}

/// Reads `set.json` of the folder `folder`; Err: why the set is refused.
pub fn parse(text: &str, folder: &str) -> Result<Manifest, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("set.json is no JSON: {e}"))?;
    let o = v.as_object().ok_or("set.json is no object")?;
    keys(o, &["v", "id", "name_de", "name_en", "accent", "events", "variants"], "set.json")?;
    if o.get("v").and_then(Value::as_u64) != Some(1) {
        return Err("set.json: \"v\" must be 1 (this bitscomp reads schema 1)".into());
    }
    let id = o.get("id").and_then(Value::as_str).ok_or("set.json: \"id\" is missing")?;
    if !id_ok(id) {
        return Err(format!("set.json: id \"{id}\" is not [a-z0-9-]{{1,32}}"));
    }
    if id != folder {
        return Err(format!("set.json: id \"{id}\" is not the folder's name \"{folder}\""));
    }
    let name_de = name(o, "name_de").map_err(|e| format!("set.json: {e}"))?;
    let name_en = name(o, "name_en").map_err(|e| format!("set.json: {e}"))?;
    if o.get("accent").and_then(Value::as_str) != Some("theme") {
        return Err("set.json: \"accent\" must be \"theme\" (the theme's accent)".into());
    }
    let evs = o.get("events").and_then(Value::as_object).ok_or("set.json: \"events\" is missing or no object")?;
    let mut events = BTreeMap::new();
    for (k, v) in evs {
        let e = Event::from_name(k).ok_or_else(|| format!("set.json: unknown event \"{k}\""))?;
        events.insert(e, def(v, e, &format!("set.json: event {k}"))?);
    }
    if events.is_empty() {
        return Err("set.json: no events".into());
    }
    if !events.contains_key(&Event::Boot) {
        return Err("set.json: no \"boot\" event (every set brings its start screen, A-3)".into());
    }
    let mut variants = BTreeMap::new();
    if let Some(vs) = o.get("variants") {
        let vs = vs.as_object().ok_or("set.json: \"variants\" is no object")?;
        for (k, v) in vs {
            let what = format!("variant {k}");
            if !id_ok(k) || Event::from_name(k).is_some() {
                return Err(format!("set.json: {what}: a name [a-z0-9-]{{1,32}} that is no event's"));
            }
            let mut o = v.as_object().ok_or_else(|| format!("set.json: {what}: not an object"))?.clone();
            let of = o.remove("as").and_then(|a| a.as_str().and_then(Event::from_name));
            let of = of.ok_or_else(|| format!("set.json: {what}: \"as\" must name an event"))?;
            if !matches!(of.shape(), Shape::OneShot | Shape::Held) {
                return Err(format!("set.json: {what}: plays as a one-shot event only, not as {}", of.name()));
            }
            variants.insert(k.clone(), Variant { of, def: def(&Value::Object(o), of, &format!("set.json: {what}"))? });
        }
    }
    Ok(Manifest { id: id.to_string(), name_de, name_en, events, variants })
}
