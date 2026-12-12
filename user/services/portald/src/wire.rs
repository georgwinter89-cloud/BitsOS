//! The line to bitscomp's file dialog (plan/CONTRACTS.md section 8): JSON lines, one request out, one answer in.
//! Paths are byte strings, sent as arrays of numbers, so a name that is no UTF-8 arrives whole.

use serde_json::{Map, Value, json};

/// The longest line either end takes.
pub const MAX_LINE: usize = 1 << 20;
/// The line's version.
pub const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    OpenFile,
    SaveFile,
    SaveFiles,
}

impl Method {
    /// The portal's method name.
    pub fn dbus(self) -> &'static str {
        match self {
            Method::OpenFile => "OpenFile",
            Method::SaveFile => "SaveFile",
            Method::SaveFiles => "SaveFiles",
        }
    }

    /// The name on the line.
    pub fn wire(self) -> &'static str {
        match self {
            Method::OpenFile => "open_file",
            Method::SaveFile => "save_file",
            Method::SaveFiles => "save_files",
        }
    }
}

/// Who asked: the bus's answers for the caller's connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub pid: u32,
    pub uid: u32,
    pub sender: String,
}

/// A filter as the portal has it: a name and its rules (0 glob, 1 MIME type).
pub type Filter = (String, Vec<(u32, String)>);

/// What the dialog answered.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Chosen { uris: Vec<String>, choices: Option<Vec<(String, String)>>, current_filter: Option<Filter> },
    Cancelled,
    /// Ended in another way; the reason for the journal.
    Ended(String),
}

/// The request's line, without its newline.
pub fn request(id: u64, m: Method, caller: &Caller, parent: &str, title: &str, options: Map<String, Value>) -> String {
    json!({
        "v": VERSION,
        "id": id,
        "method": m.wire(),
        "caller": {"pid": caller.pid, "uid": caller.uid, "sender": caller.sender},
        "parent_window": parent,
        "title": title,
        "options": Value::Object(options),
    })
    .to_string()
}

/// A byte string on the line.
pub fn bytes(b: &[u8]) -> Value {
    Value::Array(b.iter().map(|x| json!(x)).collect())
}

pub fn filter_json(f: &Filter) -> Value {
    json!([f.0, f.1.iter().map(|(k, p)| json!([k, p])).collect::<Vec<_>>()])
}

pub fn filter_of(v: &Value) -> Option<Filter> {
    let [name, rules] = v.as_array()?.as_slice() else { return None };
    let rules = rules.as_array()?.iter().map(|r| {
        let [k, p] = r.as_array()?.as_slice() else { return None };
        Some((u32::try_from(k.as_u64()?).ok()?, p.as_str()?.to_string()))
    });
    Some((name.as_str()?.to_string(), rules.collect::<Option<Vec<_>>>()?))
}

/// The dialog's answer line; Err says what is wrong with it.
pub fn answer(line: &str) -> Result<Answer, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("the answer is no JSON: {e}"))?;
    let o = v.as_object().ok_or("the answer is no object")?;
    match o.get("response").and_then(Value::as_u64) {
        Some(0) => {
            let uris = o.get("uris").and_then(Value::as_array).ok_or("an answer 0 without uris")?;
            let uris = uris.iter().map(|u| u.as_str().map(str::to_string)).collect::<Option<Vec<_>>>().ok_or("a uri that is no string")?;
            let choices = match o.get("choices") {
                None => None,
                Some(c) => Some(
                    c.as_array()
                        .and_then(|a| a.iter().map(|p| match p.as_array()?.as_slice() {
                            [k, v] => Some((k.as_str()?.to_string(), v.as_str()?.to_string())),
                            _ => None,
                        }).collect::<Option<Vec<_>>>())
                        .ok_or("choices are no pairs of strings")?,
                ),
            };
            let current_filter = match o.get("current_filter") {
                None => None,
                Some(f) => Some(filter_of(f).ok_or("current_filter is no filter")?),
            };
            Ok(Answer::Chosen { uris, choices, current_filter })
        }
        Some(1) => Ok(Answer::Cancelled),
        Some(2) => Ok(Answer::Ended(o.get("reason").and_then(Value::as_str).unwrap_or("").to_string())),
        _ => Err(format!("no response 0, 1 or 2 in {line:.200}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dialog's three answers are read as the lines say them, and a broken answer line is refused with its fault.
    #[test]
    fn answers_are_read_and_bad_ones_are_named() {
        let a = Answer::Chosen {
            uris: vec!["file:///a%20b".into()],
            choices: Some(vec![("enc".into(), "utf8".into())]),
            current_filter: Some(("Bilder".into(), vec![(0, "*.png".into()), (1, "image/jpeg".into())])),
        };
        let line = r#"{"response":0,"uris":["file:///a%20b"],"choices":[["enc","utf8"]],"current_filter":["Bilder",[[0,"*.png"],[1,"image/jpeg"]]]}"#;
        assert_eq!(answer(line).unwrap(), a);
        let plain = Answer::Chosen { uris: vec!["file:///x".into()], choices: None, current_filter: None };
        assert_eq!(answer(r#"{"response":0,"uris":["file:///x"]}"#).unwrap(), plain, "no choices given, none read");
        assert_eq!(answer(r#"{"response":1}"#).unwrap(), Answer::Cancelled);
        assert_eq!(answer(r#"{"response":2,"reason":"kein Fenster"}"#).unwrap(), Answer::Ended("kein Fenster".into()));
        assert!(answer(r#"{"response":0}"#).unwrap_err().contains("without uris"));
        assert!(answer(r#"{"response":3}"#).is_err());
        assert!(answer("nonsense").is_err());
        assert!(answer(r#"{"response":0,"uris":[],"choices":[["a"]]}"#).is_err());
    }

    /// A path that is no UTF-8 goes on the line byte for byte.
    #[test]
    fn bytes_that_are_no_text_cross_whole() {
        assert_eq!(bytes(&[0x2f, 0xff, 0x00, 0x41]), json!([47, 255, 0, 65]));
    }
}
