//! Wave 61: "Endgültig löschen?" (Georg 27.11.). A delete goes only into the Papierkorb; the names on a drive
//! without one (/tmp) come back from the engine untouched (`Report::forever`), and the copy window asks for them
//! with Explorer's words, as Explorer asks for a drive without a recycle bin: Ja deletes them for good
//! (`Op::DeleteForever`), Nein, Esc or the window's end delete nothing. It is modal and dims the view while it
//! asks, as the copy question does. Nein is proposed and focused from the start (Georg 28.11.: Enter takes
//! "Nein", so a held or hasty Enter deletes nothing); Tab and the arrows walk Ja and Nein, Enter and Leertaste act
//! on the one focused.

use std::path::PathBuf;

use smithay::input::keyboard::Keysym as K;

use crate::files_jobs::JobView;
use crate::files_look::{Btn, CopyLook, Hit};
use crate::files_model::{Cmd, View};
use crate::files_text as words;

/// The two answers in the order shown.
const PARTS: [Btn; 2] = [Btn::Yes, Btn::No];

impl View {
    /// The copy window's look while it asks for `j.forever`, with the engine's line why no Papierkorb is there
    /// (`j.end`).
    pub(crate) fn forever_look(&self, j: &JobView) -> CopyLook {
        let n = j.forever.len();
        let ask = match j.forever.as_slice() {
            [one] => format!("Möchten Sie „{}“ wirklich endgültig löschen?", bitsfiles::shown_file(one)),
            _ => format!("Möchten Sie diese {} wirklich endgültig löschen?", words::elements(n)),
        };
        let from_to = j.from.as_ref().map(|f| self.place_line("aus ", f)).unwrap_or_default();
        let lines = std::iter::once(ask).chain(j.end.iter().flatten().cloned()).collect();
        CopyLook {
            title: "Endgültig löschen?".into(),
            state: "wartet".into(),
            waits: true,
            from_to,
            fraction: 0.0,
            left: String::new(),
            right: String::new(),
            question: None,
            lines,
            buttons: vec![(Btn::Yes, "Ja".into()), (Btn::No, "Nein".into())],
            focus: j.focus,
        }
    }

    /// The question for the names a delete left (`paths`, on a drive without a Papierkorb, `why` it has none).
    pub(crate) fn ask_forever(&mut self, at: usize, j: JobView, paths: Vec<PathBuf>, why: Vec<String>) {
        self.jobs.insert(at, JobView { forever: paths, end: Some(why), shown: true, question: None, focus: Some(Hit::Button(Btn::No)), ..j });
    }

    /// The question's answer: only Ja deletes, and only what it asked for.
    pub(crate) fn forever_hit(&mut self, b: Btn) -> Vec<Cmd> {
        let Some(i) = self.forever_at() else { return Vec::new() };
        match b {
            Btn::Yes => {
                let paths = std::mem::take(&mut self.jobs.remove(i).forever);
                self.start_job(bitsfiles::Op::DeleteForever { paths })
            }
            Btn::No | Btn::Close | Btn::Cancel => {
                self.jobs.remove(i);
                Vec::new()
            }
            Btn::Pause | Btn::Resume | Btn::Ok => Vec::new(),
        }
    }

    /// The keys while it asks: nothing reaches the view behind it. With two answers every step goes to the other.
    pub(crate) fn forever_key(&mut self, sym: K) -> Vec<Cmd> {
        let Some(i) = self.forever_at() else { return Vec::new() };
        let j = &mut self.jobs[i];
        let now = match j.focus {
            Some(Hit::Button(b)) if PARTS.contains(&b) => b,
            _ => Btn::No,
        };
        match sym {
            K::Escape => self.forever_hit(Btn::No),
            K::Return | K::KP_Enter | K::space => self.forever_hit(now),
            K::Tab | K::ISO_Left_Tab | K::Left | K::Right | K::Up | K::Down | K::KP_Left | K::KP_Right | K::KP_Up | K::KP_Down => {
                j.focus = Some(Hit::Button(if now == Btn::Yes { Btn::No } else { Btn::Yes }));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Whether the copy window asks something now, or (wave 62) the file dialog asks "ersetzen?" (the view
    /// behind it is dimmed and takes no key).
    pub fn asks(&self) -> bool {
        self.shown_job().is_some_and(|j| j.question.is_some() || j.asks_forever()) || self.dialog.as_ref().is_some_and(|d| d.replace.is_some())
    }

    /// Where the job whose window asks "Endgültig löschen?" stands in `jobs`: the shown one, when it asks that.
    fn forever_at(&self) -> Option<usize> {
        self.shown_at().filter(|&i| self.jobs[i].asks_forever())
    }
}

#[cfg(test)]
#[path = "files_forever_tests.rs"]
mod tests;
