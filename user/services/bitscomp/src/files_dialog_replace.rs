//! Wave 62: "ersetzen?" in the file dialog. A name that exists is asked for in the look's words (each name of
//! SaveFiles one after the other); Ja on every one puts the old files into the Papierkorb with the view's own
//! delete job (the engine's `Op::Delete`, as the file view deletes) and answers only once that job is done, so the
//! program writes over nothing. Nein, Esc or the window's close answer nothing and touch nothing. Where there is
//! no Papierkorb (a FAT stick) the engine's line says so and the dialog stays: nothing is destroyed, the person
//! picks another place or name.

use bitsfiles::{End, Op, Outcome};

use crate::files_model::{Cmd, View};

/// The line when a delete left names without saying why (the engine's own line comes first where it has one).
const NOT_REPLACED: &str = "Die vorhandene Datei wurde nicht ersetzt.";

impl View {
    /// The question's answer for the name asked now.
    pub fn dialog_replace_answer(&mut self, yes: bool) -> Vec<Cmd> {
        let job = self.next_job;
        let d = self.dlg_mut();
        let Some(mut r) = d.replace.take() else { return Vec::new() };
        if !yes {
            return Vec::new();
        }
        if !r.asked.is_empty() {
            let now = r.asked.remove(0);
            r.yes.push(now);
        }
        r.focus_no = None;
        if !r.asked.is_empty() {
            d.replace = Some(r);
            return Vec::new();
        }
        let answer = d.chosen(&r.targets);
        d.trashing = Some((job, answer));
        self.start_job(Op::Delete { paths: r.yes })
    }

    /// Job `id` ended: when it is the dialog's trash job, the answer goes (everything went into the Papierkorb)
    /// or the engine's lines are said and the dialog stays. None: another job (the view's own).
    pub fn dialog_replaced(&mut self, id: u64, o: &Outcome) -> Option<Vec<Cmd>> {
        let d = self.dialog.as_deref_mut()?;
        if d.trashing.as_ref().is_none_or(|(j, _)| *j != id) {
            return None;
        }
        let (_, answer) = d.trashing.take()?;
        self.jobs.retain(|j| j.id != id);
        if o.end == End::Done && o.report.forever.is_empty() && o.report.left_out.is_empty() {
            return Some(d.answer_once(answer));
        }
        let mut lines: Vec<String> = Vec::new();
        if let End::Failed(e) = &o.end {
            lines.push(e.kind.to_string());
        }
        lines.extend(o.report.left_out.iter().map(|e| e.kind.to_string()));
        if lines.is_empty() {
            lines.push(NOT_REPLACED.into());
        }
        self.note = Some(lines.join(" "));
        Some(self.refresh())
    }
}
