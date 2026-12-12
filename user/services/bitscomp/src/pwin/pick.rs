//! A file Georg picks for a program (Georg 08.12.: "Dateiauswahl von BitsOS"): a judged program asks with a title
//! and the kinds it takes (progwin::svc::Pick); BitsOS opens its own file dialog, the one portald's programs get
//! (files_dialog_desk), over the program's window, only while that window has Georg's keys (the dialog takes them,
//! so keys he types elsewhere never answer it), and only his real keyboard and mouse reach it (injected input,
//! MCP's or the control socket's, is dropped before it gets there). The program gets the chosen file's name
//! and bytes over its line and nothing else: no path it could open, nothing of the folders. The file is read off
//! the loop, and only when it is the kind the program takes (by its first bytes) and no larger than it said and
//! one frame carries (`svc::MAX_FILE`). Abbrechen answers `cancelled`; a dialog that ends otherwise `refused`.

use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use progwin::svc::{self, Kind, Pick};
use progwin::Event;

use crate::input::{InputEvent, Origin};
use crate::portal_ask::{Answer as Reply, Filter, Method, Opts};
use crate::pwin::work::{Back, frame};
use crate::state::App;
use crate::win::Window;

/// The dialog ids of programs' picks: a range of bitscomp's own (`files_dialog_desk::OWN_IDS`) that the Programme
/// page's own count never reaches; their answers come here.
pub const PWIN_IDS: u64 = crate::files_dialog_desk::OWN_IDS + (1 << 40);

/// A pick whose dialog is open: the line, the program's request id, what it takes, and its window.
pub struct Asked {
    pub link: u64,
    pub id: String,
    pub kinds: Vec<Kind>,
    pub max: u64,
    pub window: String,
}

/// The dialog's options: open one file, listed by the kinds' names (the content decides, `read`).
pub fn opts(kinds: &[Kind]) -> Opts {
    let rules = kinds.iter().flat_map(|k| k.globs()).map(|g| (0, g.to_string())).collect();
    let filter = Filter { name: svc::kinds_words(kinds), rules };
    Opts {
        accept_label: Some("Auswählen".into()),
        modal: true,
        multiple: false,
        directory: false,
        filters: vec![filter.clone()],
        current_filter: Some(filter),
        choices: Vec::new(),
        current_name: None,
        current_folder: None,
        current_file: None,
        files: Vec::new(),
    }
}

/// The chosen file's name and bytes when it is one of `kinds` and at most `max` bytes; else why not (German).
pub fn read(path: &Path, kinds: &[Kind], max: u64) -> Result<(String, Kind, Vec<u8>), String> {
    let name = path.file_name().and_then(|n| n.to_str()).ok_or("Der Name der Datei ist kein gültiger Text.")?.to_string();
    // Non-blocking: a pipe of that name gives no bytes rather than holding the read.
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).map_err(|e| format!("„{name}“ ließ sich nicht öffnen ({e})."))?;
    let m = f.metadata().map_err(|e| format!("„{name}“ ließ sich nicht lesen ({e})."))?;
    if !m.is_file() {
        return Err(format!("„{name}“ ist keine gewöhnliche Datei."));
    }
    let too_big = || format!("„{name}“ ist größer als {}, die das Programm annimmt.", crate::programme_text::bytes(max));
    if m.len() > max {
        return Err(too_big());
    }
    let mut bytes = Vec::with_capacity(m.len() as usize);
    f.take(max + 1).read_to_end(&mut bytes).map_err(|e| format!("„{name}“ ließ sich nicht lesen ({e})."))?;
    if bytes.len() as u64 > max {
        return Err(too_big());
    }
    match Kind::of(&bytes) {
        Some(k) if kinds.contains(&k) => Ok((name, k, bytes)),
        _ => Err(format!("„{name}“ ist kein {}.", svc::kinds_words(kinds))),
    }
}

