//! AS-3: the setting `desktop.animset` (plan/spec/animation-sets.md §4): a choice of the usable animation sets with
//! their German names, default "Licht und Glas" (A-1); bitscomp replaces the list (`choices`, only the session's
//! compositor); a set that is gone or broken is answered plainly and never silently replaced, also when it was
//! stored before; `theme.motion` stays the one tempo of every set (A-2).

mod common;
use common::*;
use settingsd::animset::{DEFAULT, KEY};
use settingsd::builtin;
use settingsd::json::Json;
use settingsd::peer::{self, Peer};
use settingsd::server::Shared;
use settingsd::value::Type;
use std::sync::Arc;

/// The key's (choices, German names) as `describe` gives them.
fn offered(r: &settingsd::registry::Registry) -> (Vec<String>, Vec<String>) {
    let j = r.describe(KEY).unwrap();
    let schema = j.get("key").and_then(|k| k.get("schema")).cloned().unwrap();
    let list = |k: &str| match schema.get(k) {
        Some(Json::Arr(a)) => a.iter().map(|x| x.as_str().unwrap().to_string()).collect(),
        None => Vec::new(),
        other => panic!("{k}: {other:?}"),
    };
    (list("choices"), list("choices_de"))
}

/// bitscomp's list: licht usable, absicht refused.
const ONLY_LICHT: &str = r#"{"op":"choices","key":"desktop.animset","choices":["licht"],"choices_de":["Licht und Glas"],"refused":[{"id":"absicht","name":"Absicht","reason":"wipe.frag (workspace-switch): 0:12: 'u_nope' : undeclared identifier"}]}"#;

fn shared(env: &Env) -> (Shared, Arc<std::sync::Mutex<Vec<String>>>) {
    let (mut r, ev) = env.open();
    r.set_holder(Arc::new(|| Ok(Some("holder=412\n".to_string()))));
    (Shared::new(r), ev)
}

