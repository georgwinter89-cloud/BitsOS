//! permd's state: the installed programs' keys in settingsd and their rules in the kernel, kept the same.
//! Every change of a `perm.*` key (Georg on the desktop, root, an undo) reaches the kernel through the watch
//! (`changed`); an answer „immer“ or „nie“ is kept as root's change of the key first (`keep`).

use crate::kernel::Kernel;
use crate::keys;
use crate::programs::Programs;
use bitsinstall::log;
use settingsd::json::Json;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The owner name of every `perm.*` key (settingsd binds it to /bin/permd).
pub const OWNER: &str = "permd";

/// settingsd as permd asks it: one request, its answer (Ok(Err((code, message))) when it refused). On BitsOS its
/// socket (bitspkg's client); the tests ask a settingsd in the same process as root's /bin/permd.
pub trait Settingsd: Send + Sync {
    fn request(&self, req: &Json) -> Result<bitspkg::settings::Answer, String>;
}

impl Settingsd for bitspkg::settings::Settings {
    fn request(&self, req: &Json) -> Result<bitspkg::settings::Answer, String> {
        bitspkg::settings::Settings::request(self, req)
    }
}

pub struct Permd {
    pub kernel: Box<dyn Kernel>,
    pub settings: Box<dyn Settingsd>,
    pub programs: Programs,
    /// The rule text each program's set in the kernel was made from.
    sent: Mutex<BTreeMap<String, String>>,
}

fn refused(what: &str, (c, m): (String, String)) -> String {
    format!("settingsd refused {what} ({c}): {m}")
}

impl Permd {
    pub fn new(kernel: Box<dyn Kernel>, settings: Box<dyn Settingsd>, programs: Programs) -> Permd {
        Permd { kernel, settings, programs, sent: Mutex::new(BTreeMap::new()) }
    }

    /// The default for foreign programs into the kernel (before anything else: no foreign program goes unasked).
    pub fn start(&self) -> Result<(), String> {
        self.kernel.set_default(keys::DEFAULT).map_err(|e| format!("the default set: {e}"))
    }

    /// A program's keys registered (settingsd forgets registrations when it restarts) and its rules handed on.
    pub fn install(&self, name: &str) -> Result<(), String> {
        let req = Json::obj().with("op", "register").with("owner", OWNER).with("keys", Json::Arr(keys::defs(name)));
        self.settings.request(&req)?.map_err(|e| refused(&format!("the keys of {name}"), e))?;
        self.sync(name)
    }

    /// permd's own key first (`keys::FOREIGN`: the owner name stays permd's), then every installed program (at
    /// the start and whenever settingsd came back); the failures counted and said.
    pub fn install_all(&self) -> usize {
        let own = Json::obj().with("op", "register").with("owner", OWNER).with("keys", Json::Arr(vec![keys::foreign_def()]));
        let mut failed = match self.settings.request(&own).and_then(|a| a.map_err(|e| refused("permd's own key", e))) {
            Ok(_) => 0,
            Err(e) => {
                log::warn(&format!("{}: {e}", keys::FOREIGN));
                1
            }
        };
        let list = match self.programs.scan() {
            Ok(l) => l,
            Err(e) => {
                log::warn(&format!("the package store: {e}"));
                return failed + 1;
            }
        };
        for (name, _) in &list {
            if let Err(e) = self.install(name) {
                log::warn(&format!("{name}: {e}"));
                failed += 1;
            }
        }
        if let Err(e) = self.drop_strays(&list) {
            log::warn(&e);
            failed += 1;
        }
        failed
    }

    /// The kernel's rules of programs that are not installed any more go (a removal permd did not hear of: it was
    /// not running, or the id was gone before it was asked).
    fn drop_strays(&self, installed: &[(String, u64)]) -> Result<(), String> {
        for id in self.kernel.ruled().map_err(|e| format!("the kernel's programs: {e}"))? {
            if !installed.iter().any(|(_, i)| *i == id) {
                self.kernel.forget(id).map_err(|e| format!("the kernel kept the rules of program {id}: {e}"))?;
                log::info(&format!("rules of program {id} taken from the kernel: no installed package has that id"));
            }
        }
        Ok(())
    }

