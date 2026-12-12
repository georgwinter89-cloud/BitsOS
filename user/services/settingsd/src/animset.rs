//! AS-3: the setting `desktop.animset`, the animation set the desktop plays (plan/spec/animation-sets.md §4 and
//! §8). settingsd brings the key, with the sets the image ships as its first list. bitscomp, which reads and
//! compiles the set folder, replaces that list with the sets it found usable (`choices`) and names the refused
//! ones with their reason. A value that names no usable set is answered plainly and never replaced by another:
//! a new one is refused with the sets there are; a stored one stays as it is (bitscomp says once why nothing
//! moves, and the page shows the chosen set as missing or broken).

use crate::events::{Level, q};
use crate::json::Json;
use crate::key::KeyDef;
use crate::peer::Peer;
use crate::registry::{Error, Registry, err};
use crate::value::{Type, Value};
use animsetid::{NAME_MOST, REASON_MOST, id_ok, name_ok};

/// The setting and its default (A-1: "Licht und Glas"), as bitscomp and the kernel name them.
pub use animsetid::{DEFAULT, KEY};
/// The sets the image ships, (id, German name), until bitscomp says which are usable: a value stored for one of
/// them reads as a choice before bitscomp has started.
pub const SHIPPED: [(&str, &str); 2] = [("licht", "Licht und Glas"), ("absicht", "Absicht")];

/// A set bitscomp refused, as it named it: the page greys it, a `set` of it is answered with the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub id: String,
    /// Its German name; empty when its manifest could not be read.
    pub name: String,
    /// The first line of why.
    pub reason: String,
}

/// A stored value of the key that is no choice now (its set is gone or broken) stays as it is: it is never
/// dropped for the default at a start (`Registry::coerce`).
pub(crate) fn kept(d: &KeyDef, raw: &Value) -> Option<Value> {
    match raw {
        Value::Text(s) if d.name == KEY && id_ok(s.trim()) => Some(Value::Text(s.trim().to_string())),
        _ => None,
    }
}

fn text(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}

/// `choices`/`choices_de` of a `choices` request: (id, German name) per usable set.
fn usable(j: &Json) -> Result<Vec<(String, String)>, String> {
    let list = |k: &str| match j.get(k) {
        Some(Json::Arr(a)) => a.iter().map(|x| x.as_str().map(str::to_string).ok_or(format!("{k}: want strings"))).collect(),
        _ => Err(format!("{k}: want a list")),
    };
    let (ids, names): (Vec<String>, Vec<String>) = (list("choices")?, list("choices_de")?);
    if ids.len() != names.len() {
        return Err("choices_de: one German name per choice".into());
    }
    for (i, (id, name)) in ids.iter().zip(&names).enumerate() {
        if !id_ok(id) || ids[..i].contains(id) {
            return Err(format!("choices: {id:?} is no set id ([a-z0-9-], 1 to 32) or comes twice"));
        }
        if !name_ok(name) {
            return Err(format!("choices_de: {name:?} is no name (1 to {NAME_MOST} characters, no control characters)"));
        }
    }
    // The name as `name_ok` checked it: what the answers and the page show has no surrounding blanks or line ends.
    Ok(ids.into_iter().zip(names.iter().map(|n| n.trim().to_string())).collect())
}

/// `refused` of a `choices` request.
fn refused(j: &Json) -> Result<Vec<Refused>, String> {
    let items = match j.get("refused") {
        None => return Ok(Vec::new()),
        Some(Json::Arr(a)) => a,
        Some(_) => return Err("refused: want a list".into()),
    };
    items
        .iter()
        .map(|r| {
            let id = r.str("id").filter(|s| id_ok(s)).ok_or("refused: each needs a set id")?;
            // A refused set's manifest may be unreadable: its name may be empty, else it follows the names' rule.
            let name = r.str("name").unwrap_or("");
            let reason = r.str("reason").filter(|s| text(s)).ok_or("refused: each needs its reason")?;
            if !(name.is_empty() || name_ok(name)) || reason.chars().count() > REASON_MOST {
                return Err(format!("refused: {id}: name or reason too long or with control characters"));
            }
            Ok(Refused { id: id.into(), name: name.trim().into(), reason: reason.into() })
        })
        .collect()
}

impl Registry {
    /// `choices`: bitscomp's list of the usable sets (and the refused ones) replaces the key's choices. The stored
    /// value is never touched: a set no longer usable stays chosen until someone chooses another. Only the
    /// session's compositor names the sets (it is the one that read and compiled them), whoever asks.
    pub fn set_choices(&mut self, j: &Json, asker: &Peer) -> Result<Json, Error> {
        let key = j.str("key").unwrap_or("");
        if key != KEY {
            return Err(err("bad_request", format!("{key}: only {KEY} takes its choices from its service")));
        }
        if let Err(why) = self.desktop(asker) {
            self.ev.emit(Level::Warn, "animset.choices_refused", &format!("{} why={}", asker.show(), q(&why)));
            return Err(err("not_owner", format!("{KEY}: Die Liste der Animations-Sets meldet nur die Oberfläche, die den Bildschirm hat.")));
        }
        let sets = usable(j).map_err(|e| err("bad_request", e))?;
        let refused = refused(j).map_err(|e| err("bad_request", e))?;
        let d = self.defs.get_mut(KEY).ok_or_else(|| err("unknown_key", format!("{KEY}: no such setting")))?;
        d.ty = Type::Choice { values: sets.iter().map(|s| s.0.clone()).collect(), de: sets.iter().map(|s| s.1.clone()).collect() };
        let ids: Vec<&str> = sets.iter().map(|s| s.0.as_str()).collect();
        let bad: Vec<String> = refused.iter().map(|r| r.id.clone()).collect();
        self.ev.emit(
            Level::Info,
            "animset.choices",
            &format!("n={} ids={} refused={}", sets.len(), q(&ids.join(",")), q(&bad.join(","))),
        );
        let n = bad.len();
        self.animset_refused = refused;
        Ok(Json::obj().with("ok", true).with("choices", sets.len()).with("refused", n))
    }

    /// A `set` of the key: a usable set, else a plain answer that says why and which sets there are.
    pub(crate) fn animset_check(&self, value: &Json) -> Result<(), Error> {
        let Some(Type::Choice { values, de }) = self.defs.get(KEY).map(|d| &d.ty) else { return Ok(()) };
        let offer = if values.is_empty() {
            "Gerade ist kein Set benutzbar.".to_string()
        } else {
            let each: Vec<String> = values.iter().zip(de).map(|(v, n)| format!("{n} ({v})")).collect();
            format!("Es gibt: {}.", each.join(", "))
        };
        let Some(want) = value.as_str().map(str::trim) else {
            return Err(err("bad_value", format!("{KEY}: Ein Set wählst du mit seinem Namen. {offer}")));
        };
        if values.iter().any(|v| v.eq_ignore_ascii_case(want)) {
            return Ok(());
        }
        let msg = match self.animset_refused.iter().find(|r| r.id.eq_ignore_ascii_case(want)) {
            Some(r) => {
                let name = if r.name.is_empty() { &r.id } else { &r.name };
                format!("Das Set „{name}“ ist kaputt und wird nicht benutzt ({}). {offer}", r.reason)
            }
            None => format!("Ein Set „{want}“ ist nicht installiert. {offer}"),
        };
        Err(err("bad_value", format!("{KEY}: {msg}")))
    }
}
