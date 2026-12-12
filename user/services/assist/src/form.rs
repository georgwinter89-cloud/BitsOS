//! The form of an answer a program asks for (`assist --once --json-schema FILE`): the part of JSON Schema it may
//! use, the form that goes to the provider, and whether an answer fits. assist checks the fit itself, whatever the
//! provider promises: a program gets exactly one JSON value that fits, or exit code 4.
//!
//! The part is what every provider's structured output takes alike (Anthropic, OpenAI and Gemini each take more,
//! and each a different more): `type` (one of [`TYPES`] or a list of them), `properties`, `required`, `items`,
//! `enum` (of plain values), `description`, and `additionalProperties` only as `false`. Every object is closed: the
//! form sent marks it `additionalProperties: false` (Anthropic and OpenAI's strict mode require that), and the fit
//! check refuses a key the schema does not name.

use crate::json::{self, Json};
use crate::tools::schema;

pub const TYPES: [&str; 7] = ["object", "array", "string", "number", "integer", "boolean", "null"];
const KEYWORDS: [&str; 7] = ["type", "properties", "required", "items", "enum", "description", "additionalProperties"];
/// What the help and a refusal name as known.
pub const KNOWN: &str = "type, properties, required, items, enum, description, additionalProperties (nur false)";

#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    schema: Json,
}

/// Where in the answer a schema node stands, for Georg's sentence: `die Antwort`, `seite`, `kapitel[].name`.
fn place(at: &str) -> String {
    if at.is_empty() { "an der obersten Stelle".into() } else { format!("bei „{at}“") }
}

fn plain(v: &Json) -> bool {
    !matches!(v, Json::Arr(_) | Json::Obj(_))
}

/// One node of the schema, checked and closed. Err: the German sentence what is refused and where.
fn node(n: &Json, at: &str) -> Result<Json, String> {
    let Json::Obj(fields) = n else { return Err(format!("Das Schema ist {} kein Objekt.", place(at))) };
    let mut out = Vec::with_capacity(fields.len() + 1);
    let mut object = false;
    for (k, v) in fields {
        let v = match (k.as_str(), v) {
            (k, _) if !KEYWORDS.contains(&k) => {
                return Err(format!("Das Schema benutzt „{k}“ ({}). assist --once kennt davon nur: {KNOWN}.", place(at)));
            }
            ("type", Json::Str(t)) if TYPES.contains(&t.as_str()) => {
                object = t == "object";
                v.clone()
            }
            ("type", Json::Arr(ts)) if !ts.is_empty() && ts.iter().all(|t| t.as_str().is_some_and(|t| TYPES.contains(&t))) => {
                object = ts.iter().any(|t| t.as_str() == Some("object"));
                v.clone()
            }
            ("type", _) => return Err(format!("„type“ ist {} keiner von {}.", place(at), TYPES.join(", "))),
            ("properties", Json::Obj(props)) => {
                object = true;
                let mut list = Vec::with_capacity(props.len());
                for (name, p) in props {
                    let inner = if at.is_empty() { name.clone() } else { format!("{at}.{name}") };
                    list.push((name.clone(), node(p, &inner)?));
                }
                Json::Obj(list)
            }
            ("required", Json::Arr(names)) => {
                let named = |r: &str| n.get("properties").and_then(|p| p.get(r)).is_some();
                if let Some(bad) = names.iter().find(|r| !r.as_str().is_some_and(named)) {
                    return Err(format!("„required“ nennt {} „{}“, das unter „properties“ fehlt.", place(at), bad.as_str().unwrap_or(&bad.to_text())));
                }
                v.clone()
            }
            ("items", _) => node(v, &format!("{at}[]"))?,
            ("enum", Json::Arr(values)) if !values.is_empty() && values.iter().all(plain) => v.clone(),
            ("enum", _) => return Err(format!("„enum“ ist {} keine Liste einfacher Werte.", place(at))),
            ("description", Json::Str(_)) => v.clone(),
            ("additionalProperties", Json::Bool(false)) => continue,
            (k, _) => return Err(format!("„{k}“ hat {} nicht die Form, die assist --once kennt ({KNOWN}).", place(at))),
        };
        out.push((k.clone(), v));
    }
    if object {
        out.push(("additionalProperties".into(), Json::Bool(false)));
    }
    Ok(Json::Obj(out))
}

