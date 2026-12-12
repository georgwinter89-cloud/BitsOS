//! The settings writer (`settings_write.rs`): its request lines, its answers and the RV-4 check.

use super::*;

/// A settingsd on a socket of its own that answers `history` with `newest` as the one change (none for "") and
/// everything else with ok, and the lines it was sent. Its folder goes when it is dropped.
struct Fake {
    socket: String,
    seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    dir: std::path::PathBuf,
}

impl Drop for Fake {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.dir) {
            eprintln!("{}: {e}", self.dir.display());
        }
    }
}

impl Fake {
    fn sent(&self) -> Vec<String> {
        self.seen.lock().unwrap().iter().filter(|l| !l.contains(r#""op":"history""#)).cloned().collect()
    }
}

fn settingsd(name: &str, newest: &'static str) -> Fake {
    let dir = std::env::temp_dir().join(format!("bitscomp-write-{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.sock");
    let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut line = String::new();
            BufReader::new(&c).read_line(&mut line).unwrap();
            let a = if line.contains(r#""op":"history""#) {
                format!(r#"{{"ok":true,"entries":[{newest}]}}"#)
            } else {
                r#"{"ok":true,"undone":[{"key":"x"}]}"#.to_string()
            };
            s2.lock().unwrap().push(line);
            writeln!(&c, "{a}").unwrap();
        }
    });
    Fake { socket: path.to_string_lossy().into_owned(), seen, dir }
}

/// RV-4: a change of the AI's settings goes to settingsd only from Georg's own hand; settingsd cannot see
/// input, so an injected click must not make this program the writer. An undo that would revert one too.
#[test]
fn the_ais_settings_go_only_by_his_own_hand() {
    let fake = settingsd("hand", r#"{"seq":4,"key":"ai.local_only","old":false,"source":"einstellungen"}"#);
    let (socket, seen) = (&fake.socket, &fake.seen);
    let def = Json::obj(vec![("key", Json::str("ai.x")), ("default", Json::Bool(false))]);
    let ai = [
        Req::set("ai.level", Json::str("answer")),
        Req::Set { key: "ai.local_only".into(), value: Json::Bool(true), confirmed: true },
        Req::Reset { key: "ai.provider.p.address".into(), confirmed: true },
        Req::Secret { key: "ai.provider.p.key".into(), value: Hidden::new("sk-x".into()), whilst: Vec::new() },
        Req::Guarded { key: "ai.providers".into(), value: Json::str(""), whilst: Vec::new() },
        Req::Defs { keys: vec![def] },
        Req::Unregister { prefix: "ai".into() },
        Req::UNDO,
    ];
    for r in &ai {
        let d = one(&socket, 7, r, false);
        assert!(!d.ok && d.text == crate::ki_ask::REAL_INPUT && d.key.as_deref().is_some_and(|k| k.starts_with("ai")), "{r:?}: {d:?}");
    }
    assert!(seen.lock().unwrap().iter().all(|l| l.contains(r#""op":"history""#)), "only the undo's look at the history went out: {:?}", seen.lock().unwrap());
    // By his own hand they go; and what is not the AI's goes as before.
    for r in [&ai[0], &ai[7]] {
        assert!(one(&socket, 7, r, true).ok, "{r:?}");
    }
    assert!(one(&socket, 7, &Req::set("theme.mode", Json::str("light")), false).ok);
    assert_eq!(fake.sent().len(), 3);
    assert!(fake.sent()[1].contains(r#""expect_seq":4"#), "{:?}", fake.sent());
    // The Sofa's pad is no hand on the page „KI“: it is told where, not that its press was not real.
    let d = one(&socket, crate::sofa_settings::SOFA_PID, &Req::UNDO, false);
    assert!(!d.ok && d.text == ONLY_ON_THE_PAGE && d.key.as_deref() == Some("ai.local_only"), "{d:?}");
    assert_eq!(fake.sent().len(), 3);
}

/// RV-4: an undo the history allows names the change it checked (`expect_seq`), so a change settingsd writes
/// meanwhile (a provider's roles, a migration; an AI setting among them) is not undone in its place; with no
/// change in the history, an undo that is not Georg's own goes out not at all.
#[test]
fn an_undo_names_the_change_it_checked() {
    let fake = settingsd("expect", r#"{"seq":9,"key":"theme.mode","old":"dark","source":"einstellungen"}"#);
    assert!(one(&fake.socket, 7, &Req::UNDO, false).ok);
    assert_eq!(fake.sent(), vec![r#"{"op":"undo","n":1,"source":"einstellungen","expect_seq":9}"#.to_string() + "\n"]);
    let empty = settingsd("expect_none", "");
    let d = one(&empty.socket, 7, &Req::UNDO, false);
    assert!(!d.ok && d.text == NOTHING_TO_UNDO, "{d:?}");
    assert!(empty.sent().is_empty(), "{:?}", empty.sent());
}

#[test]
fn requests_are_settingsd_lines() {
    let s = request_line(&Req::set("theme.accent", Json::str("#ffb020")));
    assert_eq!(s, r##"{"op":"set","key":"theme.accent","value":"#ffb020","source":"einstellungen"}"##);
    let b = request_line(&Req::set("theme.layout.statusbar", Json::Bool(false)));
    assert!(b.contains(r#""value":false"#), "{b}");
    assert_eq!(request_line(&Req::UNDO), r#"{"op":"undo","n":1,"source":"einstellungen"}"#);
    let reg = Req::Register { keys: vec![("desktop.absicht.arbeitsraum-1".into(), "Arbeitsraum 1".into())] };
    let j = Json::parse(&request_line(&reg)).unwrap();
    assert_eq!(j.get("op").and_then(Json::as_str), Some("register"));
    assert_eq!(j.get("owner").and_then(Json::as_str), Some("bitscomp"));
    let k = &j.get("keys").and_then(Json::as_array).unwrap()[0];
    assert_eq!(k.get("key").and_then(Json::as_str), Some("desktop.absicht.arbeitsraum-1"));
    assert_eq!(k.get("default").and_then(Json::as_str), Some(""));
    let de = k.get("text").and_then(|t| t.get("de")).and_then(Json::as_str).unwrap();
    assert!(de.contains("„Arbeitsraum 1“"), "{de}");
    let sure = Req::Undo { confirmed: Some(Sure { key: "test.risky".into(), seq: Some(42) }) };
    assert_eq!(request_line(&sure), r#"{"op":"undo","n":1,"source":"einstellungen","confirmed":true,"expect_seq":42}"#);
    let d = answer(1, &sure, &Json::parse(r#"{"ok":false,"error":"changed_meanwhile","message":"x"}"#).unwrap());
    assert!(!d.ok && d.text == MEANWHILE && d.key.as_deref() == Some("test.risky") && d.ask.is_none(), "{d:?}");
}

#[test]
fn a_secret_never_reaches_a_log_line_and_other_values_do() {
    let psk = logged_line(&Req::set("net.wifi.psk", Json::str("geheim")));
    assert!(!psk.contains("geheim") && psk.contains(r#""value":"***""#) && psk.contains("net.wifi.psk"), "{psk}");
    let sure = logged_line(&Req::Set { key: "net.wifi.psk".into(), value: Json::str("geheim"), confirmed: true });
    assert!(!sure.contains("geheim") && sure.contains(r#""confirmed":true"#), "{sure}");
    let ssid = logged_line(&Req::set("net.wifi.ssid", Json::str("Flur")));
    assert!(ssid.contains(r#""value":"Flur""#), "{ssid}");
    // The request settingsd gets carries the value itself.
    assert!(request_line(&Req::set("net.wifi.psk", Json::str("geheim"))).contains("geheim"));
}

#[test]
fn the_newest_undoable_change_is_found_in_the_history() {
    let j = Json::parse(
        r##"{"ok":true,"entries":[
          {"seq":5,"key":"theme.mode","op":"undo","source":"einstellungen","undone":false},
          {"seq":4,"key":"theme.mode","op":"set","source":"socket","undone":true},
          {"seq":3,"key":"theme.accent","op":"set","source":"claude","undone":false},
          {"seq":2,"key":"theme.scale","op":"set","source":"einstellungen","undone":false}]}"##,
    )
    .unwrap();
    let (e, more) = undoable_in(&j, 4).unwrap();
    assert_eq!(e, Some(Entry { key: "theme.accent".into(), source: "claude".into(), old: Json::Null, seq: Some(3) }));
    assert!(more);
    let j = Json::parse(r#"{"ok":true,"entries":[{"seq":1,"key":"a","op":"undo","source":"x"}]}"#).unwrap();
    assert_eq!(undoable_in(&j, 32).unwrap(), (None, false));
    assert!(undoable_in(&Json::Null, 32).is_err());
    assert!(foreign("claude").contains("„claude“") && foreign("socket").contains("anderen Programm"));
}

#[test]
fn answers_become_german_lines() {
    let set = Req::set("theme.accent", Json::str("x"));
    let j = Json::parse(r#"{"ok":false,"error":"bad_value","message":"theme.accent: want #rrggbb"}"#).unwrap();
    let d = answer(7, &set, &j);
    assert!(!d.ok && d.text.starts_with("Abgelehnt: ") && d.key.as_deref() == Some("theme.accent"), "{d:?}");
    let j = Json::parse(r#"{"ok":false,"error":"not_undoable","message":""}"#).unwrap();
    assert_eq!(answer(7, &Req::UNDO, &j).text, "Nichts mehr rückgängig zu machen.");
    let j = Json::parse(r##"{"ok":true,"undone":[{"key":"theme.accent","value":"#00e5ff"}]}"##).unwrap();
    let d = answer(7, &Req::UNDO, &j);
    assert!(d.ok && d.key.as_deref() == Some("theme.accent"), "{d:?}");
    assert!(!answer(7, &Req::UNDO, &Json::Null).ok);
    // The rules of settingsd (rules.rs): the page's own words, never a console command to try.
    let j = Json::parse(r#"{"ok":false,"error":"not_desktop","message":"x: y"}"#).unwrap();
    let d = answer(7, &Req::set("kernel.loglevel", Json::str("debug")), &j);
    assert!(!d.ok && d.text == NOT_THE_SCREENS && d.ask.is_none(), "{d:?}");
    // STB: a system setting: the same request goes to the page's sudo dialog (`root`), not to a confirmation.
    let j = Json::parse(r#"{"ok":false,"error":"needs_root","message":"x: y"}"#).unwrap();
    let r = Req::set("kernel.loglevel", Json::str("debug"));
    let d = answer(7, &r, &j);
    assert!(!d.ok && d.text == NEEDS_ROOT && d.ask.as_ref().is_some_and(|a| a.root && a.req == r && a.key == "kernel.loglevel"), "{d:?}");
    let d = answer(7, &Req::UNDO, &j);
    assert!(d.ask.is_none(), "an undo the history did not name is not sent again: {d:?}");
}

#[test]
fn only_a_confirmed_request_carries_confirmed_and_needs_confirm_asks_once() {
    let plain = Req::set("test.risky", Json::Num(3.0));
    assert!(!request_line(&plain).contains("confirmed"));
    let sure = Req::Set { key: "test.risky".into(), value: Json::Num(3.0), confirmed: true };
    assert!(request_line(&sure).ends_with(r#","confirmed":true}"#), "{}", request_line(&sure));
    let undo = Req::Undo { confirmed: Some(Sure { key: "test.risky".into(), seq: Some(9) }) };
    assert_eq!(request_line(&undo), r#"{"op":"undo","n":1,"source":"einstellungen","confirmed":true,"expect_seq":9}"#);
    let j = Json::parse(r#"{"ok":false,"error":"needs_confirm","message":"test.risky: ask Georg first"}"#).unwrap();
    let d = answer(7, &plain, &j);
    assert_eq!(d.ask, Some(Ask { req: sure.clone(), key: "test.risky".into(), to: Json::Num(3.0), root: false }), "{d:?}");
    // A confirmed request refused again is not asked again (no loop of dialogs).
    assert_eq!(answer(7, &sure, &j).ask, None);
    assert!(answer(7, &Req::UNDO, &j).ask.is_some() && answer(7, &undo, &j).ask.is_none());
    // WY-SET fixer: a reset the leash refuses is asked too (to the default), a confirmed one is not.
    let reset = Req::Reset { key: "ai.helper.write.allow".into(), confirmed: false };
    let sure_reset = Req::Reset { key: "ai.helper.write.allow".into(), confirmed: true };
    assert_eq!(answer(7, &reset, &j).ask, Some(Ask { req: sure_reset.clone(), key: "ai.helper.write.allow".into(), to: Json::Null, root: false }));
    assert_eq!(answer(7, &sure_reset, &j).ask, None);
    assert!(request_line(&sure_reset).ends_with(r#","confirmed":true}"#));
    let other = Json::parse(r#"{"ok":false,"error":"bad_value","message":"x"}"#).unwrap();
    assert_eq!(answer(7, &plain, &other).ask, None);
    let h = Json::parse(r#"{"ok":true,"entries":[{"key":"test.risky","op":"set","source":"einstellungen","old":1}]}"#).unwrap();
    assert_eq!(undoable_in(&h, 32).unwrap().0.map(|e| e.old), Some(Json::Num(1.0)));
}

#[test]
fn a_confirmed_undo_that_undid_another_change_says_so() {
    let sure = Req::Undo { confirmed: Some(Sure { key: "test.risky".into(), seq: Some(9) }) };
    let j = Json::parse(r#"{"ok":true,"undone":[{"key":"test.risky","value":1}]}"#).unwrap();
    assert_eq!(answer(7, &sure, &j).text, "Rückgängig gemacht");
    let j = Json::parse(r#"{"ok":true,"undone":[{"key":"theme.mode","value":"dark"}]}"#).unwrap();
    let d = answer(7, &sure, &j);
    assert!(d.ok && d.text.starts_with("Achtung: inzwischen geändert") && d.key.as_deref() == Some("theme.mode"), "{d:?}");
}

#[test]
fn a_confirmed_undo_is_sent_only_for_the_change_it_was_confirmed_for() {
    let e = |key: &str, seq, source: &str| Entry { key: key.into(), source: source.into(), old: Json::Null, seq };
    let c = Sure { key: "test.risky".into(), seq: Some(9) };
    assert_eq!(undo_refused(7, Some(&c), Some(&e("test.risky", Some(9), SOURCE))), None);
    assert_eq!(undo_refused(7, None, Some(&e("theme.mode", Some(2), SOURCE))), None);
    assert_eq!(undo_refused(7, None, None), None, "settingsd says nothing_to_undo itself");
    // Another change of the same key, another key, an empty history: not sent.
    for newest in [Some(e("test.risky", Some(10), SOURCE)), Some(e("theme.mode", Some(9), SOURCE)), None] {
        let d = undo_refused(7, Some(&c), newest.as_ref()).expect("sent although it was not confirmed for it");
        assert!(!d.ok && d.text == MEANWHILE, "{d:?}");
    }
    let d = undo_refused(7, Some(&c), Some(&e("test.risky", Some(9), "claude"))).unwrap();
    assert!(d.text.contains("„claude“"), "{d:?}");
}
