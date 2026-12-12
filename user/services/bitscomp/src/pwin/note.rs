//! A program's notification (Georg 08.12.: "Ja, über die Fensterverbindung"): a judged program, its window's line
//! or its service's, sends a title and a short text (progwin::svc, bounded); the desktop shows it the way it says
//! its own things, in the notice line under the address bar (`desk::notice_from`), with the program's name from its
//! `.desktop` file before it, never a sender of the program's words. It never covers a notice of the desktop's own
//! (it follows it). A click on it brings the program's window to the front, or starts the program when it has none.

use progwin::Note;

use crate::address::Where;
use crate::desk::Spot;
use crate::state::App;

/// The program a notification is of: its window's id and its library entry's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct To {
    pub window: String,
    pub entry: String,
}

/// The notice line's words: the program's name (its entry's), then its title and text.
pub fn words(name: &str, n: &Note) -> String {
    if n.text.is_empty() { format!("„{name}“: {}", n.title) } else { format!("„{name}“: {} – {}", n.title, n.text) }
}

impl App {
    /// Line `no`'s notification (the line is past its hello, so it names its program).
    pub(crate) fn pwin_notify(&mut self, no: u64, n: Note) {
        let Some(a) = self.pwin.link(no).and_then(|l| l.program()).cloned() else { return };
        eprintln!("bitscomp: program window {}: a notification", a.window);
        self.notice_from(words(&a.name, &n), To { window: a.window, entry: a.entry });
    }

    /// The program's notification under (x, y), when one shows there.
    pub(crate) fn notice_spot(&self, x: f64, y: f64) -> Option<Spot> {
        let n = self.desk.notice.as_ref().filter(|n| n.from.is_some())?;
        crate::chrome_render::notice_rect(&self.chrome(), &self.theme, &n.text).contains(x, y).then_some(Spot::Notice)
    }

    /// A click on a program's notification: its window to the front (its room shown, out of the minimised ones),
    /// else the program started by its library entry; the notification goes.
    pub(crate) fn pwin_note_click(&mut self) {
        let Some(to) = self.desk.notice.take_if(|n| n.from.is_some()).and_then(|n| n.from) else { return };
        self.needs_frame = true;
        match self.pwin_shown(&to.window) {
            Some(w) => self.sys_show_window(&w),
            None => self.library_start(&to.entry, Where::Tab),
        }
    }
}
