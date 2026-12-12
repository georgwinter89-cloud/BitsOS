//! PK-2: what a package brings beyond its files and data folder lives in other services: settings keys
//! (settingsd), permission rules (permd, PM-3: `crate::permd`) and action registrations (MC-7). Install hands the new current
//! version to every hook, removal hands it the manifests of every version that goes. Hooks are idempotent: a
//! removal a cut interrupted runs them again from the manifests in the trash (`Store::recover`), and an entry
//! stays in the trash until every hook has succeeded, so nothing a package registered is forgotten.

use crate::cut::step;
use crate::manifest::Manifest;
use crate::settings::{DEFAULT_SOCKET, Settings};
use std::path::{Path, PathBuf};

pub trait Hook {
    fn what(&self) -> &'static str;
    /// Whether these manifests give this hook anything to do.
    fn needed(&self, ms: &[Manifest]) -> bool;
    /// Before a removal commits: refuse it when the hook could not finish (nothing has changed yet).
    fn ready(&self, _ms: &[Manifest]) -> Result<(), String> {
        Ok(())
    }
    fn install(&self, m: &Manifest) -> Result<(), String>;
    /// `cur` became current (install, upgrade, switch, rollback, `register`): what it brings is registered, what
    /// only `others` (versions still on disk) or `gone` (versions this command removed) brought is taken back.
    fn current(&self, cur: &Manifest, _others: &[Manifest], _gone: &[Manifest]) -> Result<(), String> {
        self.install(cur)
    }
    /// `keep` = `--keep-data`: what is Georg's or the program's data (values, rules) may stay.
    fn remove(&self, name: &str, ms: &[Manifest], keep: bool) -> Result<(), String>;
}

/// A service that does not exist yet (the action registry MC-7) or not for this root (permd beside a test's own
/// settingsd): what the package wants is logged
/// once per command as an event, nothing is registered, so a removal has nothing to take back.
pub struct Absent {
    pub what: &'static str,
    pub why: &'static str,
    pub has: fn(&Manifest) -> bool,
}

impl Hook for Absent {
    fn what(&self) -> &'static str {
        self.what
    }
    fn needed(&self, ms: &[Manifest]) -> bool {
        ms.iter().any(self.has)
    }
    fn install(&self, m: &Manifest) -> Result<(), String> {
        if (self.has)(m) {
            eprintln!("bitspkg: event=hook.absent what={} package={} reason=\"{}\"", self.what, m.name, self.why);
        }
        Ok(())
    }
    /// Nothing was registered, so nothing is taken back; said once so the desk sees what stays (B6).
    fn remove(&self, name: &str, ms: &[Manifest], _: bool) -> Result<(), String> {
        if self.needed(ms) {
            eprintln!("bitspkg: event=hook.absent what={} package={name} reason=\"{}: nothing to take back\"", self.what, self.why);
        }
        Ok(())
    }
}

pub struct Hooks {
    pub list: Vec<Box<dyn Hook>>,
    /// settingsd for this root (PK-6a reads its `pkg.*` keys there), None without one.
    pub settings: Option<Settings>,
}

impl Hooks {
    /// settingsd at `settings` (None: no settings registration, logged), no permd (a scratch root's or a test's
    /// hooks); MC-7 not there yet.
    pub fn standard(settings: Option<PathBuf>) -> Hooks {
        Hooks::new(settings, None)
    }

    /// The command line's hooks: settingsd at `settings` as `Settings::command_line` speaks to it (None: no
    /// settings registration, logged), permd at `permd` (None: no rules, logged); MC-7 not there yet.
    pub fn new(settings: Option<PathBuf>, permd: Option<PathBuf>) -> Hooks {
        Hooks::with(settings.map(Settings::command_line), permd)
    }

