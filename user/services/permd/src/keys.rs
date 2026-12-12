//! A program's rules as settings keys, and the rule text the kernel gets from them (`policy::text`'s grammar).
//!
//! - `perm.<program>.microphone`, `.camera`, `.screen_capture`: fragen / erlauben / verbieten (`ask`, `allow`,
//!   `deny`), `ask` until Georg says otherwise;
//! - `perm.<program>.rules`: every other rule, one per entry (`;` between them, as settings lists are written):
//!   `deny path rwc /home/user/Privat`, `deny net connect any any 25`, `deny device disk`, ...
//!
//! An answer „immer“ or „nie“ to a question about one of the three classes sets its key; to any other question
//! it adds the rule for exactly that access to `rules`.

use settingsd::json::Json;

/// A question's class with a key of its own.
pub struct Class {
    /// The key word, also the rule's device class.
    pub word: &'static str,
    /// What the program wants, in the question („<Programm> möchte …“).
    pub wants: &'static str,
    /// The key's name in settings.
    pub de: &'static str,
    pub en: &'static str,
}

pub const CLASSES: [Class; 3] = [
    Class { word: "microphone", wants: "auf das Mikrofon zugreifen", de: "Mikrofon", en: "Microphone" },
    Class { word: "camera", wants: "auf die Kamera zugreifen", de: "Kamera", en: "Camera" },
    Class { word: "screen_capture", wants: "den Bildschirm aufnehmen", de: "Bildschirm aufnehmen", en: "Screen capture" },
];

/// The class whose key word is `word`.
pub fn class(word: &str) -> Option<&'static Class> {
    CLASSES.iter().find(|c| c.word == word)
}
pub const RULES: &str = "rules";
/// The longest `rules` value (settingsd's per-key bound).
pub const RULES_MAX: usize = 16 * 1024;
/// The choices of a class key and their German names.
pub const CHOICES: [&str; 3] = ["ask", "allow", "deny"];
const CHOICES_DE: [&str; 3] = ["Fragen", "Erlauben", "Verbieten"];

/// The kernel's set for foreign programs without rules of their own (Georg 01.12.).
pub const DEFAULT: &str = "ask device microphone\nask device camera\nask device screen_capture\n";

/// permd's own key, registered at every connect to settingsd and never removed: it keeps settingsd's owner name
/// `permd` bound to /bin/permd while no program is installed (a name nobody holds goes to the first program that
/// registers under it, and permd could keep no rule any more). It shows the default for foreign programs
/// (`DEFAULT`); its one choice cannot be changed. The `_` keeps it apart from every program's keys (package
/// names start with a letter).
pub const FOREIGN: &str = "perm._foreign";

pub fn foreign_def() -> Json {
    let schema = Json::obj()
        .with("type", "choice")
        .with("choices", Json::Arr(vec![Json::from("ask")]))
        .with("choices_de", Json::Arr(vec![Json::from("Mikrofon, Kamera und Bildschirmaufnahme fragen, alles andere erlauben")]));
    let text = Json::obj().with("de", "Fremde Programme ohne eigene Regeln (Vorgabe)").with("en", "Foreign programs without rules of their own (default)");
    Json::obj().with("key", FOREIGN).with("schema", schema).with("default", "ask").with("text", text)
}

pub fn key(program: &str, word: &str) -> String {
    format!("perm.{program}.{word}")
}

/// The registrations of a program's keys (settingsd `register`).
pub fn defs(program: &str) -> Vec<Json> {
    let text = |de: &str, en: &str| Json::obj().with("de", de).with("en", en);
    let strs = |v: &[&str]| Json::Arr(v.iter().map(|s| Json::from(*s)).collect());
    let mut v: Vec<Json> = CLASSES
        .iter()
        .map(|c| {
            Json::obj()
                .with("key", key(program, c.word))
                .with("schema", Json::obj().with("type", "choice").with("choices", strs(&CHOICES)).with("choices_de", strs(&CHOICES_DE)))
                .with("default", "ask")
                .with("text", text(&format!("{program}: {}", c.de), &format!("{program}: {}", c.en)))
        })
        .collect();
    v.push(
        Json::obj()
            .with("key", key(program, RULES))
            .with("schema", Json::obj().with("type", "text").with("max_bytes", RULES_MAX as i64))
            .with("default", "")
            .with("text", text(&format!("{program}: weitere Regeln (Dateien, Netz, Geräte; mit ; getrennt)"), &format!("{program}: more rules (files, network, devices; separated by ;)"))),
    );
    v
}