impl App {
    /// Line `no` asks for a file: the dialog opens over its program's window, one per program at a time.
    pub(crate) fn pwin_pick(&mut self, no: u64, p: Pick) {
        if let Err(why) = svc::pick(&p) {
            return self.pwin_refuse(no, p.id, why);
        }
        let Some(a) = self.pwin.link(no).and_then(|l| l.program()).cloned() else { return };
        if self.pwin.picks.values().any(|q| q.window == a.window) {
            return self.pwin_refuse(no, p.id, format!("Für „{}“ ist schon eine Dateiauswahl offen.", a.name));
        }
        let Some(w) = self.pwin_shown(&a.window) else {
            return self.pwin_refuse(no, p.id, format!("Die Dateiauswahl braucht das offene Fenster von „{}“.", a.name));
        };
        // The dialog takes the keys: opened while Georg types elsewhere, his next Enter could choose a file for it.
        if !self.pwin_holds_keys(&w) {
            return self.pwin_refuse(no, p.id, format!("Die Dateiauswahl öffnet sich, wenn das Fenster von „{}“ vorn ist.", a.name));
        }
        let room = self.room_holding(&w).unwrap_or(self.desk.active);
        self.pwin.next_pick += 1;
        let d = PWIN_IDS + self.pwin.next_pick;
        let req = crate::files_dialog::Request { id: d, method: Method::OpenFile, title: p.title.clone(), opts: opts(&p.kinds), program: a.name.clone() };
        eprintln!("bitscomp: program window {}: file dialog {d} for request {}", a.window, p.id);
        // Kept before the dialog starts: a start that fails answers at once.
        self.pwin.picks.insert(d, Asked { link: no, id: p.id, kinds: p.kinds, max: p.max_bytes, window: a.window });
        let kind = self.room_kind(room);
        self.dialog_open(req, w, room, kind);
    }

    /// The dialog `d` of a program's pick answered: a chosen file is read off the loop and sent, a cancel says so.
    pub(crate) fn pwin_picked(&mut self, d: u64, r: Reply) {
        let Some(q) = self.pwin.picks.remove(&d) else {
            return crate::report::warn("prog.pick_unasked", &format!("dialog={d}"));
        };
        let path = match r {
            Reply::Cancelled => return self.pwin_send(q.link, Event::Cancelled { id: q.id }),
            Reply::Failed(why) => return self.pwin_refuse(q.link, q.id, why),
            Reply::Chosen { paths, .. } => match paths.into_iter().next() {
                Some(p) => p,
                None => return self.pwin_refuse(q.link, q.id, "Der Dateidialog nannte keine Datei.".into()),
            },
        };
        let (link, id) = (q.link, q.id.clone());
        let job = move |back: smithay::reexports::calloop::channel::Sender<Back>| {
            let e = match read(&path, &q.kinds, q.max) {
                Ok((name, kind, bytes)) => Event::Picked { id: q.id.clone(), name, kind, bytes: progwin::svc::base64(&bytes) },
                Err(why) => Event::Refused { id: q.id.clone(), why },
            };
            crate::report::receiver_may_be_gone(back.send(Back { link: q.link, id: q.id, frame: frame(e), last: true }));
        };
        if let Err(why) = self.pwin_spawn("bitscomp-progpick", job) {
            self.pwin_refuse(link, id, why);
        }
    }

    /// Whether `ev` of `origin` must not reach a program's file dialog: injected presses and keys aimed at one
    /// (the focused window for keys, the one under the pointer for buttons) are dropped, so only Georg answers it.
    pub(crate) fn pwin_pick_drops(&self, origin: Origin, ev: &InputEvent) -> bool {
        if origin == Origin::Physical || self.pwin.picks.is_empty() {
            return false;
        }
        let target = match ev {
            InputEvent::Key { pressed: true, .. } => self.ws.focused().cloned(),
            InputEvent::Button { pressed: true, .. } => match self.hit(self.pointer) {
                crate::wm::Hit::Surface(s, _) => self.window_of_surface(&s),
                crate::wm::Hit::Deco(w, ..) => Some(w),
                _ => None,
            },
            _ => return false,
        };
        let drops = target.is_some_and(|w| self.pwin_pick_dialog(&w));
        if drops {
            eprintln!("bitscomp: injected input to a program's file dialog is dropped");
        }
        drops
    }

    /// Whether Georg's keys go to program window `w` now: the keyboard is its window's (or a dialog's over it), and
    /// the assistant's input line, which gives the keys up to any window that takes the focus, does not hold them.
    pub(crate) fn pwin_holds_keys(&self, w: &Window) -> bool {
        let Some(keys) = self.seat.get_keyboard().and_then(|k| k.current_focus()) else { return false };
        let holder = self.dialog_over(w).unwrap_or_else(|| w.clone());
        !self.assist_takes_keys() && holder.surface().as_ref() == Some(&keys)
    }

    /// Whether `w` is the dialog of a program's pick.
    fn pwin_pick_dialog(&self, w: &Window) -> bool {
        let pid = self.pid_of(w).max(0) as u32;
        self.files.dialogs.iter().any(|d| d.id >= PWIN_IDS && d.pid == pid)
    }
}
