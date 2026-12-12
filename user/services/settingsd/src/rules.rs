//! Who changes which keys at all (DECISIONS 01.12.2026), asked before every other check of a change and of a
//! registration. Three rules, each in this one place:
//!
//! - The AI's settings `ai.*` (RV-4, Georg: "An die KI Einstellungen hat überhaupt niemand zu gehen außer der
//!   Nutzer (ich) selbst, weder verschärfen noch lockern"): only the desktop's page „KI“ changes them. settingsd
//!   cannot see input; it knows the page by the kernel's identity of the session's compositor
//!   (`vouch::compositor`), which sends such a change only on Georg's real mouse or keyboard (bitscomp
//!   `settings_write`). Nobody else does: not the assistant (its service, its tree, Claude Code), not root, not
//!   the desk on the MCP line, not another program; set, reset and undo alike, tightening as much as loosening.
//!   Nobody registers or removes a key there either: settingsd brings them and makes the provider keys itself.
//!   An old name whose value moves into `ai.*` at a start (`migrate.rs` RENAMED) is the AI's too: whoever
//!   could store a value under it would set the AI's key it moves to.
//! - The system settings (A7 and the log part of C2; DECISIONS "root with sudo"): the kernel's switches
//!   `kernel.*` (CONFIG.TXT and `/sys/bitsos`) and the logs' settings, each as a whole namespace: the settings
//!   journal's length `settings.history_keep`, the access log `access.*` (bitsaccess) and the data journal
//!   `journal.*` (bitsjournal). Only root changes them, and only root registers or removes keys there, as only
//!   root writes /etc on Linux. Every key that writes the kernel's files (`Applier::Kernel`) is root's wherever
//!   it stands, as Linux puts the permission on the file written (linux-7.3.1/fs/proc/proc_sysctl.c
//!   test_perm). The desk's full access on the MCP line (MC-10, unchanged) counts as root's here.
//! - The rules for programs `perm.*` (PM-3, DECISIONS "Wave 64"): only Georg's own input on the desktop (the
//!   session's compositor, `vouch::compositor`, as for `ai.*`) or root changes them (permd keeps an answer
//!   "immer" or "nie" as root), never the program they concern nor any other program of the user; set, reset and
//!   undo alike. Only root registers or removes keys there (permd does, for every installed program).
//!
//! A caller inside settingsd (no asker: a migration, the roles a provider takes along) is settingsd's own step.

use crate::events::{Level, q};
use crate::peer::{Peer, Source};
use crate::registry::{Error, Registry, err, under};

/// The error codes of the three rules (listed in `proto.rs`).
pub const NOT_DESKTOP: &str = "not_desktop";
pub const NEEDS_ROOT: &str = "needs_root";
pub const DESK_OR_ROOT: &str = "desk_or_root";

/// What every refused change of an `ai.*` key says, in Georg's words of RV-4.
pub const ONLY_YOU: &str = "Das kannst nur du auf der Seite KI ändern.";
/// What every refused change of a system setting says.
pub const ONLY_ROOT: &str = "Das ist eine Systemeinstellung; sie ändert nur root.";
/// What every refused change of a program's rule says.
pub const ONLY_GEORG_OR_ROOT: &str = "Die Regeln für Programme änderst nur du selbst in der Oberfläche, oder root.";

/// PM-3: the rules for programs (permd's keys `perm.<program>.*`).
const PERM: &str = "perm";

/// The system settings, by namespace or key (`registry::under`).
const SYSTEM: [&str; 4] = ["kernel", "settings.history_keep", "access", "journal"];

/// A key only the desktop's page „KI“ changes.
pub fn desk_only(key: &str) -> bool {
    under(key, "ai") || crate::migrate::new_name(key).is_some_and(|n| under(n, "ai"))
}

/// A rule for a program: only Georg's own input on the desktop or root changes it.
pub fn rules_key(key: &str) -> bool {
    under(key, PERM)
}

/// A key only root changes, by its name (`Registry::check_rules` adds the keys that write the kernel's files).
pub fn root_only(key: &str) -> bool {
    SYSTEM.iter().any(|p| under(key, p))
}