/// The rule text of a program from its keys' values (`value(word)`: None while a key is not there: its default).
pub fn set_text(value: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut out = String::new();
    for Class { word: w, .. } in CLASSES {
        let d = value(w).unwrap_or_else(|| String::from("ask"));
        if !CHOICES.contains(&d.as_str()) {
            return Err(format!("{w}: {d:?} is none of {}", CHOICES.join(", ")));
        }
        out.push_str(&format!("{d} device {w}\n"));
    }
    for r in value(RULES).unwrap_or_default().split([';', '\n']).map(str::trim).filter(|r| !r.is_empty()) {
        out.push_str(r);
        out.push('\n');
    }
    Ok(out)
}

/// What an answer „immer“ (`allow`) or „nie“ keeps for the rule `body` (the kernel's rule for exactly that
/// access): Ok((key word, new value)) given the key's value now, or why it cannot be kept.
pub fn kept(body: &str, allow: bool, rules_now: &str) -> Result<(&'static str, String), String> {
    let d = if allow { "allow" } else { "deny" };
    let mut w = body.split(' ');
    if let (Some("device"), Some(word)) = (w.next(), w.next())
        && let Some(c) = class(word)
    {
        return Ok((c.word, String::from(d)));
    }
    // The rule's text must read back as the same rule: no separator, no character the kernel could not show,
    // no space at its ends (reading the rules trims each one: "/a " would come back as the folder "/a").
    if body.contains([';', '\n', '\u{fffd}']) || body != body.trim() {
        return Err(format!("the rule {body:?} cannot be written as a setting"));
    }
    let line = format!("{d} {body}");
    let mut kept: Vec<&str> = rules_now.split(';').map(str::trim).filter(|r| !r.is_empty() && !same_rule(r, body)).collect();
    kept.push(&line);
    let v = kept.join("; ");
    if v.len() > RULES_MAX {
        return Err(format!("the rules would be longer than {RULES_MAX} bytes"));
    }
    Ok((RULES, v))
}

/// A rule line for the same access as `body`, whatever its decision (an answer replaces the older one).
fn same_rule(line: &str, body: &str) -> bool {
    line.split_once(' ').is_some_and(|(d, rest)| CHOICES.contains(&d) && rest == body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program's keys become the kernel's rule text; untouched keys ask as the default does.
    #[test]
    fn keys_to_rule_text() {
        let none = |_: &str| None;
        assert_eq!(set_text(&none).unwrap(), "ask device microphone\nask device camera\nask device screen_capture\n");
        let some = |w: &str| match w {
            "camera" => Some(String::from("deny")),
            "rules" => Some(String::from(" deny path rwc /home/user/Privat ; deny device disk;")),
            _ => None,
        };
        assert_eq!(set_text(&some).unwrap(), "ask device microphone\ndeny device camera\nask device screen_capture\ndeny path rwc /home/user/Privat\ndeny device disk\n");
        assert!(set_text(&|w: &str| (w == "microphone").then(|| String::from("maybe"))).is_err());
        assert_eq!(DEFAULT, set_text(&none).unwrap(), "the default asks as a program's untouched keys do");
    }

    /// „immer“ and „nie“ set the class key or add exactly the access's rule, replacing an older answer.
    #[test]
    fn an_answer_kept() {
        assert_eq!(kept("device microphone /dev/snd/pcmC0D0c", true, ""), Ok(("microphone", String::from("allow"))));
        assert_eq!(kept("device camera video0", false, ""), Ok(("camera", String::from("deny"))));
        assert_eq!(kept("path r /etc/hosts", false, "deny device disk"), Ok(("rules", String::from("deny device disk; deny path r /etc/hosts"))));
        // A later answer for the same access replaces the earlier one.
        assert_eq!(kept("path r /etc/hosts", true, "deny device disk; deny path r /etc/hosts"), Ok(("rules", String::from("deny device disk; allow path r /etc/hosts"))));
        assert!(kept("path r /a;b", true, "").is_err());
        assert!(kept("path r /a\u{fffd}b", true, "").is_err());
        assert!(kept("path r /a ", true, "").is_err(), "a file name ending in a space would come back as another rule");
        assert!(kept("device disk /dev/x", true, &"x".repeat(RULES_MAX)).is_err());
    }

    /// Every key permd registers is one settingsd's registration reads.
    #[test]
    fn every_key_registers_as_settingsd_takes_it() {
        for d in defs("brave") {
            let k = settingsd::key::KeyDef::from_json(&d, "permd");
            assert!(k.is_ok(), "{}: {:?}", d.to_text(), k.err());
        }
        assert_eq!(defs("brave").len(), CLASSES.len() + 1);
        assert!(settingsd::key::KeyDef::from_json(&foreign_def(), "permd").is_ok());
        assert!(settingsd::key::valid_name(FOREIGN) && bitspkg::names::check_name(FOREIGN.trim_start_matches("perm.")).is_err(), "no package can be named as permd's own key");
    }
}
