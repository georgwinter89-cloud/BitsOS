//! The services' work off the desktop's loop (pick.rs reads the chosen file, pages.rs runs the converter): each
//! request runs on a thread of its own and its answers come back as whole frames, encoded there (a file of 12 MB is
//! 16 MB of base64 and JSON, which must not hold a frame of the desktop). Every request with an id ends in exactly
//! one last answer; a line that ends takes its requests with it (the dialog closes, the converter is killed).

use progwin::{Event, ToProg};
use smithay::reexports::calloop::LoopHandle;
use smithay::reexports::calloop::channel::{self, Event as Ch, Sender};

use crate::pwin::link::Link;
use crate::state::App;

/// An answer to request `id` of line `link`, as its frame; `last`: the request is done with it.
pub struct Back {
    pub link: u64,
    pub id: String,
    pub frame: Vec<u8>,
    pub last: bool,
}

/// `e` as the frame the program reads.
pub fn frame(e: Event) -> Vec<u8> {
    progwin::msg::encode(&ToProg::Event(e))
}

impl App {
    /// The way back to the loop (main starts it with the line's socket).
    pub fn pwin_work_start(&mut self, handle: &LoopHandle<'static, App>) {
        let (tx, rx) = channel::channel::<Back>();
        match handle.insert_source(rx, |ev, _, app: &mut App| {
            if let Ch::Msg(b) = ev {
                app.pwin_back(b);
            }
        }) {
            Ok(_) => self.pwin.work = Some(tx),
            Err(e) => crate::report::error("prog.work_unstarted", e.to_string()),
        }
    }

    /// Runs `job` on a thread named `name` with the way back; Err: why it does not run (no way back, no thread).
    pub(crate) fn pwin_spawn(&self, name: &str, job: impl FnOnce(Sender<Back>) + Send + 'static) -> Result<(), String> {
        let back = self.pwin.work.clone().ok_or("BitsOS hat für Programme gerade keinen Arbeitsfaden.")?;
        std::thread::Builder::new().name(name.into()).spawn(move || job(back)).map(drop).map_err(|e| format!("BitsOS konnte keinen Arbeitsfaden starten ({e})."))
    }

    /// An answer from a request's thread: it goes to its line; a page that is not the last waits there until the
    /// line took it before the next is made (`pwin_drained`).
    pub(crate) fn pwin_back(&mut self, b: Back) {
        let Some(l) = self.pwin.link_mut(b.link) else {
            return eprintln!("bitscomp: an answer to request {} of line {} is dropped: the line ended", b.id, b.link);
        };
        if let Some(j) = l.pages.as_mut().filter(|j| j.id == b.id) {
            if b.last {
                l.pages = None;
            } else {
                j.owed = true;
            }
        }
        self.pwin_send_frame(b.link, b.frame);
    }

    /// Request `id` of line `no` is not done, and why (German, for Georg through the program).
    pub(crate) fn pwin_refuse(&mut self, no: u64, id: String, why: String) {
        eprintln!("bitscomp: request {id} of line {no} refused: {why}");
        self.pwin_send(no, Event::Refused { id, why });
    }

    /// Line `no` took everything that waited for it: a converter waiting for that makes its next page.
    pub(crate) fn pwin_drained(&mut self, no: u64) {
        let Some(j) = self.pwin.link_mut(no).and_then(|l| l.pages.as_mut()).filter(|j| j.owed) else { return };
        j.owed = false;
        if j.credit.send(()).is_err() {
            eprintln!("bitscomp: the converter of request {} on line {no} ended before its last page", j.id);
        }
    }

    /// Line `l` ended: its open file dialogs close unanswered, its converter is killed.
    pub(crate) fn pwin_requests_end(&mut self, l: &mut Link) {
        let open: Vec<u64> = self.pwin.picks.iter().filter(|(_, q)| q.link == l.no).map(|(d, _)| *d).collect();
        for d in open {
            self.pwin.picks.remove(&d);
            self.dialogs.closed.push(d);
        }
        if let Some(j) = l.pages.take() {
            j.end();
        }
    }
}
