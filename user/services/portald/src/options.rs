//! The options of OpenFile, SaveFile and SaveFiles, checked as xdg-desktop-portal 1.20's file-chooser.c checks
//! them (the same keys per method, types and validators, its error texts), into the line's JSON. Where 1.20 drops
//! an option silently, portald refuses it with InvalidArgument (Georg 25.11.: nothing is dropped silently):
//! - a key the method does not know (1.20 ignores it);
//! - `handle_token` of another type than `s` (1.20's get_token looks it up as "&s" and takes "t" instead);
//! - `current_folder` or `current_file` of another type than `ay` (1.20 looks them up as bytestrings outside its
//!   option table and skips another type);
//! - a byte string with a NUL inside.
//! Beyond 1.20's checks: a `handle_token` that is no valid object path element ([A-Za-z0-9_]+) is refused with
//! InvalidArgument, since the Request's path is made from it.
//! One leniency: a `current_folder` or `current_file` without the trailing NUL is taken whole, where
//! 1.20's g_variant_get_bytestring reads it as empty; dropping the path would be silent too.

use crate::wire::{Filter, Method, bytes, filter_json};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use zbus::{OwnedVariant, Variant};

/// org.freedesktop.portal.Error.InvalidArgument's text.
#[derive(Debug, PartialEq, Eq)]
pub struct Invalid(pub String);

/// The keys each method knows, in 1.20's order, with their D-Bus types (`handle_token` is the Request's).
pub fn known(m: Method) -> &'static [(&'static str, &'static str)] {
    const FILTERS: (&str, &str) = ("filters", "a(sa(us))");
    const CURRENT: (&str, &str) = ("current_filter", "(sa(us))");
    const CHOICES: (&str, &str) = ("choices", "a(ssa(ss)s)");
    match m {
        Method::OpenFile => &[
            ("handle_token", "s"),
            ("accept_label", "s"),
            ("modal", "b"),
            ("multiple", "b"),
            ("directory", "b"),
            FILTERS,
            CURRENT,
            CHOICES,
            ("current_folder", "ay"),
        ],
        Method::SaveFile => &[
            ("handle_token", "s"),
            ("accept_label", "s"),
            ("modal", "b"),
            FILTERS,
            CURRENT,
            ("current_name", "s"),
            CHOICES,
            ("current_folder", "ay"),
            ("current_file", "ay"),
        ],
        Method::SaveFiles => &[
            ("handle_token", "s"),
            ("accept_label", "s"),
            ("modal", "b"),
            ("current_name", "s"),
            ("current_folder", "ay"),
            ("files", "aay"),
            CHOICES,
        ],
    }
}

/// The checked options: the handle token (the Request's path) and the rest for the line.
#[derive(Debug, PartialEq)]
pub struct Checked {
    pub token: Option<String>,
    pub line: Map<String, Value>,
}

fn typed<'a, T>(v: &'a OwnedVariant, key: &str) -> Result<T, Invalid>
where
    T: TryFrom<Variant<'a>>,
    <T as TryFrom<Variant<'a>>>::Error: Into<zbus::Error>,
{
    let v: Variant<'a> = Variant::try_from(v).map_err(|e| Invalid(format!("option '{key}': {e}")))?;
    v.downcast::<T>().map_err(|e| Invalid(format!("option '{key}': {e}")))
}

/// A byte string without the trailing NUL the portal's `ay` carries; one inside is refused.
fn path_bytes(mut b: Vec<u8>, key: &str) -> Result<Vec<u8>, Invalid> {
    if b.last() == Some(&0) {
        b.pop();
    }
    if b.contains(&0) {
        return Err(Invalid(format!("option '{key}' holds a NUL byte inside")));
    }
    Ok(b)
}

