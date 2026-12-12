//! Who changes which keys at all (`rules.rs`): the AI's settings only the desktop's page „KI“ (RV-4), the system
//! settings only root (A7, C2). For set, reset and undo, tightening as much as loosening, with made-up peers and
//! with two real programs of this user on the daemon's socket. Root's own run and the assistant's process tree
//! need BitsOS: the ktest `cl.settings.rules`.

mod common;
use common::*;
use settingsd::change::Who;
use settingsd::json::{Json, parse};
use settingsd::key::KeyDef;
use settingsd::value::{Type, Value};
use settingsd::peer::{self, Peer};
use settingsd::rules::{desk_only, root_only, rules_key};
use settingsd::server::Shared;
use std::process::Command;
use std::sync::Arc;

/// A value of the key's type that is not its default.
fn other(d: &KeyDef) -> Json {
    match &d.ty {
        Type::Bool => Json::Bool(d.default != Value::Bool(true)),
        Type::Int { min, max, .. } => Json::Int(if d.default.show() == max.to_string() { *min } else { *max }),
        Type::Choice { values, .. } => Json::from(values.iter().find(|v| **v != d.default.show()).unwrap().as_str()),
        Type::LogSpec => Json::from("warn"),
        Type::Color => Json::from("#123abc"),
        Type::Text { .. } if d.name == "ai.providers" || d.name.starts_with("ai.role.") => Json::from("probe"),
        Type::Text { .. } => Json::from("x"),
    }
}