/// Whether `peer` may register or unregister `key`; Err: the German reason (answered as `not_owner`).
pub(crate) fn may_own(key: &str, peer: &Peer) -> Result<(), &'static str> {
    if desk_only(key) {
        return Err("Die Einstellungen der KI bringt settingsd selbst mit; kein Programm meldet dort welche an oder ab.");
    }
    if (root_only(key) || rules_key(key)) && peer.uid != Some(0) {
        return Err(ONLY_ROOT);
    }
    Ok(())
}

impl Registry {
    /// The three rules for a change of `key` (`op`: set, reset, undo) asked by `asker`.
    pub(crate) fn check_rules(&self, op: &str, key: &str, asker: Option<&Peer>) -> Result<(), Error> {
        let Some(p) = asker else { return Ok(()) };
        if desk_only(key) {
            return self.desktop(p).map(drop).map_err(|why| self.refused(op, key, p, &why, err(NOT_DESKTOP, format!("{key}: {ONLY_YOU}"))));
        }
        if (root_only(key) || self.is_kernel(key)) && p.uid != Some(0) && p.by != Source::Granted {
            return Err(self.refused(op, key, p, "not root", err(NEEDS_ROOT, format!("{key}: {ONLY_ROOT}"))));
        }
        if rules_key(key) && p.uid != Some(0) && p.by != Source::Granted {
            return self.desktop(p).map(drop).map_err(|why| self.refused(op, key, p, &why, err(DESK_OR_ROOT, format!("{key}: {ONLY_GEORG_OR_ROOT}"))));
        }
        Ok(())
    }

    /// Ok: `p` is the session's compositor; Err: why not (for the event).
    pub(crate) fn desktop(&self, p: &Peer) -> Result<String, String> {
        if crate::vouch::in_tree(p) {
            return Err(crate::vouch::TREE.into());
        }
        crate::vouch::compositor(p, self.sysdir.as_deref(), &*self.holder)
    }

    fn refused(&self, op: &str, key: &str, p: &Peer, why: &str, e: Error) -> Error {
        self.ev.emit(Level::Warn, "change.refused", &format!("what={op} key={} {} why={}", q(key), p.show(), q(why)));
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The AI's namespace and the system settings are matched as whole namespaces or keys, never by a name's start.
    #[test]
    fn the_rules_cover_whole_namespaces_and_nothing_beside() {
        for k in ["ai", "ai.level", "ai.provider.x.key", "ai.role.chat", "ai.helper.write.allow"] {
            assert!(desk_only(k), "{k}");
        }
        // claude.name's value moves to ai.assistant.name at a start (migrate.rs): the AI's too.
        assert!(desk_only("claude.name"));
        for k in ["aix.level", "context.roots", "theme.mode", "claude.other"] {
            assert!(!desk_only(k), "{k}");
        }
        for k in ["kernel.loglevel", "kernel.preload.max_mb", "settings.history_keep", "access.enabled", "access.ignore", "journal.keep_days"] {
            assert!(root_only(k), "{k}");
        }
        for k in ["settings.language", "settings.history_keeps", "accessible.x", "journals.x", "theme.mode"] {
            assert!(!root_only(k), "{k}");
        }
        for k in ["perm", "perm.brave.microphone", "perm.brave.rules"] {
            assert!(rules_key(k) && !root_only(k) && !desk_only(k), "{k}");
        }
        for k in ["permd.x", "perms.brave", "app.brave.perm"] {
            assert!(!rules_key(k), "{k}");
        }
    }

    /// The kernel's keys stand where their name says what they are: each built-in key that writes CONFIG.TXT
    /// or /sys/bitsos is a system setting by name too (check_rules takes them by what they write as well).
    #[test]
    fn every_key_that_writes_the_kernels_files_is_a_system_setting() {
        let mut defs = crate::builtin::all();
        defs.push(crate::builtin::cpu_policy());
        let kernel: Vec<_> = defs.iter().filter(|d| matches!(d.applier, crate::key::Applier::Kernel { .. })).collect();
        assert!(kernel.len() >= 5 && kernel.iter().any(|d| d.name == "kernel.cpu_policy"), "{}", kernel.len());
        for d in kernel {
            assert!(root_only(&d.name), "{}", d.name);
        }
    }
}
