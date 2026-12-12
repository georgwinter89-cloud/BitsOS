//! The install report's lines about an installed version (apply.rs): files, program and starters, what was left
//! out, scriptlets, hooks and wanted permissions.

use super::apply::Report;
use super::trigger::Outcome;
use super::tree;
use super::pkgs::Linker;
use crate::names::pacman_of;

/// The installed version as the report names it.
pub(super) struct Installed<'a> {
    pub prog: &'a str,
    pub version: &'a str,
    pub id: u64,
    pub previous: Option<&'a str>,
}

/// The report's lines about the installed version: files, program and starters, what was left out, scriptlets,
/// hooks and wanted permissions.
pub(super) fn report_installed(rep: &mut Report, i: &Installed, built: &tree::Built, lk: &Linker, un: &super::apply::ClosureUnpack) {
    let (prog, version) = (i.prog, i.version);
    let m = &built.manifest;
    rep.line(format!(
        "Installiert: {prog} {version} (pacman {}; Programm-ID {}; vorher {}); {} Dateien, {} Verweise, {} geteilt, {} kopiert",
        pacman_of(version).0,
        i.id,
        i.previous.unwrap_or("-"),
        m.files.len(),
        m.symlinks.len(),
        lk.shared,
        lk.copied
    ));
    if let Some(p) = &m.program {
        rep.line(format!("Programm: {p} (bitsrun {prog})"));
    }
    for l in &m.launch {
        rep.line(format!("Starter: {} ({}; {})", l.name, l.exec, l.desktop));
    }
    for l in un.dropped.lines() {
        rep.line(format!("Beim Entpacken weggelassen: {l}"));
    }
    for (p, s) in &un.scripts {
        let pats = if s.patterns.is_empty() { String::new() } else { format!("; {}", s.patterns.join(", ")) };
        rep.line(format!("Installationsskript von {p} (nie ausgeführt, bitspkg info --scripts {prog}): {}{pats}", s.functions.join(", ")));
        if s.users {
            rep.line(format!("  {p} legt Systembenutzer oder -gruppen an: trotzdem installiert, die Dateien laufen als uid des Programms"));
        }
    }
    for t in &built.triggers {
        let line = match &t.outcome {
            Outcome::Emulated(o) => format!("emuliert ({}): {}", t.tool, outputs(o.iter().map(|(r, _)| r.as_str()))),
            Outcome::Links(l) => format!("emuliert: {} Verweise in root/etc/fonts/conf.d", l.len()),
            Outcome::Later(w) => format!("später: {w}"),
            Outcome::Refused(r) => format!("abgelehnt: {r}"),
            Outcome::Failed(r) => format!("fehlgeschlagen: {r}"),
            Outcome::NotRun(r) => r.clone(),
        };
        rep.line(format!("Hook {}: {line}", t.hook));
    }
    for p in &m.permissions {
        rep.line(format!("Recht gewünscht (fragen, PM-3): {}", p.describe()));
    }
}

/// A hook's output files for one report line: up to three by name, more as a count per folder.
fn outputs<'a>(rels: impl Iterator<Item = &'a str>) -> String {
    let v: Vec<&str> = rels.collect();
    if v.len() <= 3 {
        return v.iter().map(|r| format!("root/{r}")).collect::<Vec<_>>().join(", ");
    }
    let mut by: Vec<(String, usize)> = Vec::new();
    for r in &v {
        let top = r.split('/').take(4).collect::<Vec<_>>().join("/");
        match by.iter_mut().find(|(d, _)| *d == top) {
            Some(e) => e.1 += 1,
            None => by.push((top, 1)),
        }
    }
    by.iter().map(|(d, n)| format!("{n} Dateien in root/{d}")).collect::<Vec<_>>().join(", ")
}

pub(super) fn hooks_failed(rep: &mut Report, failed: usize) {
    if failed > 0 {
        rep.line(format!("{failed} Registrierung(en) fehlgeschlagen (bitspkg register wiederholt sie)"));
    }
}

