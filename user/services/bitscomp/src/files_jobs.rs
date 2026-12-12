//! Wave 60: the file view's jobs as its copy window shows them (Kopieren.dc.html): what runs, from where to where,
//! the bar and its figures, the state word (warm while it waits), the question of a conflict with its three
//! choices and the box "for all", the result lines and the buttons. The jobs themselves run in the engine
//! (bitsfiles::Job, files_proc keeps them); this is what the view knows of them. The window shows half a second
//! after a job began (a quick delete never flashes it), at once when the job asks.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bitsfiles::{Choice, Conflict, End, EntryKind, Op, Outcome, Phase, Progress, Why};

use smithay::input::keyboard::Keysym as K;

use crate::files_look::{Btn, CardLook, ChoiceIcon, ChoiceLook, CopyLook, Hit, Ico, QuestionLook};
use crate::files_model::{Cmd, View};
use crate::files_text as words;

/// How long a job runs before its window shows.
pub const SHOW_AFTER: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    NewFolder,
    Rename,
    Copy,
    Move,
    Delete,
    /// A delete for good after the person's yes (no Papierkorb there).
    Forever,
    Size,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JobView {
    pub id: u64,
    pub what: What,
    pub count: usize,
    pub from: Option<PathBuf>,
    pub to: Option<PathBuf>,
    pub progress: Progress,
    pub question: Option<Conflict>,
    pub compare: bool,
    pub for_all: bool,
    pub since: Instant,
    pub shown: bool,
    /// The job ended with something to say (its window stays with "Schließen").
    pub end: Option<Vec<String>>,
    /// The question's part the keys moved to (drawn with the boards' focus ring); None: the proposed choice,
    /// without a ring, as the question first shows.
    pub focus: Option<Hit>,
    /// The names a delete left on a drive without a Papierkorb: the window asks "Endgültig löschen?" for them
    /// (files_forever).
    pub forever: Vec<PathBuf>,
}

impl JobView {
    /// Whether its window asks "Endgültig löschen?" (files_forever).
    pub(crate) fn asks_forever(&self) -> bool {
        !self.forever.is_empty()
    }

    pub fn new(id: u64, op: &Op, now: Instant) -> JobView {
        let (what, count, from, to) = match op {
            Op::NewFolder { dir, .. } => (What::NewFolder, 1, Some(dir.clone()), None),
            Op::Rename { path, .. } => (What::Rename, 1, path.parent().map(Path::to_path_buf), None),
            Op::Copy { sources, to, .. } => (What::Copy, sources.len(), sources.first().and_then(|s| s.parent()).map(Path::to_path_buf), Some(to.clone())),
            Op::Move { sources, to } => (What::Move, sources.len(), sources.first().and_then(|s| s.parent()).map(Path::to_path_buf), Some(to.clone())),
            Op::Delete { paths } => (What::Delete, paths.len(), paths.first().and_then(|s| s.parent()).map(Path::to_path_buf), None),
            Op::DeleteForever { paths } => (What::Forever, paths.len(), paths.first().and_then(|s| s.parent()).map(Path::to_path_buf), None),
            Op::Size { path } => (What::Size, 1, Some(path.clone()), None),
        };
        JobView { id, what, count, from, to, progress: Progress::default(), question: None, compare: false, for_all: false, since: now, shown: false, end: None, focus: None, forever: Vec::new() }
    }

    /// Whether this kind of job has a window at all (a new folder, a rename and a size never have).
    fn windowed(&self) -> bool {
        matches!(self.what, What::Copy | What::Move | What::Delete | What::Forever)
    }
}