    /// The values of a program's keys (word -> value).
    fn values(&self, name: &str) -> Result<BTreeMap<String, String>, String> {
        let prefix = format!("perm.{name}.");
        let j = self.settings.request(&Json::obj().with("op", "list").with("prefix", prefix.as_str()))?.map_err(|e| refused("the list", e))?;
        let mut out = BTreeMap::new();
        let Some(Json::Arr(list)) = j.get("keys") else { return Err(String::from("settingsd's list has no keys")) };
        for k in list {
            if let (Some(key), Some(v)) = (k.str("key"), k.get("value").and_then(Json::as_str)) {
                if let Some(word) = key.strip_prefix(&prefix) {
                    out.insert(word.to_string(), v.to_string());
                }
            }
        }
        Ok(out)
    }

    /// The program's keys as the kernel's rules (nothing sent when they did not change).
    pub fn sync(&self, name: &str) -> Result<(), String> {
        let id = self.programs.id_of(name)?;
        let v = self.values(name)?;
        let text = keys::set_text(&|w| v.get(w).cloned())?;
        if self.sent.lock().unwrap_or_else(|e| e.into_inner()).get(name) == Some(&text) {
            return Ok(());
        }
        self.kernel.set_rules(id, &text).map_err(|e| format!("the kernel refused the rules of {name}: {e}"))?;
        log::info(&format!("rules of {name} (program {id}) handed to the kernel: {}", text.trim_end().replace('\n', "; ")));
        self.sent.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), text);
        Ok(())
    }

    /// A key under `perm.` changed (the watch): that program's rules again.
    pub fn changed(&self, key: &str) {
        if key == keys::FOREIGN {
            return;
        }
        let Some(name) = key.strip_prefix("perm.").and_then(|r| r.split('.').next()) else { return };
        if let Err(e) = self.sync(name) {
            log::warn(&format!("{key} changed: {e}"));
        }
    }

    /// Every known program's rules again (the watch lost events).
    pub fn sync_all(&self) {
        let names: Vec<String> = self.sent.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
        self.sent.lock().unwrap_or_else(|e| e.into_inner()).clear();
        for n in names {
            if let Err(e) = self.sync(&n) {
                log::warn(&format!("{n}: {e}"));
            }
        }
    }

    /// The package is removed: its rules leave the kernel and its keys settingsd (`keep`: `--keep-data`, the
    /// values stay for a later install). Done again after a cut, it finds nothing left and says so as done.
    pub fn forget(&self, name: &str, keep: bool) -> Result<(), String> {
        // bitspkg moves the package folder (with its id) away before it asks: the id permd knew, and every rule
        // of a program no longer installed.
        if let Some(id) = self.programs.id_of(name).ok().or_else(|| self.programs.known_id(name)) {
            self.kernel.forget(id).map_err(|e| format!("the kernel kept the rules of {name}: {e}"))?;
        }
        self.drop_strays(&self.programs.scan()?)?;
        self.sent.lock().unwrap_or_else(|e| e.into_inner()).remove(name);
        // settingsd forgets values only of keys it knows (after a reboot it knows none until registered).
        let reg = Json::obj().with("op", "register").with("owner", OWNER).with("keys", Json::Arr(keys::defs(name)));
        self.settings.request(&reg)?.map_err(|e| refused(&format!("the keys of {name}"), e))?;
        let req = Json::obj().with("op", "unregister").with("owner", OWNER).with("prefix", format!("perm.{name}.")).with("forget", !keep);
        match self.settings.request(&req)? {
            Ok(_) => Ok(()),
            Err((c, _)) if c == "unknown_key" => Ok(()),
            Err(e) => Err(refused(&format!("to remove the keys of {name}"), e)),
        }
    }

    /// Georg's „immer“ (`allow`) or „nie“ for the access `body` of program `name`, as root's change of its key;
    /// the kernel has the new rules before this returns.
    pub fn keep(&self, name: &str, body: &str, allow: bool) -> Result<(), String> {
        let rules_now = self.values(name)?.remove(keys::RULES).unwrap_or_default();
        let (word, value) = keys::kept(body, allow, &rules_now)?;
        let key = keys::key(name, word);
        let req = Json::obj().with("op", "set").with("key", key.as_str()).with("value", value.as_str()).with("source", "permd");
        self.settings.request(&req)?.map_err(|e| refused(&format!("to keep {key}"), e))?;
        self.sync(name)
    }
}
