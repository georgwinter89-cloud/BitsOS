//! Wave 62 (PB): what a program asked portald for, as bitscomp's file dialog takes it (plan/CONTRACTS.md section 8),
//! and the answer line back. portald checked every option already; a line that does not read is refused whole.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    OpenFile,
    SaveFile,
    SaveFiles,
}

/// A filter: its name and rules (kind 0 a glob, 1 a MIME type).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    pub rules: Vec<(u32, String)>,
}

/// A box of choices (no options: a check box with "true"/"false").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub initial: String,
}

/// The options as the program gave them, the portal's defaults where it gave none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opts {
    pub accept_label: Option<String>,
    pub modal: bool,
    pub multiple: bool,
    pub directory: bool,
    pub filters: Vec<Filter>,
    pub current_filter: Option<Filter>,
    pub choices: Vec<Choice>,
    pub current_name: Option<String>,
    pub current_folder: Option<PathBuf>,
    pub current_file: Option<PathBuf>,
    /// SaveFiles: the names to save, as bytes.
    pub files: Vec<OsString>,
}

/// One request off the line, before bitscomp found its window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub pid: u32,
    pub parent: String,
    pub title: String,
    pub opts: Opts,
}

/// The dialog's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The chosen files (SaveFiles: one per name, in order), the choices' values, the filter in use.
    Chosen { paths: Vec<PathBuf>, choices: Vec<(String, String)>, filter: Option<Filter> },
    Cancelled,
    /// Ended in another way; one German line for the journal.
    Failed(String),
}

fn s(v: &Value, what: &str) -> Result<String, String> {
    v.as_str().map(str::to_string).ok_or_else(|| format!("{what} is no text"))
}

fn bytes(v: &Value, what: &str) -> Result<Vec<u8>, String> {
    v.as_array()
        .and_then(|a| a.iter().map(|x| x.as_u64().and_then(|n| u8::try_from(n).ok())).collect::<Option<Vec<u8>>>())
        .ok_or_else(|| format!("{what} is no byte string"))
}

fn pairs(v: &Value, what: &str) -> Result<Vec<(String, String)>, String> {
    let a = v.as_array().ok_or_else(|| format!("{what} is no list"))?;
    a.iter()
        .map(|p| match p.as_array().map(Vec::as_slice) {
            Some([a, b]) => Ok((s(a, what)?, s(b, what)?)),
            _ => Err(format!("{what} holds no pair")),
        })
        .collect()
}

fn filter(v: &Value) -> Result<Filter, String> {
    let Some([name, rules]) = v.as_array().map(Vec::as_slice) else { return Err("a filter is no pair".into()) };
    let rules = rules.as_array().ok_or("a filter's rules are no list")?;
    let rules = rules
        .iter()
        .map(|r| match r.as_array().map(Vec::as_slice) {
            Some([k, p]) => Ok((k.as_u64().and_then(|k| u32::try_from(k).ok()).ok_or("a rule's kind is no number")?, s(p, "a rule")?)),
            _ => Err("a rule is no pair".to_string()),
        })
        .collect::<Result<_, _>>()?;
    Ok(Filter { name: s(name, "a filter's name")?, rules })
}

fn choice(v: &Value) -> Result<Choice, String> {
    let Some([id, label, options, initial]) = v.as_array().map(Vec::as_slice) else { return Err("a choice is no quadruple".into()) };
    Ok(Choice { id: s(id, "a choice's id")?, label: s(label, "a choice's label")?, options: pairs(options, "a choice's options")?, initial: s(initial, "a choice's initial")? })
}

fn path(v: &Value, what: &str) -> Result<PathBuf, String> {
    Ok(PathBuf::from(OsString::from_vec(bytes(v, what)?)))
}

