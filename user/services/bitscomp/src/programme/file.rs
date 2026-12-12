//! PK-F: a package file on the page ("Aus Datei installieren", the file view's "Installieren"): bitspkgd reads the
//! file with the page's rights and answers with what it is and brings; the card shows that, says plainly that it
//! does not come from the Arch sources, and installs only on Georg's real click ("Jetzt installieren", D6).

use std::time::Instant;

use mcpreg::Json;

use super::{Action, Card, Model, What, arr, line, n, s, strs};
use crate::pkg_client::Job;

/// What the file is, as bitspkgd read it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileFacts {
    pub path: String,
    pub filename: String,
    pub version: String,
    pub bytes: u64,
    pub commands: Vec<String>,
    /// (name, command line, X-BitsOS-Window, X-BitsOS-Serve) of each `.desktop` entry.
    pub launchers: Vec<(String, String, String, Vec<String>)>,
    pub notes: Vec<String>,
    /// bitspkgd's line on where the file comes from.
    pub origin: String,
}

impl Model {
    /// The id of a new "Aus Datei installieren" dialog (bitscomp's own range); its answer is awaited.
    pub fn new_file_dialog(&mut self) -> u64 {
        self.next += 1;
        let id = crate::files_dialog_desk::OWN_IDS + self.next;
        self.file_dialog = Some(id);
        id
    }

    /// The plan of the package file at `path` (a full path, from the file dialog or the file view).
    pub fn plan_file(&mut self, path: &str, now: Instant) -> Job {
        let shown = path.rsplit('/').next().unwrap_or(path);
        let mut card = Card::new(Action::Install, shown);
        card.file = Some(FileFacts { path: path.to_string(), filename: shown.to_string(), ..FileFacts::default() });
        self.card = Some(card);
        let l = line("plan", vec![("action", Json::str("install")), ("file", Json::str(path))]);
        self.events.push(format!("programme: plan of the package file {path}"));
        self.job(What::PlanFile(path.to_string()), l, now)
    }

    /// bitspkgd's plan of the file: the card takes the program's name and the file's facts, then reads the plan as
    /// every install plan.
    pub(super) fn planned_file(&mut self, j: &Json, ok: bool, why: &str) {
        let Some(c) = self.card.as_mut().filter(|c| c.file.is_some() && c.phase == super::Phase::Asking) else { return };
        let f = j.get("file");
        if let (true, Some(f)) = (ok, f) {
            c.name = s(f, "name");
            let facts = c.file.get_or_insert_with(FileFacts::default);
            facts.filename = s(f, "filename");
            facts.version = s(f, "version");
            facts.bytes = n(f, "bytes");
            facts.commands = strs(f, "commands");
            facts.launchers = arr(f, "launchers").iter().map(|l| (s(l, "name"), s(l, "exec"), s(l, "window"), strs(l, "serve"))).collect();
            facts.notes = strs(f, "notes");
            facts.origin = s(f, "origin");
        }
        // The reading's progress line is done with.
        c.line.clear();
        let name = c.name.clone();
        self.planned(Action::Install, &name, j, ok, why);
    }
}

/// The card's lines about the file (before the plan's own).
pub fn lines(f: &FileFacts) -> Vec<(String, crate::programme_text::Tone)> {
    use crate::programme_text::{Tone, bytes};
    let mut v = vec![(format!("Aus der Datei {} ({})", f.filename, bytes(f.bytes)), Tone::Text)];
    if !f.origin.is_empty() {
        v.push((format!("Achtung: {}.", f.origin.trim_end_matches('.')), Tone::Bad));
    }
    if !f.commands.is_empty() {
        v.push((format!("Befehle: {}", f.commands.join(", ")), Tone::Text));
    }
    for (name, exec, window, serve) in &f.launchers {
        let mut t = format!("Starter: {name} ({exec})");
        if !window.is_empty() {
            t.push_str(&format!(" · eigenes Programmfenster „{window}“"));
        }
        if !serve.is_empty() {
            t.push_str(&format!(" · läuft als Dienst: {}", serve.join(" ")));
        }
        v.push((t, Tone::Item));
    }
    v.extend(f.notes.iter().map(|n| (n.clone(), Tone::Muted)));
    v
}