impl Form {
    /// The schema of a file's text. Err: one German sentence (not JSON, a keyword this part does not know).
    pub fn parse(text: &str) -> Result<Form, String> {
        let j = json::parse(text.trim()).map_err(|e| format!("Das Schema ist kein JSON ({e})."))?;
        Ok(Form { schema: node(&j, "")? })
    }

    /// The schema as it goes to a provider: every object closed.
    pub fn schema(&self) -> &Json {
        &self.schema
    }

    /// The one JSON value of `answer`, when it fits. Err: what is wrong, in English, for the model's repair turn and
    /// the log (`answer.seite: want integer, got string`).
    pub fn fits(&self, answer: &str) -> Result<Json, String> {
        let mut v = json::parse(answer.trim()).map_err(|e| format!("the answer is not exactly one JSON value ({e})"))?;
        spell(&self.schema, &mut v);
        schema::check_with(&self.schema, &v, &schema::ANSWER)?;
        Ok(v)
    }
}

/// Anthropic's structured outputs do not hold the casing of an `enum` string: the model may answer "Buch" for
/// "buch" with a normal stop (its documentation, "Enum value casing", which advises comparing case-insensitively).
/// A string that is none of its enum's values but equals exactly one of them in all but case takes the schema's
/// own spelling, so the program gets the value it named instead of a repair turn or code 4.
fn spell(schema: &Json, v: &mut Json) {
    match v {
        Json::Str(s) => {
            if let Some(Json::Arr(values)) = schema.get("enum")
                && !values.iter().any(|e| e.as_str() == Some(s.as_str()))
            {
                let lower = s.to_lowercase();
                let mut same = values.iter().filter_map(Json::as_str).filter(|e| e.to_lowercase() == lower);
                if let (Some(one), None) = (same.next(), same.next()) {
                    *s = one.to_string();
                }
            }
        }
        Json::Obj(fields) => {
            if let Some(props) = schema.get("properties") {
                for (k, f) in fields {
                    if let Some(p) = props.get(k) {
                        spell(p, f);
                    }
                }
            }
        }
        Json::Arr(items) => {
            if let Some(item) = schema.get("items") {
                for x in items {
                    spell(item, x);
                }
            }
        }
        _ => {}
    }
}

/// Whether OpenAI may hold the model to `schema` exactly (`strict: true`): its strict mode takes an object at the
/// top and every property of every object in `required`. Otherwise the schema goes along without the promise and the
/// fit check stands alone.
pub fn strict_ready(schema: &Json) -> bool {
    fn all_required(n: &Json) -> bool {
        let named = |r: &str| n.get("required").is_some_and(|req| matches!(req, Json::Arr(l) if l.iter().any(|x| x.as_str() == Some(r))));
        let props_ok = match n.get("properties") {
            Some(Json::Obj(props)) => props.iter().all(|(k, p)| named(k) && all_required(p)),
            _ => true,
        };
        props_ok && n.get("items").is_none_or(all_required)
    }
    schema.str("type") == Some("object") && all_required(schema)
}

/// The words a helper that takes no schema field (HELPER.md version 5 and older) gets after the question.
pub fn in_words(schema: &Json) -> String {
    format!("\n\nAnswer with exactly one JSON value that fits this JSON Schema, with nothing before or after it (no code fence, no words):\n{}", schema.to_text())
}