fn opts(o: &Map<String, Value>) -> Result<Opts, String> {
    let flag = |k: &str| o.get(k).map_or(Ok(None), |v| v.as_bool().map(Some).ok_or_else(|| format!("{k} is no bool")));
    let text = |k: &str| o.get(k).map(|v| s(v, k)).transpose();
    let list = |k: &str| o.get(k).map_or(Ok(&[][..]), |v| v.as_array().map(Vec::as_slice).ok_or_else(|| format!("{k} is no list")));
    Ok(Opts {
        accept_label: text("accept_label")?,
        modal: flag("modal")?.unwrap_or(true),
        multiple: flag("multiple")?.unwrap_or(false),
        directory: flag("directory")?.unwrap_or(false),
        filters: list("filters")?.iter().map(filter).collect::<Result<_, _>>()?,
        current_filter: o.get("current_filter").map(filter).transpose()?,
        choices: list("choices")?.iter().map(choice).collect::<Result<_, _>>()?,
        current_name: text("current_name")?,
        current_folder: o.get("current_folder").map(|v| path(v, "current_folder")).transpose()?,
        current_file: o.get("current_file").map(|v| path(v, "current_file")).transpose()?,
        files: list("files")?.iter().map(|v| bytes(v, "files").map(OsString::from_vec)).collect::<Result<_, _>>()?,
    })
}

/// A request line; Err says what is wrong with it.
pub fn parse(line: &str) -> Result<Request, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("no JSON: {e}"))?;
    if v["v"] != json!(1) {
        return Err(format!("line version {} (this bitscomp reads 1)", v["v"]));
    }
    let method = match v["method"].as_str() {
        Some("open_file") => Method::OpenFile,
        Some("save_file") => Method::SaveFile,
        Some("save_files") => Method::SaveFiles,
        other => return Err(format!("no method {other:?}")),
    };
    let o = v["options"].as_object().ok_or("options are no object")?;
    Ok(Request {
        method,
        pid: v["caller"]["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).ok_or("no caller pid")?,
        parent: s(&v["parent_window"], "parent_window")?,
        title: s(&v["title"], "title")?,
        opts: opts(o)?,
    })
}

fn filter_json(f: &Filter) -> Value {
    json!([f.name, f.rules.iter().map(|(k, p)| json!([k, p])).collect::<Vec<_>>()])
}

/// The answer as its line (without the newline); the paths become `file://` URIs (files_clip::uri).
pub fn answer_line(a: &Answer) -> String {
    match a {
        Answer::Chosen { paths, choices, filter } => {
            let mut o = Map::new();
            o.insert("response".into(), json!(0));
            o.insert("uris".into(), json!(paths.iter().map(|p| crate::files_clip::uri(p)).collect::<Vec<_>>()));
            // None asked, none answered: 1.20 gives `choices` only when the dialog has some.
            if !choices.is_empty() {
                o.insert("choices".into(), json!(choices.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()));
            }
            if let Some(f) = filter {
                o.insert("current_filter".into(), filter_json(f));
            }
            Value::Object(o).to_string()
        }
        Answer::Cancelled => json!({"response": 1}).to_string(),
        Answer::Failed(why) => json!({"response": 2, "reason": why}).to_string(),
    }
}

/// `x11:<hex>` (with or without 0x) as an XID.
pub fn x11_id(parent: &str) -> Option<u32> {
    let h = parent.strip_prefix("x11:")?;
    u32::from_str_radix(h.strip_prefix("0x").unwrap_or(h), 16).ok()
}

/// Which of the windows (their programs' pids) the caller's dialog belongs to: one of the caller itself, else one
/// of its process group, else one of its nearest ancestor that has a window. `group` gives a pid's process group,
/// `parent` its parent. Several of one kind: the first (the caller's own order, the shown room first).
pub fn pick(caller: u32, pids: &[u32], group: impl Fn(u32) -> u32, parent: impl Fn(u32) -> Option<u32>) -> Option<usize> {
    if let Some(i) = pids.iter().position(|p| *p == caller) {
        return Some(i);
    }
    let g = group(caller);
    if let Some(i) = pids.iter().position(|p| *p != 0 && group(*p) == g) {
        return Some(i);
    }
    let mut at = caller;
    // A chain longer than this is a loop of a /proc that changed under the walk.
    for _ in 0..64 {
        at = parent(at).filter(|p| *p > 1)?;
        if let Some(i) = pids.iter().position(|p| *p == at) {
            return Some(i);
        }
    }
    None
}
