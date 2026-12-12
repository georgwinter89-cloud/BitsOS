//! PACKAGES.md 6.7 step 1 (Georg 27.11.2026, "Ja, weglassen"): a package below the top level whose source's
//! file list is only system services (`policy::System::Services`) stays out of the closure. The dependency on it
//! counts as met, as pacman's `--assume-installed` makes a virtual satisfier, so the walk never goes into it and
//! nothing that only it needed comes in; a package another kept package also needs comes in through that one's
//! own edge. Which packages stayed out with it is found afterwards by a shadow walk from the left-out ones over the
//! final closure: what that walk would add is needed by left-out packages only. A package with kernel modules,
//! firmware or boot files (`System::Contains`) refuses the program, now before the download.
//! Georg 27.11.2026 ("Auch weglassen"): a package below the top level with no files at all (`Listed::Empty`), all
//! of whose dependencies only left-out packages satisfy, stays out as well, after the walk and repeated, so an
//! empty package that only needed such a one goes too.

use super::policy::System;
use super::{Dep, LeftOut, Listed, Run, Why};
use crate::kind::Kind;
use super::super::refresh::event;

impl Run<'_, '_> {
    /// `s`, chosen for a dependency of `by`, is a system package by its file list: left out (Services) or the
    /// program refused (Contains). True when it does not join the closure.
    pub(super) fn stays_out(&mut self, s: usize, by: &str) -> bool {
        if !self.policy {
            return false;
        }
        match self.u.entries[s].files {
            Listed::System(System::Services) => {
                self.left.push((s, vec![by.to_string()]));
                true
            }
            Listed::System(sys) => {
                let n = self.u.name(s);
                self.refuse(n, Kind::Policy, format!("gebraucht von {by}; ein Systempaket ({sys})"));
                true
            }
            Listed::Unknown | Listed::Normal | Listed::Empty => false,
        }
    }

    /// A dependency of `by` that a left-out package satisfies is met (it is named once per package).
    pub(super) fn left_met(&mut self, d: &Dep, by: &str) -> bool {
        let u = self.u;
        match self.left.iter_mut().find(|(l, _)| u.sat(*l, d)) {
            Some((_, needed)) => {
                if !needed.iter().any(|n| n == by) {
                    needed.push(by.to_string());
                }
                true
            }
            None => false,
        }
    }

    /// The empty packages the walk took as a dependency (never the program or a Zusatz) whose every dependency
    /// left-out packages satisfy and no kept one does: out, with the kept packages they satisfy as their needers.
    pub(super) fn leave_out_empty(&mut self) {
        if !self.policy {
            return;
        }
        let u = self.u;
        let only_left = |r: &Self, e: usize, d: &Dep| r.left.iter().any(|(l, _)| u.sat(*l, d)) && !r.set.iter().any(|&k| k != e && u.sat(k, d));
        while let Some(e) = self.set.iter().copied().find(|&e| {
            let x = &u.entries[e];
            x.files == Listed::Empty && matches!(self.why.get(&e), Some(Why::Needed(_))) && !x.depends.is_empty() && x.depends.iter().all(|d| only_left(self, e, d))
        }) {
            self.set.retain(|&k| k != e);
            self.names.remove(u.name(e));
            for v in self.provs.values_mut() {
                v.retain(|&k| k != e);
            }
            self.why.remove(&e);
            let by = self.set.iter().filter(|&&k| u.entries[k].depends.iter().any(|d| u.sat(e, d))).map(|&k| u.name(k).to_string()).collect();
            self.left.push((e, by));
        }
    }

    /// Fills `plan.left_out`: the left-out packages, then what only they needed (the shadow walk), and the note
    /// on packages whose file list the plan did not know.
    pub(super) fn name_left_out(&mut self) {
        let u = self.u;
        if !self.left.is_empty() {
            let mut sh = Run { quiet: true, previous: self.previous.clone(), ..Run::new(u, self.prefs, &[], true) };
            for &e in &self.set {
                sh.add(e);
            }
            for (l, _) in &self.left {
                sh.add(*l);
            }
            for (l, _) in &self.left {
                sh.walk_from(*l);
            }
            let services = format!("{}; ein BitsOS-Programm startet keine Systemdienste", System::Services);
            let mut out: Vec<LeftOut> = Vec::new();
            for (l, by) in self.left.iter().chain(sh.left.iter()) {
                let why = if u.entries[*l].files == Listed::Empty { "enthält keine Dateien, und alles, was es verlangt, bleibt draußen".into() } else { services.clone() };
                out.push(self.left_out(*l, why, by.clone()));
            }
            // The shadow names a reason only for what its walk added (the seeded closure has none), and its walk
            // adds only as a dependency of a package: those are the packages only the left-out ones needed.
            for &e in &sh.set {
                if let Some(Why::Needed(by)) = sh.why.get(&e) {
                    out.push(self.left_out(e, "nur weggelassene Pakete brauchen es".into(), vec![by.to_string()]));
                }
            }
            for l in &out {
                event("pkg.resolve.left_out", &[("name", &l.name), ("repo", &l.repo), ("by", &l.needed_by.join(",")), ("reason", &l.why)]);
            }
            self.plan.left_out = out;
        }
        let unknown: Vec<usize> = self.set.iter().copied().filter(|&e| u.entries[e].files == Listed::Unknown).collect();
        if !unknown.is_empty() {
            let mut why: Vec<String> = Vec::new();
            for &e in &unknown {
                let w = u.lists_missing[u.entries[e].repo].clone().unwrap_or_else(|| format!("{}: Dateiliste nicht für diese Fassung", u.repo(e)));
                if !why.contains(&w) {
                    why.push(w);
                }
            }
            self.plan.notes.push(format!(
                "Für {} der {} Pakete kennt der Plan keine Dateiliste ({}); ob eines nur aus Systemdiensten besteht, prüft bitspkg nach dem Laden",
                unknown.len(),
                self.set.len(),
                why.join("; ")
            ));
        }
    }

    fn left_out(&self, e: usize, why: String, needed_by: Vec<String>) -> LeftOut {
        let p = self.u.entries[e].pkg;
        LeftOut { repo: self.u.repo(e).to_string(), name: p.name.clone(), version: p.version.clone(), why, needed_by }
    }
}