impl View {
    /// What the engine says of job `id` now.
    pub fn job_state(&mut self, id: u64, p: Progress, q: Option<Conflict>) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
            if q.is_some() && j.question.is_none() {
                j.compare = false;
            }
            if q != j.question {
                j.focus = None;
            }
            j.progress = p;
            j.question = q;
        }
    }

    /// The window shows once the job ran a while (true: something changed).
    pub fn tick(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for j in &mut self.jobs {
            if j.windowed() && !j.shown && j.end.is_none() && (now.duration_since(j.since) >= SHOW_AFTER || j.question.is_some()) {
                j.shown = true;
                changed = true;
            }
        }
        changed
    }

    /// Job `id` ended: its window goes unless it has something to say; the place is read again.
    pub fn job_done(&mut self, id: u64, o: Outcome) -> Vec<Cmd> {
        let Some(i) = self.jobs.iter().position(|j| j.id == id) else { return Vec::new() };
        let j = self.jobs.remove(i);
        let mut lines: Vec<String> = Vec::new();
        // What has no Papierkorb is asked for, not reported as a failure (a delete cancelled asks nothing).
        let asks = j.what == What::Delete && !o.report.forever.is_empty() && o.end != End::Cancelled;
        if let End::Failed(e) = &o.end {
            lines.push(if asks { e.kind.to_string() } else { self.error_line(e) });
        }
        lines.extend(o.report.left_out.iter().map(|e| self.error_line(e)));
        lines.extend(o.report.leftover.iter().map(|(p, e)| format!("Übrig geblieben: {} ({e})", self.shown_path(p))));
        match j.what {
            What::Size => {
                if let (Some(s), Some(card)) = (&o.report.size, &mut self.props) {
                    let text = format!("{} ({} Dateien, {} Ordner)", words::size(s.bytes), words::count(s.files as usize), words::count(s.folders as usize));
                    for (k, v) in &mut card.rows {
                        if k == "Größe" {
                            *v = text.clone();
                        }
                    }
                }
            }
            What::NewFolder | What::Rename => {
                if !lines.is_empty() {
                    self.rename_new = None;
                    self.want.clear();
                    self.note = Some(lines.join(" "));
                }
            }
            What::Delete if asks => self.ask_forever(i, j, o.report.forever.clone(), lines),
            What::Copy | What::Move | What::Delete | What::Forever => {
                // A copy into its own folder in a Windows room made new names: those are selected, as Explorer does.
                if matches!(j.what, What::Copy | What::Move) && j.to.is_some() && self.folder() == j.to.as_deref() && !o.report.made.is_empty() {
                    self.want = o.report.made.iter().filter_map(|p| p.file_name().map(std::ffi::OsStr::to_os_string)).collect();
                }
                if !lines.is_empty() && o.end != End::Cancelled {
                    self.jobs.insert(i, JobView { end: Some(lines), shown: true, question: None, ..j });
                }
            }
        }
        self.refresh()
    }

    /// An error with where it happened.
    fn error_line(&self, e: &bitsfiles::Error) -> String {
        match &e.path {
            Some(p) => format!("{}: {}", self.shown_path(p), e.kind),
            None => e.to_string(),
        }
    }

    /// The job whose window shows (the first that has one).
    pub fn shown_job(&self) -> Option<&JobView> {
        self.shown_at().map(|i| &self.jobs[i])
    }

    /// Where the job whose window shows stands in `jobs`.
    pub(crate) fn shown_at(&self) -> Option<usize> {
        self.jobs.iter().position(|j| j.shown || j.question.is_some())
    }

    /// A click in the copy window.
    pub fn copy_hit(&mut self, h: Hit) -> Vec<Cmd> {
        if let (Hit::Button(b), true) = (h, self.shown_job().is_some_and(JobView::asks_forever)) {
            return self.forever_hit(b);
        }
        let Some(i) = self.shown_at() else { return Vec::new() };
        let j = &mut self.jobs[i];
        let id = j.id;
        match h {
            Hit::Choice(0) if j.question.as_ref().is_some_and(|q| q.replace.is_ok()) => vec![Cmd::Answer(id, Choice::Replace, j.for_all)],
            Hit::Choice(1) if j.question.is_some() => vec![Cmd::Answer(id, Choice::Skip, j.for_all)],
            Hit::Choice(2) if j.question.is_some() => {
                j.compare = !j.compare;
                Vec::new()
            }
            Hit::ForAll => {
                j.for_all = !j.for_all;
                Vec::new()
            }
            Hit::Button(Btn::Pause) => vec![Cmd::Pause(id)],
            Hit::Button(Btn::Resume) => vec![Cmd::Resume(id)],
            Hit::Button(Btn::Cancel) if j.question.is_some() => vec![Cmd::Answer(id, Choice::Cancel, false)],
            Hit::Button(Btn::Cancel) => vec![Cmd::Cancel(id)],
            Hit::Button(Btn::Close) => {
                self.jobs.retain(|x| x.id != id);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Esc in the copy window: the question's "Abbrechen", a result's "Schließen".
    pub fn copy_escape(&mut self) -> Vec<Cmd> {
        match self.shown_job() {
            Some(j) if j.asks_forever() => self.forever_hit(Btn::No),
            Some(j) if j.end.is_some() => self.copy_hit(Hit::Button(Btn::Close)),
            Some(j) if j.question.is_some() => self.copy_hit(Hit::Button(Btn::Cancel)),
            _ => Vec::new(),
        }
    }

    /// Keys while the copy window asks: it is modal, as Windows' dialog is, so no key reaches the view dimmed
    /// behind it. Tab, Umschalt+Tab and the arrows up and down walk its parts (the choices that act, the box "for
    /// all", Abbrechen); Leertaste acts on the part focused, Enter too unless that is the box (then, as in a
    /// Windows dialog, the proposed choice); Esc cancels.
    pub fn question_key(&mut self, sym: K, shift: bool) -> Vec<Cmd> {
        let Some(q) = self.copy_look().and_then(|c| c.question) else { return Vec::new() };
        let parts = question_parts(&q);
        let focus = self.shown_job().and_then(|j| j.focus);
        let now = focus.or_else(|| proposed(&q).map(Hit::Choice));
        let step: isize = match sym {
            K::Tab if shift => -1,
            K::Tab | K::Down | K::KP_Down => 1,
            K::ISO_Left_Tab | K::Up | K::KP_Up => -1,
            K::Escape => return self.copy_escape(),
            K::space => return now.map(|h| self.copy_hit(h)).unwrap_or_default(),
            K::Return | K::KP_Enter => {
                return match now {
                    Some(h @ (Hit::Choice(_) | Hit::Button(_))) => self.copy_hit(h),
                    _ => proposed(&q).map(|i| self.copy_hit(Hit::Choice(i))).unwrap_or_default(),
                };
            }
            _ => return Vec::new(),
        };
        let n = parts.len() as isize;
        let to = match now.and_then(|h| parts.iter().position(|p| *p == h)) {
            Some(i) => (i as isize + step).rem_euclid(n),
            None if step > 0 => 0,
            None => n - 1,
        };
        if let Some(i) = self.shown_at() {
            self.jobs[i].focus = Some(parts[to as usize]);
        }
        Vec::new()
    }

    /// The drive `p` lies on: its letter and whether it is a stick.
    fn letter_of(&self, p: &Path) -> Option<(char, bool)> {
        self.drive_of(p).map(|d| (d.letter.as_char(), d.letter.is_for_volumes()))
    }

    /// Where a file of the question lies, as its lines say it: `auf E:`, or `in „Ordner“` off every drive (a
    /// Linux path in a Windows room).
    fn where_of(&self, p: &Path) -> String {
        match (self.letter_of(p), p.parent()) {
            (Some((l, _)), _) => format!("auf {l}:"),
            (None, Some(dir)) => format!("in „{}“", self.place_name(&crate::files_model::Place::Folder(dir.to_path_buf()))),
            (None, None) => format!("in „{}“", p.display()),
        }
    }

    /// The copy window's "von Bilder (D:\Bilder)" part for `folder`, after `prefix`: the place's name, its path
    /// beside it unless it is a drive's top.
    pub(crate) fn place_line(&self, prefix: &str, folder: &Path) -> Vec<(String, bool)> {
        let mut line = vec![(prefix.to_string(), false), (self.place_name(&crate::files_model::Place::Folder(folder.to_path_buf())), true)];
        if self.drive_of(folder).is_none_or(|d| d.root != *folder) {
            line.push((format!(" ({})", self.shown_path(folder)), false));
        }
        line
    }

    pub fn copy_look(&self) -> Option<CopyLook> {
        let j = self.shown_job()?;
        if j.asks_forever() {
            return Some(self.forever_look(j));
        }
        let p = &j.progress;
        let n = j.count;
        let one = n == 1;
        let title = match j.what {
            What::Copy => format!("{} {} kopiert", words::elements(n), if one { "wird" } else { "werden" }),
            What::Move => format!("{} {} verschoben", words::elements(n), if one { "wird" } else { "werden" }),
            What::Forever => format!("{} {} endgültig gelöscht", words::elements(n), if one { "wird" } else { "werden" }),
            _ => format!("{} {} in den Papierkorb verschoben", words::elements(n), if one { "wird" } else { "werden" }),
        };
        let asking = j.question.is_some();
        let (state, waits) = match (&j.end, p.phase) {
            (Some(_), _) => ("beendet", false),
            (_, Phase::Asking) | (_, Phase::Paused) => ("angehalten", true),
            (_, Phase::Counting) => ("zählt", false),
            _ => ("läuft", false),
        };
        let mut from_to = Vec::new();
        if let Some(f) = &j.from {
            from_to.extend(self.place_line(if matches!(j.what, What::Delete | What::Forever) { "aus " } else { "von " }, f));
        }
        if let Some(t) = &j.to {
            from_to.extend(self.place_line(" nach ", t));
        }
        let fraction = if p.bytes_total > 0 { p.bytes_done as f32 / p.bytes_total as f32 } else if p.items_total > 0 { p.items_done as f32 / p.items_total as f32 } else { 0.0 };
        let left = if p.phase == Phase::Counting {
            "zählt …".to_string()
        } else if p.bytes_total > 0 {
            format!("{} % · {}", (fraction * 100.0).floor() as u32, done_of(p.bytes_done, p.bytes_total))
        } else {
            format!("{} von {}", words::count(p.items_done as usize), words::elements(p.items_total as usize))
        };
        let right = if asking {
            "wartet auf deine Wahl".to_string()
        } else if p.phase == Phase::Paused {
            "angehalten".into()
        } else {
            p.current.as_ref().and_then(|c| c.file_name()).map(|n| bitsfiles::Name::new(n).shown).unwrap_or_default()
        };
        let question = j.question.as_ref().map(|q| self.question(j, q));
        let buttons = if j.end.is_some() {
            vec![(Btn::Close, "Schließen".to_string())]
        } else if asking {
            vec![(Btn::Cancel, "Abbrechen".to_string())]
        } else if p.phase == Phase::Paused {
            vec![(Btn::Resume, "Fortsetzen".to_string()), (Btn::Cancel, "Abbrechen".to_string())]
        } else {
            vec![(Btn::Pause, "Anhalten".to_string()), (Btn::Cancel, "Abbrechen".to_string())]
        };
        let focus = j.focus.filter(|_| asking);
        Some(CopyLook { title, state: state.into(), waits, from_to, fraction, left, right, question, lines: j.end.clone().unwrap_or_default(), buttons, focus })
    }

    fn question(&self, j: &JobView, q: &Conflict) -> QuestionLook {
        let noun = |k: EntryKind| match k {
            EntryKind::Folder => ("einen Ordner", "Ordner"),
            EntryKind::Link => ("eine Verknüpfung", "Verknüpfung"),
            _ => ("eine Datei", "Datei"),
        };
        let (a, word) = noun(q.target.kind);
        let text = vec![(format!("Im Ziel gibt es schon {a} namens "), false), (format!("„{}“", q.source.name.shown), true), (".".into(), false)];
        let stick = self.letter_of(&q.target.path).is_some_and(|(_, s)| s);
        let at = self.where_of(&q.target.path);
        let replace_sub = match &q.replace {
            Ok(()) if stick => format!("Die alte {word} {at} kommt in den Papierkorb des Sticks"),
            Ok(()) => format!("Die alte {word} {at} kommt in den Papierkorb"),
            Err(e) => e.to_string(),
        };
        let mut choices = vec![
            ChoiceLook { icon: ChoiceIcon::Replace, title: format!("{word} im Ziel ersetzen"), sub: replace_sub, on: q.replace.is_ok(), enabled: q.replace.is_ok() },
            ChoiceLook { icon: ChoiceIcon::Skip, title: format!("Diese {word} überspringen"), sub: format!("Die {word} {at} bleibt, wie sie ist"), on: q.replace.is_err(), enabled: true },
            ChoiceLook { icon: ChoiceIcon::Compare, title: "Beide vergleichen".into(), sub: "Größe und Datum nebeneinander, dann einzeln entscheiden".into(), on: j.compare, enabled: true },
        ];
        if j.compare {
            choices[0].on = false;
            choices[1].on = false;
        }
        let card = |title: String, s: &bitsfiles::Side| CardLook {
            icon: if s.kind == EntryKind::Folder { Ico::Folder } else { Ico::File },
            title,
            sub: s.name.shown.clone(),
            rows: vec![("Größe".into(), words::size(s.size)), ("Geändert".into(), words::date(s.modified))],
        };
        let to_title = self.letter_of(&q.target.path).map_or_else(|| "Im Ziel".to_string(), |(l, _)| format!("Im Ziel ({l}:)"));
        let from_title = self.letter_of(&q.source.path).map_or_else(|| "Neu".to_string(), |(l, _)| format!("Neu von {l}:"));
        let compare = j.compare.then(|| (card(to_title, &q.target), card(from_title, &q.source)));
        let side = |s: &bitsfiles::Side| self.thumb_of(s.kind, &s.name.shown, &s.path, s.modified, s.size);
        let pictures = if j.compare { (side(&q.target), side(&q.source)) } else { (None, None) };
        QuestionLook { text, compare, choices, for_all: j.for_all, pictures }
    }

    /// The note under the copy window when names meet on a file system without case (Kopieren.dc.html).
    pub fn meeting_note(&self) -> Option<String> {
        let j = self.shown_job()?;
        let q = j.question.as_ref()?;
        let Why::Meets { fstype } = &q.why else { return None };
        let target = self.letter_of(&q.target.path);
        let from = self.where_of(&q.source.path);
        let dir = q.target.path.parent();
        let names: Vec<String> = match j.progress.meetings.iter().find(|m| Some(m.dir.as_path()) == dir) {
            Some(m) => m.names.iter().map(|n| format!("„{}“", n.shown)).collect(),
            None => vec![format!("„{}“", q.source.name.shown), format!("„{}“", q.target.name.shown)],
        };
        let which = match target {
            Some((_, true)) => "Der Stick".to_string(),
            Some((l, false)) => format!("Das Laufwerk {l}:"),
            None => "Das Ziel".to_string(),
        };
        let listed = match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} und {last}", rest.join(", ")),
            _ => names.join(""),
        };
        Some(format!(
            "{}{} liegen {listed} nebeneinander. {which} ({}) kennt keinen Unterschied in der Schreibweise, darum treffen sie sich dort.",
            from[..1].to_uppercase(),
            &from[1..],
            words::fs_word(fstype)
        ))
    }
}

/// The question's choice proposed (Enter's, the first focused): none while both sides are compared.
pub fn proposed(q: &QuestionLook) -> Option<usize> {
    q.choices.iter().position(|c| c.on && c.icon != ChoiceIcon::Compare)
}

/// The parts of the question the keys walk, in the order shown.
fn question_parts(q: &QuestionLook) -> Vec<Hit> {
    let choices = q.choices.iter().enumerate().filter(|(_, c)| c.enabled).map(|(i, _)| Hit::Choice(i));
    choices.chain([Hit::ForAll, Hit::Button(Btn::Cancel)]).collect()
}

/// `5,8 von 17,0 MB`: the unit once when both have the same.
fn done_of(done: u64, total: u64) -> String {
    let (d, t) = (words::size(done), words::size(total));
    match (d.rsplit_once(' '), t.rsplit_once(' ')) {
        (Some((dn, du)), Some((_, tu))) if du == tu => format!("{dn} von {t}"),
        _ => format!("{d} von {t}"),
    }
}

#[cfg(test)]
#[path = "files_jobs_tests.rs"]
mod tests;