/// A switch `key` as its service registers it.
fn reg(key: &str, owner: &str) -> KeyDef {
    let j = format!(r#"{{"key":"{key}","schema":{{"type":"bool"}},"default":true,"text":{{"de":"A","en":"A"}}}}"#);
    KeyDef::from_json(&parse(&j).unwrap(), owner).unwrap()
}

/// Everybody but the page, for the AI's settings.
fn not_the_page() -> Vec<(Peer, &'static str)> {
    vec![
        (prog("settings"), "the command line of his user"),
        (prog("assist"), "the assistant's service"),
        (Peer::program(1000, "/data/home/1000/.local/bin/claude"), "Claude Code"),
        (Peer { pid: 413, ..compositor() }, "a bitscomp that does not hold the screen"),
        (Peer { exe: None, ..compositor() }, "a program settingsd could not tell"),
        (Peer::program(0, "/bin/settings"), "root at the console"),
        (peer::INSIDE.clone(), "settingsd's MCP tools"),
        (peer::GRANTED.clone(), "the desk with its full access"),
    ]
}

/// Every built-in key of the AI: set, reset and undo come only from the page, in both directions.
#[test]
fn only_the_page_changes_the_ais_settings() {
    let env = Env::new("rules_ai", true);
    let (mut r, ev) = env.open();
    r.set_holder(Arc::new(|| Ok(Some("holder=412\n".to_string()))));
    let defs: Vec<KeyDef> = settingsd::builtin::ai();
    let shared = Shared::new(r);
    let page = compositor();
    for d in &defs {
        assert!(desk_only(&d.name) && !root_only(&d.name), "{}", d.name);
        let v = other(d).to_text();
        let set = format!(r#"{{"op":"set","key":"{}","value":{v},"confirmed":true}}"#, d.name);
        let reset = format!(r#"{{"op":"reset","key":"{}","confirmed":true}}"#, d.name);
        for (p, who) in not_the_page() {
            for line in [&set, &reset] {
                let a = ask(&shared, &p, line);
                assert_eq!(a.str("error"), Some("not_desktop"), "{who} {line}: {}", a.to_text());
                assert!(a.str("message").unwrap().ends_with("Das kannst nur du auf der Seite KI ändern."), "{}", a.to_text());
            }
        }
        let a = ask(&shared, &page, &set);
        assert_eq!((a.get("ok"), a.get("changed")), (Some(&Json::Bool(true)), Some(&Json::Bool(true))), "{}: {}", d.name, a.to_text());
        // Undoing the page's change: nobody else, also when the undo tightens (the default is the strictest).
        for (p, who) in not_the_page() {
            let a = ask(&shared, &p, r#"{"op":"undo","confirmed":true}"#);
            assert_eq!(a.str("error"), Some("not_desktop"), "{who} undo {}: {}", d.name, a.to_text());
        }
        assert_eq!(ask(&shared, &page, r#"{"op":"undo","confirmed":true}"#).get("ok"), Some(&Json::Bool(true)), "{}", d.name);
    }
    let log = ev.lock().unwrap().join("\n");
    assert!(log.contains("change.refused what=set key=ai.local_only pid=0 uid=1000 exe=/bitsos/bin/assist why="), "{log}");
    assert!(log.contains("change.refused what=undo key=ai.level pid=0 uid=0 exe=/bin/settings why="), "{log}");
}

/// Every system setting, as the namespaces name them: only root, and the desk with its full access.
#[test]
fn only_root_changes_the_system_settings() {
    let env = Env::new("rules_root", true);
    for f in ["loglevel", "console_log", "snd_output", "preload", "preload_max_mb"] {
        std::fs::write(env.paths.sys.join(f), "x\n").unwrap();
    }
    let (mut r, _) = env.open();
    r.set_holder(Arc::new(|| Ok(Some("holder=412\n".to_string()))));
    // The access log and the data journal register their keys as root (their services run as root).
    for (key, owner) in [("access.enabled", "bitsaccess"), ("journal.enabled", "bitsjournal")] {
        for p in [prog(owner), Peer::program(1000, "/data/home/1000/dl/game")] {
            assert_eq!(r.register(owner, vec![reg(key, owner)], &p).unwrap_err().code, "not_owner", "{key} as uid 1000");
        }
        r.register(owner, vec![reg(key, owner)], &Peer::program(0, &format!("{BIN}/{owner}"))).unwrap();
    }
    let mut defs = settingsd::builtin::kernel();
    defs.extend(settingsd::builtin::own().into_iter().filter(|d| d.name == "settings.history_keep"));
    defs.extend([reg("access.enabled", "bitsaccess"), reg("journal.enabled", "bitsjournal")]);
    let shared = Shared::new(r);
    let cfg = env.stick_file("CONFIG.TXT");
    let users = [prog("settings"), prog("bitscomp"), compositor(), prog("assist"), peer::INSIDE.clone(), Peer::program(1000, "/data/home/1000/dl/game")];
    for def in &defs {
        let key = &def.name;
        assert!(root_only(key) && !desk_only(key), "{key}");
        let v = other(def).to_text();
        let set = format!(r#"{{"op":"set","key":"{key}","value":{v}}}"#);
        let reset = format!(r#"{{"op":"reset","key":"{key}"}}"#);
        for p in &users {
            for line in [&set, &reset] {
                let a = ask(&shared, p, line);
                assert_eq!(a.str("error"), Some("needs_root"), "{p:?} {line}: {}", a.to_text());
                assert!(a.str("message").unwrap().ends_with("Das ist eine Systemeinstellung; sie ändert nur root."), "{}", a.to_text());
            }
        }
        assert_eq!(env.stick_file("CONFIG.TXT"), cfg, "{key}: a refused change wrote CONFIG.TXT");
        let root = Peer::program(0, "/bin/settings");
        for p in [&root, &peer::GRANTED] {
            let a = ask(&shared, p, &set);
            assert_eq!((a.get("ok"), a.get("changed")), (Some(&Json::Bool(true)), Some(&Json::Bool(true))), "{key} by {p:?}: {}", a.to_text());
            for u in &users {
                assert_eq!(ask(&shared, u, r#"{"op":"undo"}"#).str("error"), Some("needs_root"), "{key}: undo by {u:?}");
            }
            assert_eq!(ask(&shared, p, r#"{"op":"undo"}"#).get("ok"), Some(&Json::Bool(true)), "{key}: undo by {p:?}");
        }
    }
    // The rest stays as open as before: the language, the look.
    for line in [r#"{"op":"set","key":"settings.language","value":"en"}"#, r#"{"op":"set","key":"theme.mode","value":"light"}"#] {
        assert_eq!(ask(&shared, &prog("settings"), line).get("ok"), Some(&Json::Bool(true)), "{line}");
    }
}

/// PM-3: a program's rules (`perm.*`) change only by Georg's own input on the desktop (the session's compositor)
/// or by root (permd keeping an answer, sudo), never by the program they concern or another program of the user;
/// set, reset and undo alike. Only root registers keys there.
#[test]
fn only_the_desktop_or_root_changes_a_programs_rules() {
    let env = Env::new("rules_perm", true);
    let (mut r, _) = env.open();
    r.set_holder(Arc::new(|| Ok(Some("holder=412\n".to_string()))));
    let key = "perm.brave.microphone";
    let j = format!(r#"{{"key":"{key}","schema":{{"type":"choice","choices":["ask","allow","deny"]}},"default":"ask","text":{{"de":"Mikrofon","en":"Microphone"}}}}"#);
    let def = KeyDef::from_json(&parse(&j).unwrap(), "permd").unwrap();
    let permd = format!("{BIN}/permd");
    for p in [Peer::program(1000, &permd), Peer::program(1000, "/data/home/1000/dl/brave")] {
        assert_eq!(r.register("permd", vec![def.clone()], &p).unwrap_err().code, "not_owner", "registered by {p:?}");
    }
    r.register("permd", vec![def], &Peer::program(0, &permd)).unwrap();
    assert!(rules_key(key) && !root_only(key) && !desk_only(key));
    let shared = Shared::new(r);
    let set = format!(r#"{{"op":"set","key":"{key}","value":"allow"}}"#);
    let reset = format!(r#"{{"op":"reset","key":"{key}"}}"#);
    let users = [
        (Peer::program(1000, "/data/home/1000/dl/brave"), "the program the rule is about"),
        (prog("settings"), "the command line of his user"),
        (prog("assist"), "the assistant's service"),
        (Peer { pid: 413, ..compositor() }, "a bitscomp that does not hold the screen"),
        (peer::INSIDE.clone(), "settingsd's MCP tools"),
    ];
    for (p, who) in &users {
        for line in [&set, &reset] {
            let a = ask(&shared, p, line);
            assert_eq!(a.str("error"), Some("desk_or_root"), "{who} {line}: {}", a.to_text());
            assert!(a.str("message").unwrap().ends_with("Die Regeln für Programme änderst nur du selbst in der Oberfläche, oder root."), "{}", a.to_text());
        }
    }
    for p in [compositor(), Peer::program(0, &permd), peer::GRANTED.clone()] {
        let a = ask(&shared, &p, &set);
        assert_eq!((a.get("ok"), a.get("changed")), (Some(&Json::Bool(true)), Some(&Json::Bool(true))), "set by {p:?}: {}", a.to_text());
        for (u, who) in &users {
            assert_eq!(ask(&shared, u, r#"{"op":"undo"}"#).str("error"), Some("desk_or_root"), "undo by {who}");
        }
        assert_eq!(ask(&shared, &p, r#"{"op":"undo"}"#).get("ok"), Some(&Json::Bool(true)), "undo by {p:?}");
    }
}

/// Over the real socket, two real programs of this user: this test binary and the `settings` command.
#[test]
fn over_the_socket_this_users_programs_are_refused() {
    let env = Env::new("rules_socket", true);
    let p = &env.paths;
    let _d = start(&env, &["--no-mcp", "--deadline-ms", "1000"]);
    let me = |line: &str| me(&env, line);
    let cli = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_settings")).arg("--socket").arg(&p.socket).args(args).output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    };
    assert_ne!(my_uid(&env), 0, "these host tests run as a normal user");
    for (key, v, code) in [("ai.level", "\"answer\"", "not_desktop"), ("ai.local_only", "true", "not_desktop"), ("kernel.loglevel", "\"debug\"", "needs_root"), ("access.enabled", "false", "needs_root"), ("settings.history_keep", "10", "needs_root")] {
        let a = me(&format!(r#"{{"op":"set","key":"{key}","value":{v},"confirmed":true}}"#));
        // access.* exists once bitsaccess registered; an unknown key is refused before anyone is asked.
        let want = if key.starts_with("access.") { "unknown_key" } else { code };
        assert_eq!(a.str("error"), Some(want), "{key}: {}", a.to_text());
        if want == code {
            let (status, out) = cli(&["set", key, v.trim_matches('"'), "--confirm"]);
            assert_eq!(status, Some(1), "{key}: {out}");
            assert!(out.contains(code), "{key}: {out}");
        }
    }
    let (status, out) = cli(&["set", "theme.mode", "light"]);
    assert_eq!(status, Some(0), "{out}");
}

/// The uid this test runs as: the owner of the folder it just made.
fn my_uid(env: &Env) -> u32 {
    std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&env.root).unwrap())
}

/// A7 for taking keys away: a record root made admits every user of its program, yet a system setting's keys are
/// removed by root alone, so root's value and its history stay. The AI's keys nobody removes, not even the
/// provider keys' own program.
#[test]
fn only_root_removes_a_system_settings_keys_and_nobody_the_ais() {
    let env = Env::new("rules_unregister", true);
    let (mut r, ev) = env.open();
    let exe = format!("{BIN}/bitsaccess");
    let root = Peer::program(0, "/bin/settings");
    r.register("bitsaccess", vec![reg("access.enabled", "bitsaccess")], &Peer::program(0, &exe)).unwrap();
    r.set("access.enabled", &Json::Bool(false), &Who { source: "test", confirmed: false, asker: Some(&root) }).unwrap();
    for forget in [false, true] {
        let e = r.unregister("bitsaccess", "access", forget, &Peer::program(1000, &exe)).unwrap_err();
        assert_eq!(e.code, "not_owner", "forget={forget}");
        assert!(e.msg.contains("Systemeinstellung"), "{}", e.msg);
    }
    assert_eq!(value(&r, "access.enabled"), Json::Bool(false));
    assert!(matches!(r.history(10, Some("access")).get("entries"), Some(Json::Arr(es)) if es.len() == 1));
    assert!(ev.lock().unwrap().iter().any(|l| l.contains("owner.refused what=unregister key=access.enabled owner=bitsaccess pid=0 uid=1000")));
    r.unregister("bitsaccess", "access", true, &Peer::program(0, &exe)).unwrap();

    r.set("ai.providers", &s("x"), &WHO).unwrap();
    for p in [prog("assist"), Peer::program(0, &format!("{BIN}/assist"))] {
        let e = r.unregister("assist", "ai", true, &p).unwrap_err();
        assert_eq!(e.code, "not_owner", "{p:?}");
    }
    assert_eq!(value(&r, "ai.providers"), s("x"));
    assert!(r.describe("ai.provider.x.address").is_ok());
}

/// The old name `claude.name`, whose stored value moves into the AI's `ai.assistant.name` at every start
/// (migrate.rs): nobody registers it, so no program can leave a value there for that move.
#[test]
fn nobody_brings_a_value_under_the_ais_old_name() {
    let env = Env::new("rules_old_name", true);
    let (mut r, ev) = env.open();
    let before = value(&r, "ai.assistant.name");
    let j = r#"{"key":"claude.name","schema":{"type":"text","max_bytes":200},"default":"","text":{"de":"N","en":"N"}}"#;
    for p in [Peer::program(1000, "/data/home/1000/dl/game"), prog("settings"), Peer::program(0, "/bin/settings")] {
        let e = r.register("game", vec![KeyDef::from_json(&parse(j).unwrap(), "game").unwrap()], &p).unwrap_err();
        assert_eq!(e.code, "not_owner", "{p:?}");
    }
    assert!(ev.lock().unwrap().iter().any(|l| l.contains("owner.refused what=register key=claude.name")));
    drop(r);
    let (r, _) = env.open();
    assert_eq!(value(&r, "ai.assistant.name"), before);
}