    /// As `new`, with settingsd spoken to as `settings` says (the service speaks itself).
    pub fn with(settings: Option<Settings>, permd: Option<PathBuf>) -> Hooks {
        let mut list: Vec<Box<dyn Hook>> = Vec::new();
        let sock = settings.clone();
        match settings {
            Some(s) => list.push(Box::new(s)),
            None => list.push(Box::new(Absent { what: "settings", why: "no settingsd for this root (--settings)", has: |m| !m.settings.is_empty() })),
        }
        match permd {
            Some(socket) => list.push(Box::new(crate::permd::Permd { socket })),
            None => list.push(Box::new(Absent { what: "rules", why: "no permd for this root (BitsOS's own root only)", has: |m| !m.permissions.is_empty() })),
        }
        list.push(Box::new(Absent { what: "actions", why: "the action registry does not exist yet (MC-7)", has: |m| !m.actions.is_empty() }));
        Hooks { list, settings: sock }
    }

    pub fn settings(&self) -> Option<&Settings> {
        self.settings.as_ref()
    }

    /// The command line's default for a root: settingsd at `settings_for(root)`, permd for `/` only (PM-3: the
    /// kernel's rules are the running system's).
    pub fn for_root(root: &Path) -> Hooks {
        Hooks::new(Self::settings_for(root), Self::permd_for(root))
    }

    /// settingsd's socket for `root`: `BITSPKG_SETTINGS` (a socket, or `none`), else settingsd's socket for `/` only
    /// (a scratch root is a test or a data image being built on the Gaming-PC: its keys are registered on BitsOS).
    pub fn settings_for(root: &Path) -> Option<PathBuf> {
        match std::env::var("BITSPKG_SETTINGS") {
            Ok(s) if s == "none" => None,
            Ok(s) if !s.is_empty() => Some(PathBuf::from(s)),
            _ => (root == Path::new("/")).then(|| PathBuf::from(DEFAULT_SOCKET)),
        }
    }

    /// permd's socket for `root`: the running system's for `/`, none for a scratch root.
    pub fn permd_for(root: &Path) -> Option<PathBuf> {
        (root == Path::new("/")).then(|| PathBuf::from(crate::permd::SOCKET))
    }

    /// After an install committed: a failure is an event, the install stands (`bitspkg register` repeats it).
    /// `others`: the package's other versions still on disk, `gone`: those this install removed.
    pub fn install(&self, m: &Manifest, others: &[Manifest], gone: &[Manifest]) -> usize {
        self.current(m, others, gone, true)
    }

    /// After a switch, a rollback or for `bitspkg register`. No cut steps: a cut after a rollback's swap cannot be
    /// finished by running the rollback again (it would swap back); `bitspkg register` repeats this part.
    pub fn sync(&self, m: &Manifest, others: &[Manifest]) -> usize {
        self.current(m, others, &[], false)
    }

    fn current(&self, m: &Manifest, others: &[Manifest], gone: &[Manifest], stepped: bool) -> usize {
        let mut failed = 0;
        for h in &self.list {
            if stepped {
                step("register");
            }
            if let Err(e) = h.current(m, others, gone) {
                eprintln!("bitspkg: event=hook.failed what={} package={} reason=\"{e}\" (run bitspkg register {})", h.what(), m.name, m.name);
                failed += 1;
            }
        }
        failed
    }

    pub fn ready(&self, ms: &[Manifest]) -> Result<(), String> {
        self.list.iter().try_for_each(|h| h.ready(ms))
    }

    /// Every hook, even after one failed; the first error is returned.
    pub fn remove(&self, name: &str, ms: &[Manifest], keep: bool) -> Result<(), String> {
        let mut first = None;
        for h in &self.list {
            step("unregister");
            if let Err(e) = h.remove(name, ms, keep) {
                eprintln!("bitspkg: event=hook.failed what={} package={name} reason=\"{e}\"", h.what());
                first.get_or_insert(format!("{}: {e}", h.what()));
            }
        }
        first.map_or(Ok(()), Err)
    }
}
