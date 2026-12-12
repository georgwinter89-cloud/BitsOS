//! Which package a ProgramId is (`/apps/<name>/id`, bitspkg's store) and the name Georg reads in a question.

use bitspkg::store::Store;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct Programs {
    /// The store's root (`/` on BitsOS); a `Store` is made per look (it carries bitspkg's hooks, which stay on
    /// one thread).
    root: PathBuf,
    by_id: Mutex<BTreeMap<u64, String>>,
}

impl Programs {
    pub fn new(root: PathBuf) -> Programs {
        Programs { root, by_id: Mutex::new(BTreeMap::new()) }
    }

    fn store(&self) -> Store {
        Store::new(&self.root)
    }

    /// Every installed package with its id (a package without a readable id is said and left out).
    pub fn scan(&self) -> Result<Vec<(String, u64)>, String> {
        let mut out = Vec::new();
        let store = self.store();
        for name in store.packages()? {
            match store.program_id(&name) {
                Ok(Some(id)) => out.push((name, id)),
                Ok(None) => bitsinstall::log::warn(&format!("package {name}: no program id; no rules for it")),
                Err(e) => bitsinstall::log::warn(&format!("package {name}: {e}; no rules for it")),
            }
        }
        *self.by_id.lock().unwrap_or_else(|e| e.into_inner()) = out.iter().map(|(n, i)| (*i, n.clone())).collect();
        Ok(out)
    }

    /// The id `name` had when the store was last read (its folder may be gone: a removal moves it away first).
    pub fn known_id(&self, name: &str) -> Option<u64> {
        self.by_id.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(_, n)| *n == name).map(|(i, _)| *i)
    }

    pub fn id_of(&self, name: &str) -> Result<u64, String> {
        self.store().program_id(name)?.ok_or_else(|| format!("{name} has no program id (not installed)"))
    }

    /// The package of `id`; the store is read again when the id is new (installed since the last look).
    pub fn name_of(&self, id: u64) -> Option<String> {
        if let Some(n) = self.by_id.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
            return Some(n.clone());
        }
        if let Err(e) = self.scan() {
            bitsinstall::log::warn(&format!("the package store: {e}"));
        }
        self.by_id.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned()
    }
}

/// The program as the question names it: the package name with a capital letter ("brave" -> "Brave").
pub fn shown(name: &str) -> String {
    let mut c = name.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}