/// A valid object path element ([A-Za-z0-9_]+), as the handle's last element must be.
fn path_element(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn check_filter(f: &Filter) -> Result<(), Invalid> {
    if f.0.is_empty() {
        return Err(Invalid("name is empty".into()));
    }
    if f.1.is_empty() {
        return Err(Invalid("no filters".into()));
    }
    for (kind, s) in &f.1 {
        match kind {
            0 if s.is_empty() => return Err(Invalid("invalid glob pattern".into())),
            1 if s.is_empty() => return Err(Invalid("invalid content type".into())),
            0 | 1 => {}
            n => return Err(Invalid(format!("invalid filter type: {n}"))),
        }
    }
    Ok(())
}

type Choice = (String, String, Vec<(String, String)>, String);

fn check_choice(c: &Choice) -> Result<(), Invalid> {
    let (id, label, options, initial) = c;
    if id.is_empty() {
        return Err(Invalid("id is empty".into()));
    }
    if label.is_empty() {
        return Err(Invalid("label is empty".into()));
    }
    if options.is_empty() {
        return match initial.as_str() {
            "" | "true" | "false" => Ok(()),
            o => Err(Invalid(format!("bad current option: {o}"))),
        };
    }
    for (oid, olabel) in options {
        if oid.is_empty() {
            return Err(Invalid("option id is empty".into()));
        }
        if olabel.is_empty() {
            return Err(Invalid("option label is empty".into()));
        }
    }
    if !initial.is_empty() && !options.iter().any(|(oid, _)| oid == initial) {
        return Err(Invalid(format!("bad current option: {initial}")));
    }
    Ok(())
}

/// Checks the options of method `m`; the first fault, in the method's key order, is the answer (as 1.20).
pub fn check(m: Method, given: &HashMap<String, OwnedVariant>) -> Result<Checked, Invalid> {
    let keys = known(m);
    if let Some(k) = given.keys().filter(|k| !keys.iter().any(|(n, _)| n == k)).min() {
        return Err(Invalid(format!("Unknown option '{k}' for {}", m.dbus())));
    }
    let mut out = Checked { token: None, line: Map::new() };
    let mut filters: Option<Vec<Filter>> = None;
    for (key, ty) in keys {
        let Some(v) = given.get(*key) else { continue };
        let got = v.value_signature().to_string();
        if got != *ty {
            return Err(Invalid(format!("Expected type '{ty}' for option '{key}', got '{got}'")));
        }
        let value = match *key {
            "handle_token" => {
                let t: String = typed(v, key)?;
                if !path_element(&t) {
                    return Err(Invalid(format!("handle_token '{t}' is no valid object path element")));
                }
                out.token = Some(t);
                continue;
            }
            "accept_label" | "current_name" => json!(typed::<String>(v, key)?),
            "modal" | "multiple" | "directory" => json!(typed::<bool>(v, key)?),
            "filters" => {
                let fs: Vec<Filter> = typed(v, key)?;
                for f in &fs {
                    check_filter(f).map_err(|Invalid(e)| Invalid(format!("invalid filter: {e}")))?;
                }
                let j = Value::Array(fs.iter().map(filter_json).collect());
                filters = Some(fs);
                j
            }
            "current_filter" => {
                let f: Filter = typed(v, key)?;
                check_filter(&f).map_err(|Invalid(e)| Invalid(format!("invalid filter: {e}")))?;
                if let Some(fs) = filters.as_ref().filter(|fs| !fs.is_empty())
                    && !fs.contains(&f)
                {
                    return Err(Invalid("current_filter, if specified, must be present in filters list if list is nonempty".into()));
                }
                filter_json(&f)
            }
            "choices" => {
                let cs: Vec<Choice> = typed(v, key)?;
                for c in &cs {
                    check_choice(c).map_err(|Invalid(e)| Invalid(format!("invalid choice: {e}")))?;
                }
                Value::Array(cs.iter().map(|(id, label, o, i)| json!([id, label, o.iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>(), i])).collect())
            }
            "current_folder" | "current_file" => bytes(&path_bytes(typed::<Vec<u8>>(v, key)?, key)?),
            "files" => {
                let fs: Vec<Vec<u8>> = typed(v, key)?;
                Value::Array(fs.into_iter().map(|f| path_bytes(f, key).map(|b| bytes(&b))).collect::<Result<_, _>>()?)
            }
            other => unreachable!("{other} is in the method's list and handled above"),
        };
        out.line.insert(key.to_string(), value);
    }
    Ok(out)
}
