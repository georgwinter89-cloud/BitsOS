//! The sentence Georg confirms for a folder more in `context.roots` (A2's side finding, `leash.rs`): it names
//! the folders in it that were private once and are not any more, as the registry's journal remembers them.

mod common;
use common::*;
use settingsd::change::Who;
use settingsd::json::parse;
use settingsd::key::KeyDef;
use settingsd::peer::Peer;
use settingsd::registry::Registry;
use std::sync::Arc;

/// One of ctxd's folder lists with `default`.
fn list(key: &str, default: &str) -> KeyDef {
    let j = format!(r#"{{"key":"{key}","schema":{{"type":"text","max_bytes":4096}},"default":"{default}","text":{{"de":"R","en":"R"}}}}"#);
    KeyDef::from_json(&parse(&j).unwrap(), "ctxd").unwrap()
}

/// ctxd's two lists registered by ctxd, on a machine whose kernel names the screen's holder.
fn with_ctxd(name: &str, private_default: &str) -> (Env, Registry) {
    let env = Env::new(name, true);
    let (mut r, _) = env.open();
    r.set_holder(Arc::new(|| Ok(Some("holder=412\n".to_string()))));
    r.register("ctxd", vec![list("context.roots", ""), list("context.private_roots", private_default)], &prog("ctxd")).unwrap();
    (env, r)
}

/// The refusals of `context.roots = /d` for a program of his user and for the page without his yes.
fn asked(r: &mut Registry) -> Vec<String> {
    let user = prog("settings");
    let page = compositor();
    [&user, &page]
        .into_iter()
        .map(|p: &Peer| {
            let who = Who { source: "test", confirmed: false, asker: Some(p) };
            let e = r.set("context.roots", &s("/d"), &who).unwrap_err();
            assert!(matches!(e.code, "not_confirmer" | "needs_confirm"), "{p:?}: {e:?}");
            e.msg
        })
        .collect()
}

/// A folder taken off the private list while no root lay around it: the sentence for a root around it names it.
#[test]
fn a_root_around_a_folder_that_was_private_names_it() {
    let (_env, mut r) = with_ctxd("leash_once", "");
    let user = Who { source: "test", confirmed: false, asker: Some(&prog("settings")) };
    // A private folder more is anyone's; taken off again while no root lies around it, too.
    r.set("context.private_roots", &s("/d/Privat"), &user).unwrap();
    r.set("context.private_roots", &s(""), &user).unwrap();
    for msg in asked(&mut r) {
        assert!(msg.contains(": /d.") && msg.contains("früher privat") && msg.contains("/d/Privat"), "{msg}");
    }
    assert_eq!(value(&r, "context.roots"), s(""));
}

/// The journal writes a default as no value: the sentence takes the key's default for it.
#[test]
fn a_private_folder_of_the_default_taken_off_is_named_too() {
    let (_env, mut r) = with_ctxd("leash_default", "/d/Privat");
    let user = Who { source: "test", confirmed: false, asker: Some(&prog("settings")) };
    r.set("context.private_roots", &s(""), &user).unwrap();
    for msg in asked(&mut r) {
        assert!(msg.contains("früher privat") && msg.contains("/d/Privat"), "{msg}");
    }
}