fn set(sh: &Shared, p: &Peer, v: &str) -> Json {
    ask(sh, p, &format!(r#"{{"op":"set","key":"{KEY}","value":"{v}","source":"test"}}"#))
}

/// A-1, AS-3: red if the key's default is not licht, its first choices differ, or changing it needs root.
#[test]
fn the_key_is_a_choice_of_the_shipped_sets_with_licht_first() {
    let d = builtin::all().into_iter().find(|d| d.name == KEY).expect("settingsd brings the key");
    d.validate().unwrap();
    assert_eq!(d.default.show(), DEFAULT);
    assert_eq!(DEFAULT, "licht", "A-1");
    assert_eq!(d.ty, Type::Choice { values: vec!["licht".into(), "absicht".into()], de: vec!["Licht und Glas".into(), "Absicht".into()] });
    assert_eq!(d.owner, "settingsd", "a built-in key: a value stored before bitscomp starts is read as it is");
    assert!(!settingsd::rules::desk_only(KEY) && !settingsd::rules::root_only(KEY), "a plain preference: the assistant may change it");
    let env = Env::new("animset_key", true);
    let (r, _) = env.open();
    assert_eq!(value(&r, KEY), Json::from("licht"));
    assert_eq!(offered(&r), (vec!["licht".to_string(), "absicht".into()], vec!["Licht und Glas".to_string(), "Absicht".into()]));
}

/// Spec §3 (no fallback): red if a missing or broken set is taken, or refused without naming the usable ones.
#[test]
fn a_set_that_is_gone_or_broken_is_answered_plainly() {
    let env = Env::new("animset_answer", true);
    let (sh, _) = shared(&env);
    let page = compositor();
    let a = set(&sh, &page, "Absicht");
    assert_eq!(a.get("new"), Some(&Json::from("absicht")), "any case reads as the set: {}", a.to_text());
    let a = set(&sh, &prog("assist"), "neon");
    assert_eq!(a.str("error"), Some("bad_value"), "{}", a.to_text());
    assert_eq!(
        a.str("message"),
        Some("desktop.animset: Ein Set „neon“ ist nicht installiert. Es gibt: Licht und Glas (licht), Absicht (absicht).")
    );
    assert_eq!(ask(&sh, &page, ONLY_LICHT).get("ok"), Some(&Json::Bool(true)));
    let a = set(&sh, &page, "absicht");
    assert_eq!(a.str("error"), Some("bad_value"), "{}", a.to_text());
    assert_eq!(
        a.str("message"),
        Some("desktop.animset: Das Set „Absicht“ ist kaputt und wird nicht benutzt (wipe.frag (workspace-switch): 0:12: 'u_nope' : undeclared identifier). Es gibt: Licht und Glas (licht).")
    );
    let a = ask(&sh, &page, &format!(r#"{{"op":"set","key":"{KEY}","value":3}}"#));
    assert_eq!(a.str("message"), Some("desktop.animset: Ein Set wählst du mit seinem Namen. Es gibt: Licht und Glas (licht)."));
    // Nothing usable: every set is answered so.
    let none = r#"{"op":"choices","key":"desktop.animset","choices":[],"choices_de":[]}"#;
    assert_eq!(ask(&sh, &page, none).get("ok"), Some(&Json::Bool(true)));
    let a = set(&sh, &page, "licht");
    assert_eq!(a.str("message"), Some("desktop.animset: Ein Set „licht“ ist nicht installiert. Gerade ist kein Set benutzbar."));
    // A refused answer changed nothing: the set chosen before is still the value.
    assert_eq!(value(&sh.view(), KEY), Json::from("absicht"));
}

/// AS-3: red if a peer other than the screen's compositor changes the list, or a list changes the stored set.
#[test]
fn bitscomps_list_replaces_the_choices_and_keeps_the_stored_set() {
    let env = Env::new("animset_choices", true);
    let (sh, ev) = shared(&env);
    let page = compositor();
    assert_eq!(set(&sh, &page, "absicht").get("ok"), Some(&Json::Bool(true)));
    let file = env.stick_file("settings/desktop.toml");
    assert!(file.contains("absicht"), "{file}");
    let a = ask(&sh, &page, ONLY_LICHT);
    assert_eq!((a.get("choices"), a.get("refused")), (Some(&Json::Int(1)), Some(&Json::Int(1))), "{}", a.to_text());
    assert_eq!(offered(&sh.view()), (vec!["licht".to_string()], vec!["Licht und Glas".to_string()]));
    assert_eq!(value(&sh.view(), KEY), Json::from("absicht"), "the chosen set stays chosen, broken or not");
    assert_eq!(env.stick_file("settings/desktop.toml"), file, "the file is not written");
    let events = ev.lock().unwrap().join("\n");
    assert!(!events.contains("value.dropped") && !events.contains("value.bad"), "{events}");
    assert!(events.contains("animset.choices n=1 ids=licht refused=absicht"), "{events}");
    // Only the compositor that holds the screen names the sets, and each refusal is a journal line naming who asked.
    let others = [
        (prog("settings"), "the command line of his user"),
        (prog("assist"), "the assistant's service"),
        (Peer { pid: 413, ..compositor() }, "a bitscomp that does not hold the screen"),
        (Peer::program(0, "/bin/settings"), "root at the console"),
        (peer::GRANTED.clone(), "the desk with its full access"),
    ];
    let both = r#"{"op":"choices","key":"desktop.animset","choices":["licht","absicht"],"choices_de":["Licht und Glas","Absicht"]}"#;
    for (p, who) in others {
        let a = ask(&sh, &p, both);
        assert_eq!(a.str("error"), Some("not_owner"), "{who}: {}", a.to_text());
    }
    assert_eq!(offered(&sh.view()).0, ["licht"], "nobody else changed the list");
    let refusals = ev.lock().unwrap().iter().filter(|l| l.contains("animset.choices_refused")).count();
    assert_eq!(refusals, 5, "one journal line per refused peer");
    assert_eq!(ask(&sh, &page, both).get("choices"), Some(&Json::Int(2)), "the compositor's list is taken");
    assert_eq!(offered(&sh.view()).0, ["licht", "absicht"]);
    // Only this key, and only well-formed lists.
    let bad = [
        r#"{"op":"choices","key":"theme.mode","choices":["x"],"choices_de":["X"]}"#,
        r#"{"op":"choices","key":"desktop.animset","choices":["licht"],"choices_de":[]}"#,
        r#"{"op":"choices","key":"desktop.animset","choices":["Licht"],"choices_de":["L"]}"#,
        r#"{"op":"choices","key":"desktop.animset","choices":["licht","licht"],"choices_de":["L","L"]}"#,
        r#"{"op":"choices","key":"desktop.animset","choices":["licht"],"choices_de":[" "]}"#,
        r#"{"op":"choices","key":"desktop.animset","choices":["licht"],"choices_de":["L"],"refused":[{"id":"x"}]}"#,
    ];
    for line in bad {
        assert_eq!(ask(&sh, &page, line).str("error"), Some("bad_request"), "{line}");
    }
    // A name with a control character inside is refused, in either list; around it, the name is kept trimmed: the
    // answers and the page never carry a line end or a name past its 64 characters.
    let inner = [
        r#"{"op":"choices","key":"desktop.animset","choices":["licht"],"choices_de":["Li\ncht"]}"#,
        r#"{"op":"choices","key":"desktop.animset","choices":["licht"],"choices_de":["L"],"refused":[{"id":"neon","name":"Ne\non","reason":"x"}]}"#,
    ];
    for line in inner {
        let a = ask(&sh, &page, line);
        assert_eq!(a.str("error"), Some("bad_request"), "{line}");
        assert!(a.str("message").is_some_and(|m| m.contains("control characters")), "refused for its name: {}", a.to_text());
    }
    let wide = format!("{}Licht und Glas\\n{}", " ".repeat(5000), " ".repeat(5000));
    let line = format!(
        r#"{{"op":"choices","key":"desktop.animset","choices":["licht"],"choices_de":["{wide}"],"refused":[{{"id":"neon","name":"\tNeon ","reason":"x"}}]}}"#
    );
    let a = ask(&sh, &page, &line);
    assert_eq!(a.get("ok"), Some(&Json::Bool(true)), "{}", a.to_text());
    assert_eq!(offered(&sh.view()).1, ["Licht und Glas"], "stored trimmed");
    let a = set(&sh, &page, "neon");
    assert_eq!(
        a.str("message"),
        Some("desktop.animset: Das Set „Neon“ ist kaputt und wird nicht benutzt (x). Es gibt: Licht und Glas (licht).")
    );
}

/// Spec §3: red if a stored set no list names yet falls back to the default at start (bitscomp answers later).
#[test]
fn a_stored_set_survives_a_restart_also_when_no_list_names_it() {
    let env = Env::new("animset_stored", true);
    std::fs::create_dir_all(env.paths.stick.join("settings")).unwrap();
    // One set the image ships, in another case, and one it does not ship (a set gone since it was chosen).
    std::fs::write(env.paths.stick.join("settings/desktop.toml"), "desktop.animset = \"Absicht\"\n").unwrap();
    let (r, ev) = env.open();
    assert_eq!(value(&r, KEY), Json::from("absicht"));
    drop(r);
    std::fs::write(env.paths.stick.join("settings/desktop.toml"), "desktop.animset = \"neon-2\"\n").unwrap();
    let (r, ev2) = env.open();
    assert_eq!(value(&r, KEY), Json::from("neon-2"), "kept, not replaced by the default");
    for e in [ev, ev2] {
        let events = e.lock().unwrap().join("\n");
        assert!(!events.contains("value.bad") && !events.contains("value.dropped"), "{events}");
    }
    // Not an id at all is not a set: that one is a bad value as for every key.
    std::fs::write(env.paths.stick.join("settings/desktop.toml"), "desktop.animset = \"Neon 2!\"\n").unwrap();
    let (r, ev) = env.open();
    assert_eq!(value(&r, KEY), Json::from("licht"));
    assert!(ev.lock().unwrap().iter().any(|l| l.contains("value.bad") && l.contains("desktop.animset")));
}

/// A-2: red if theme.motion loses a tempo, its default medium, or its description as every set's tempo.
#[test]
fn motion_stays_the_tempo_of_every_set() {
    let d = builtin::all().into_iter().find(|d| d.name == "theme.motion").unwrap();
    assert_eq!(d.ty, Type::Choice { values: vec!["medium".into(), "calm".into(), "off".into()], de: vec!["Mittel".into(), "Ruhig".into(), "Aus".into()] });
    assert_eq!(d.default.show(), "medium");
    assert!(d.de.starts_with("Tempo für jedes Animations-Set"), "{}", d.de);
    for words in ["wie das Set es zeigt", "halb so schnell, Übergänge kurz", "ohne Bewegung"] {
        assert!(d.de.contains(words), "{words}: {}", d.de);
    }
}

/// settingsd's first list is what the image ships (bitscomp's `animsets/`, user/packaging/manifest.txt): the same
/// ids with the names their set.json gives, the default among them. A list that differed would offer a set no
/// folder has, or show a name the page does not, until bitscomp sends its own.
#[test]
fn the_first_list_is_the_shipped_folders() {
    use settingsd::animset::SHIPPED;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../bitscomp/animsets");
    let mut folders: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    folders.sort();
    let mut ids: Vec<String> = SHIPPED.iter().map(|(id, _)| id.to_string()).collect();
    ids.sort();
    assert_eq!(folders, ids, "the shipped folders and settingsd's first list");
    assert!(SHIPPED.iter().any(|(id, _)| *id == DEFAULT), "{DEFAULT} among {SHIPPED:?}");
    for (id, name) in SHIPPED {
        let text = std::fs::read_to_string(dir.join(id).join("set.json")).unwrap();
        let j = settingsd::json::parse(&text).unwrap_or_else(|e| panic!("{id}/set.json: {e}"));
        assert_eq!(j.str("id"), Some(id), "{id}/set.json");
        assert_eq!(j.str("name_de"), Some(name), "{id}/set.json");
    }
}
