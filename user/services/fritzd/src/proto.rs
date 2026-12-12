//! The socket's protocol (plan/spec/tv-block.md 4.1, built against by bitscomp at the same time): one JSON object
//! per line each way. Requests `watch`, `block`, `free {until}`, `devices`, `probe`, `trust`, `looking`; every answer
//! `{"ok":true,...}` or `{"ok":false,"error":"<plain German>"}`; `watch` answers with a state line at once and
//! one on every change and after every change of fritzd's settings (run.rs says why).

use crate::xml::Host;
use mcpreg::Json;

/// One line of a peer: a watch, answered over the connection itself, or a request the loop answers once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Watch,
    Req(Request),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Block,
    /// Free until the Unix second, or until further notice.
    Free(Option<i64>),
    Devices,
    Probe,
    Trust,
    /// The bar's list is open: poll the box every `POLL_FAST` for a short while (core.rs `looking`).
    Looking,
}

/// The request of one line, or the error answer's text.
pub fn parse(line: &str) -> Result<Line, String> {
    let j = Json::parse(line.trim()).map_err(|_| "Die Anfrage ist kein JSON".to_string())?;
    let req = match j.get("op").and_then(Json::as_str) {
        Some("watch") => return Ok(Line::Watch),
        Some("block") => Ok(Request::Block),
        Some("free") => match j.get("until") {
            Some(Json::Null) => Ok(Request::Free(None)),
            Some(u) => {
                u.as_i64().map(|t| Request::Free(Some(t))).ok_or_else(|| "„until“ ist keine Zeit in Sekunden".into())
            }
            None => Err("„free“ braucht „until“ (eine Zeit oder null)".into()),
        },
        Some("devices") => Ok(Request::Devices),
        Some("probe") => Ok(Request::Probe),
        Some("trust") => Ok(Request::Trust),
        Some("looking") => Ok(Request::Looking),
        Some(op) => Err(format!("Unbekannte Anfrage „{op}“")),
        None => Err("Die Anfrage nennt kein „op“".into()),
    };
    req.map(Line::Req)
}

/// The TV as the state line names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tv {
    pub name: String,
    pub mac: String,
    pub ip: Option<String>,
    pub online: bool,
}

/// What the bar shows: `blocked` None while not known yet; `until` None with `blocked` false is free until further
/// notice; `error` the grey state's text (the last confirmed state stays beside it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub set_up: bool,
    pub tv: Option<Tv>,
    pub blocked: Option<bool>,
    pub until: Option<i64>,
    pub error: Option<String>,
}

fn opt_str(s: &Option<String>) -> Json {
    s.as_ref().map_or(Json::Null, |v| Json::str(v))
}

fn host(name: &str, mac: &str, ip: &Option<String>, online: bool) -> Json {
    Json::obj(vec![
        ("name", Json::str(name)),
        ("mac", Json::str(mac)),
        ("ip", opt_str(ip)),
        ("online", Json::Bool(online)),
    ])
}

impl State {
    pub fn json(&self) -> Json {
        Json::obj(vec![
            ("set_up", Json::Bool(self.set_up)),
            ("tv", self.tv.as_ref().map_or(Json::Null, |t| host(&t.name, &t.mac, &t.ip, t.online))),
            ("blocked", self.blocked.map_or(Json::Null, Json::Bool)),
            ("until", self.until.map_or(Json::Null, |u| Json::Num(u as f64))),
            ("error", opt_str(&self.error)),
        ])
    }

    /// The watch's line: `{"state":{...}}`.
    pub fn line(&self) -> String {
        Json::obj(vec![("state", self.json())]).to_string()
    }
}

pub fn error(text: &str) -> String {
    Json::obj(vec![("ok", Json::Bool(false)), ("error", Json::str(text))]).to_string()
}

/// `{"ok":true}` with the fields.
pub fn ok(fields: Vec<(&str, Json)>) -> String {
    let mut all = vec![("ok", Json::Bool(true))];
    all.extend(fields);
    Json::obj(all).to_string()
}

pub fn devices(list: &[Host]) -> String {
    ok(vec![("devices", Json::Arr(list.iter().map(|h| host(&h.name, &h.mac, &h.ip, h.online)).collect()))])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every op of section 4.1 reads; `free` needs `until` as a number or null; anything else is an error
    /// answer in German, never a guess.
    #[test]
    fn the_requests_of_the_protocol() {
        assert_eq!(parse(r#"{"op":"watch"}"#), Ok(Line::Watch));
        assert_eq!(parse(r#"{"op":"block"}"#), Ok(Line::Req(Request::Block)));
        assert_eq!(parse(r#"{"op":"free","until":1800000000}"#), Ok(Line::Req(Request::Free(Some(1_800_000_000)))));
        assert_eq!(parse(r#"{"op":"free","until":null}"#), Ok(Line::Req(Request::Free(None))));
        assert_eq!(parse(r#"{"op":"devices"}"#), Ok(Line::Req(Request::Devices)));
        assert_eq!(parse(r#"{"op":"probe"}"#), Ok(Line::Req(Request::Probe)));
        assert_eq!(parse(r#"{"op":"trust"}"#), Ok(Line::Req(Request::Trust)));
        assert_eq!(parse(r#"{"op":"looking"}"#), Ok(Line::Req(Request::Looking)));
        assert!(parse(r#"{"op":"free"}"#).unwrap_err().contains("until"));
        assert!(parse(r#"{"op":"free","until":"bald"}"#).is_err());
        assert!(parse(r#"{"op":"reboot"}"#).unwrap_err().contains("reboot"));
        assert!(parse("kein json").is_err());
    }

    /// The state line has exactly the fields of section 4.1, with null where nothing is known.
    #[test]
    fn the_state_line() {
        assert_eq!(
            State::default().line(),
            r#"{"state":{"set_up":false,"tv":null,"blocked":null,"until":null,"error":null}}"#
        );
        let s = State {
            set_up: true,
            tv: Some(Tv {
                name: "Fernseher".into(),
                mac: "AA:BB:CC:00:11:22".into(),
                ip: Some("192.168.100.30".into()),
                online: true,
            }),
            blocked: Some(false),
            until: Some(1_800_000_000),
            error: Some("x".into()),
        };
        assert_eq!(
            s.line(),
            r#"{"state":{"set_up":true,"tv":{"name":"Fernseher","mac":"AA:BB:CC:00:11:22","ip":"192.168.100.30","online":true},"blocked":false,"until":1800000000,"error":"x"}}"#
        );
        assert_eq!(error("nein"), r#"{"ok":false,"error":"nein"}"#);
    }
}
