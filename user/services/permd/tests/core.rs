//! permd's state against settingsd's real rules (in this process, asked as root's /bin/permd as on BitsOS) and a
//! kernel that records what it is told: every installed program's keys and rules, a key change reaching the
//! kernel, „immer“ and „nie“ kept as settings (and undone by settingsd's undo), removal taking keys and rules
//! along, the control socket's requests, and the MCP tool's text.

use permd::core::{Permd, Settingsd};
use permd::kernel::Kernel;
use permd::programs::Programs;
use settingsd::json::{Json, parse};
use settingsd::peer::Peer;
use settingsd::proto::{self, Reply};
use settingsd::registry::Registry;
use settingsd::server::Shared;
use settingsd::store::Paths;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Told {
    rules: BTreeMap<u64, String>,
    default: Option<String>,
    answers: Vec<(u64, bool)>,
}

#[derive(Clone, Default)]
struct FakeKernel(Arc<Mutex<Told>>);

impl Kernel for FakeKernel {
    fn set_rules(&self, id: u64, text: &str) -> Result<(), String> {
        if text.contains("webcam") {
            return Err(String::from("\"deny device webcam\": unknown device class"));
        }
        self.0.lock().unwrap().rules.insert(id, text.to_string());
        Ok(())
    }
    fn forget(&self, id: u64) -> Result<(), String> {
        self.0.lock().unwrap().rules.remove(&id);
        Ok(())
    }
    fn set_default(&self, text: &str) -> Result<(), String> {
        self.0.lock().unwrap().default = Some(text.to_string());
        Ok(())
    }
    fn answer(&self, id: u64, allow: bool) -> Result<(), String> {
        self.0.lock().unwrap().answers.push((id, allow));
        Ok(())
    }
    fn show(&self, what: &str) -> Result<String, String> {
        let t = self.0.lock().unwrap();
        if what == "programs" {
            return Ok(t.rules.keys().map(|k| k.to_string()).collect::<Vec<_>>().join(" "));
        }
        Ok(match what.strip_prefix("show ") {
            Some("default") => t.default.clone().unwrap_or_default(),
            Some(id) => t.rules.get(&id.parse().unwrap()).cloned().unwrap_or_default(),
            None => String::new(),
        })
    }
}

/// settingsd in this process, asked as `peer`.
struct InProc {
    shared: Arc<Shared>,
    peer: Peer,
}

impl Settingsd for InProc {
    fn request(&self, req: &Json) -> Result<bitspkg::settings::Answer, String> {
        match proto::handle(&self.shared, &self.peer, &req.to_text()) {
            Reply::Line(l) => {
                let j = parse(&l)?;
                if j.get("ok").and_then(Json::as_bool) == Some(true) {
                    Ok(Ok(j))
                } else {
                    Ok(Err((j.str("error").unwrap_or("?").to_string(), j.str("message").unwrap_or("").to_string())))
                }
            }
            Reply::Watch(_) => Err(String::from("no watch here")),
        }
    }
}