/// The second question after an answer that did not fit.
pub fn repair(fault: &str) -> String {
    format!("Your answer does not fit the JSON Schema: {fault}. Answer again with exactly one JSON value that fits the schema, and nothing else.")
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOK: &str = r#"{"type":"object","description":"Ein Buch","properties":{"titel":{"type":"string"},"seiten":{"type":"integer"},
        "kapitel":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"seite":{"type":["integer","null"]}},"required":["name","seite"]}},
        "form":{"enum":["buch","heft"]}},"required":["titel","seiten","kapitel","form"]}"#;

    /// Every object of the form sent is closed and the program's own keywords stay; without the closing Anthropic
    /// refuses the request and an answer with a key of its own would pass the check.
    #[test]
    fn the_form_sent_closes_every_object() {
        let f = Form::parse(BOOK).unwrap();
        let s = f.schema();
        assert_eq!(s.get("additionalProperties"), Some(&Json::Bool(false)));
        let line = s.get("properties").and_then(|p| p.get("kapitel")).and_then(|z| z.get("items")).unwrap();
        assert_eq!(line.get("additionalProperties"), Some(&Json::Bool(false)));
        assert_eq!(s.str("description"), Some("Ein Buch"));
        assert!(s.get("properties").and_then(|p| p.get("titel")).unwrap().get("additionalProperties").is_none(), "a string is no object");
        assert!(strict_ready(s));
        assert!(!strict_ready(Form::parse(r#"{"type":"object","properties":{"a":{"type":"string"}}}"#).unwrap().schema()), "an optional property");
        assert!(!strict_ready(Form::parse(r#"{"type":"array","items":{"type":"string"}}"#).unwrap().schema()), "no object at the top");
    }

    /// An answer fits or says where it does not; without the check a wrong type, a missing or an extra key, a value
    /// outside the enum or two values would reach the program. An enum value in another casing comes out in the
    /// schema's spelling (Anthropic does not hold the casing); without that "Buch" would cost a repair turn or code 4,
    /// and a casing that fits two values would be guessed.
    #[test]
    fn an_answer_fits_or_says_where_not() {
        let f = Form::parse(BOOK).unwrap();
        let good = r#" {"titel":"Faust","seiten":464,"kapitel":[{"name":"Nacht","seite":119},{"name":"Studierzimmer","seite":null}],"form":"buch"} "#;
        assert_eq!(f.fits(good).unwrap().get("seiten"), Some(&Json::Int(464)));
        assert_eq!(f.fits(&good.replace("\"buch\"", "\"Buch\"")).unwrap().str("form"), Some("buch"));
        let two = Form::parse(r#"{"type":"array","items":{"enum":["ab","AB","Heft"]}}"#).unwrap();
        assert_eq!(two.fits(r#"["ab","HEFT"]"#).unwrap(), Json::Arr(vec![Json::from("ab"), Json::from("Heft")]));
        assert_eq!(two.fits(r#"["Ab"]"#).unwrap_err(), "answer[0]: not one of the allowed values");
        let fault = |t: &str| f.fits(t).unwrap_err();
        assert_eq!(fault(r#"{"titel":"Faust","seiten":"vierhundert","kapitel":[],"form":"buch"}"#), "seiten: want integer, got string");
        assert_eq!(fault(r#"{"titel":"Faust","seiten":1,"kapitel":[{"name":"x"}],"form":"buch"}"#), "kapitel[0]: seite is missing");
        assert_eq!(fault(r#"{"titel":"Faust","seiten":1,"kapitel":[],"form":"buch","extra":1}"#), "extra: not in the schema");
        assert_eq!(fault(r#"{"titel":"Faust","seiten":1,"kapitel":[],"form":"rolle"}"#), "form: not one of the allowed values");
        assert_eq!(fault(r#"["Faust"]"#), "answer: want object, got array");
        assert!(fault("{} {}").starts_with("the answer is not exactly one JSON value"));
        assert!(fault("```json\n{}\n```").starts_with("the answer is not exactly one JSON value"));
    }

    /// What the part does not hold is refused by name and place before anything is asked; without that a keyword
    /// would go to the provider unchecked and the fit check would not hold the answer to it.
    #[test]
    fn what_the_part_does_not_know_is_refused_by_name_and_place() {
        let refused = |t: &str| Form::parse(t).unwrap_err();
        let e = refused(r#"{"type":"object","properties":{"n":{"type":"integer","minimum":1}}}"#);
        assert!(e.contains("„minimum“") && e.contains("bei „n“") && e.contains(KNOWN), "{e}");
        assert!(refused(r#"{"oneOf":[{"type":"string"}]}"#).contains("„oneOf“ (an der obersten Stelle)"));
        assert!(refused(r##"{"type":"array","items":{"type":"object","properties":{"a":{"$ref":"#/x"}}}}"##).contains("bei „[].a“"));
        assert!(refused(r#"{"type":"text"}"#).contains("„type“"));
        assert!(refused(r#"{"type":"object","properties":{"a":{"type":"string"}},"required":["b"]}"#).contains("„b“"));
        assert!(refused(r#"{"enum":[{"a":1}]}"#).contains("„enum“"));
        assert!(refused(r#"{"type":"object","additionalProperties":true}"#).contains("„additionalProperties“"));
        assert!(refused("true").contains("kein Objekt") && refused("{").contains("kein JSON"));
    }
}