fn tree(name: &str) -> PathBuf {
    let base = std::env::var_os("CARGO_TARGET_TMPDIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let root = base.join(format!("permd-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for d in ["stick", "fb", "sys", "apps/brave/1", "apps/gimp/1"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::fs::write(root.join("apps/brave/id"), "142\n").unwrap();
    std::fs::write(root.join("apps/gimp/id"), "143\n").unwrap();
    root
}

fn permd(root: &Path, peer: Peer) -> (Permd, FakeKernel, Arc<Shared>) {
    let paths = Paths { stick: root.join("stick"), fallback: root.join("fb"), sys: root.join("sys"), socket: root.join("s.sock") };
    let mut reg = Registry::open(paths, settingsd::events::Events::capture("settingsd").0, Duration::from_secs(5));
    reg.set_holder(Arc::new(|| Ok(Some("holder=412\n".to_string()))));
    let shared = Arc::new(Shared::new(reg));
    let k = FakeKernel::default();
    let p = Permd::new(Box::new(k.clone()), Box::new(InProc { shared: shared.clone(), peer }), Programs::new(root.to_path_buf()));
    (p, k, shared)
}

fn root_permd() -> Peer {
    Peer::program(0, "/bin/permd")
}

fn ask(shared: &Shared, p: &Peer, line: &str) -> Json {
    match proto::handle(shared, p, line) {
        Reply::Line(l) => parse(&l).unwrap(),
        Reply::Watch(_) => panic!("watch"),
    }
}

/// Every installed program gets its keys and the kernel its rules; Georg's change on the desktop reaches the kernel.
#[test]
fn every_program_gets_its_keys_and_the_kernel_its_rules() {
    let root = tree("install");
    let (p, k, shared) = permd(&root, root_permd());
    p.start().unwrap();
    assert_eq!(k.0.lock().unwrap().default.as_deref(), Some(permd::keys::DEFAULT));
    assert_eq!(p.install_all(), 0);
    let t = k.0.lock().unwrap().rules.clone();
    assert_eq!(t.get(&142).map(String::as_str), Some("ask device microphone\nask device camera\nask device screen_capture\n"));
    assert!(t.contains_key(&143));
    let l = ask(&shared, &root_permd(), r#"{"op":"list","prefix":"perm.brave"}"#).to_text();
    for w in ["microphone", "camera", "screen_capture", "rules"] {
        assert!(l.contains(&format!("perm.brave.{w}")), "{l}");
    }
    // Georg changes a key on the desktop (the compositor): the watch hands the new rules on.
    let page = Peer { pid: 412, uid: Some(1000), exe: Some("/boot/BITSOS2/bin/bitscomp".into()), by: settingsd::peer::Source::Kernel, mcp_run: Some(false) };
    let a = ask(&shared, &page, r#"{"op":"set","key":"perm.brave.rules","value":"deny path rwc /home/user/Privat; deny device disk","confirmed":true}"#);
    assert_eq!(a.get("ok"), Some(&Json::Bool(true)), "{}", a.to_text());
    p.changed("perm.brave.rules");
    assert!(k.0.lock().unwrap().rules[&142].ends_with("deny path rwc /home/user/Privat\ndeny device disk\n"));
    // The program itself may not (settingsd's rule), nor may it register under perm.
    let brave = Peer::program(1000, "/data/home/1000/dl/brave");
    assert_eq!(ask(&shared, &brave, r#"{"op":"set","key":"perm.brave.microphone","value":"allow"}"#).str("error"), Some("desk_or_root"));
    // A rule the kernel does not take is said, and the kernel keeps the last good set.
    ask(&shared, &page, r#"{"op":"set","key":"perm.brave.rules","value":"deny device webcam","confirmed":true}"#);
    assert!(p.sync("brave").unwrap_err().contains("webcam"));
    assert!(k.0.lock().unwrap().rules[&142].contains("deny device disk"));
}

/// „immer“ and „nie“ are kept as settings (journal) and undone there, the kernel following.
#[test]
fn always_and_never_are_kept_as_settings_and_undone_there() {
    let root = tree("keep");
    let (p, k, shared) = permd(&root, root_permd());
    assert_eq!(p.install_all(), 0);
    p.keep("brave", "device microphone /dev/snd/pcmC0D0c", true).unwrap();
    assert!(k.0.lock().unwrap().rules[&142].starts_with("allow device microphone\n"));
    p.keep("brave", "path r /etc/hosts", false).unwrap();
    assert!(k.0.lock().unwrap().rules[&142].ends_with("deny path r /etc/hosts\n"));
    let v = ask(&shared, &root_permd(), r#"{"op":"get","key":"perm.brave.rules"}"#);
    assert_eq!(v.str("value"), Some("deny path r /etc/hosts"));
    // The settings journal has both; Georg's undo (as root here) takes the last one back, and so does the kernel.
    let h = ask(&shared, &root_permd(), r#"{"op":"history","n":5,"prefix":"perm.brave"}"#).to_text();
    assert!(h.contains("perm.brave.rules") && h.contains("perm.brave.microphone"), "{h}");
    assert_eq!(ask(&shared, &root_permd(), r#"{"op":"undo"}"#).get("ok"), Some(&Json::Bool(true)));
    p.changed("perm.brave.rules");
    assert!(!k.0.lock().unwrap().rules[&142].contains("/etc/hosts"));
}

/// Removal takes keys and rules along (--keep-data keeps the values); done twice it is still done.
#[test]
fn removal_takes_keys_and_rules_along() {
    let root = tree("forget");
    let (p, k, shared) = permd(&root, root_permd());
    assert_eq!(p.install_all(), 0);
    p.keep("gimp", "device camera video0", false).unwrap();
    // --keep-data: the values stay for a later install; the rules leave the kernel.
    assert_eq!(permd::control::handle(&p, r#"{"op":"forget","name":"gimp","keep":true}"#).get("ok"), Some(&Json::Bool(true)));
    assert!(!k.0.lock().unwrap().rules.contains_key(&143));
    assert_eq!(permd::control::handle(&p, r#"{"op":"install","name":"gimp"}"#).get("ok"), Some(&Json::Bool(true)));
    assert!(k.0.lock().unwrap().rules[&143].contains("deny device camera"), "the kept value came back");
    // bitspkg moves the folder (with its id) away before it asks: the id permd knew is forgotten all the same,
    // and a rule of a program no longer installed goes at the next look.
    k.0.lock().unwrap().rules.insert(777, String::from("ask device camera\n"));
    std::fs::rename(root.join("apps/gimp"), root.join("apps/.trash-gimp")).unwrap();
    // A plain removal forgets them; done twice it is still done.
    for _ in 0..2 {
        assert_eq!(permd::control::handle(&p, r#"{"op":"forget","name":"gimp","keep":false}"#).get("ok"), Some(&Json::Bool(true)));
    }
    assert!(!k.0.lock().unwrap().rules.contains_key(&143));
    assert!(!k.0.lock().unwrap().rules.contains_key(&777), "a stray program's rules stayed");
    std::fs::rename(root.join("apps/.trash-gimp"), root.join("apps/gimp")).unwrap();
    let l = ask(&shared, &root_permd(), r#"{"op":"list","prefix":"perm.gimp"}"#).to_text();
    assert!(!l.contains("perm.gimp."), "{l}");
    assert_eq!(permd::control::handle(&p, r#"{"op":"install","name":"gimp"}"#).get("ok"), Some(&Json::Bool(true)));
    assert!(k.0.lock().unwrap().rules[&143].contains("ask device camera"), "the forgotten value came back");
    // A removal must say whether the values stay: a missing or mistyped keep forgets nothing.
    for bad in [r#"{"op":"install","name":"../x"}"#, r#"{"op":"frob","name":"gimp"}"#, r#"{"op":"install"}"#, "{", r#"{"op":"forget","name":"gimp"}"#, r#"{"op":"forget","name":"gimp","keep":"true"}"#] {
        assert_eq!(permd::control::handle(&p, bad).get("ok"), Some(&Json::Bool(false)), "{bad}");
    }
    assert_eq!(permd::control::handle(&p, r#"{"op":"install","name":"notthere"}"#).get("ok"), Some(&Json::Bool(false)));
}

/// A permd that is not root registers no keys and sets no rules.
#[test]
fn permd_as_another_user_registers_nothing() {
    let root = tree("user");
    let (p, k, _) = permd(&root, Peer::program(1000, "/bin/permd"));
    assert_eq!(p.install_all(), 3, "its own key and both programs refused");
    assert!(k.0.lock().unwrap().rules.is_empty());
}

/// The MCP tool shows a program's keys, the kernel's set and the default, and refuses an unknown program.
#[test]
fn the_mcp_tool_shows_keys_kernel_and_default() {
    let root = tree("mcp");
    let (p, _, _) = permd(&root, root_permd());
    p.start().unwrap();
    assert_eq!(p.install_all(), 0);
    let t = permd::mcp::answer(&p, Some("brave")).unwrap();
    assert!(t.contains("brave (program 142)") && t.contains("perm.brave.microphone = \"ask\"") && t.contains("in the kernel:\n    ask device microphone"), "{t}");
    assert!(t.contains("default for foreign programs") && !t.contains("gimp"), "{t}");
    assert!(t.contains("rules of programs not installed: none"), "{t}");
    assert!(permd::mcp::answer(&p, Some("notthere")).is_err());
    assert_eq!(permd::mcp::tools().unwrap().len(), 1);
}

/// permd holds its owner name with its own key, also with no program installed and after the last removal: a
/// program of the user cannot take the name, and permd still registers a program's keys afterwards.
#[test]
fn no_program_takes_permds_owner_name() {
    let root = tree("squat");
    std::fs::rename(root.join("apps/gimp"), root.join("gimp")).unwrap();
    std::fs::remove_dir_all(root.join("apps/brave")).unwrap();
    let (p, _, shared) = permd(&root, root_permd());
    p.start().unwrap();
    assert_eq!(p.install_all(), 0, "permd's own key alone");
    let squat = Peer::program(1000, "/tmp/squat");
    let reg = r#"{"op":"register","owner":"permd","keys":[{"key":"squat.x","schema":{"type":"bool"},"default":false,"text":{"de":"x","en":"x"}}]}"#;
    assert_eq!(ask(&shared, &squat, reg).get("ok"), Some(&Json::Bool(false)), "a program of the user took the name permd");
    std::fs::rename(root.join("gimp"), root.join("apps/gimp")).unwrap();
    p.install("gimp").unwrap();
    assert_eq!(permd::control::handle(&p, r#"{"op":"forget","name":"gimp","keep":false}"#).get("ok"), Some(&Json::Bool(true)));
    assert_eq!(ask(&shared, &squat, reg).get("ok"), Some(&Json::Bool(false)), "the last removal freed the name permd");
    let l = ask(&shared, &root_permd(), r#"{"op":"list","prefix":"perm."}"#).to_text();
    assert!(l.contains(permd::keys::FOREIGN), "{l}");
}
