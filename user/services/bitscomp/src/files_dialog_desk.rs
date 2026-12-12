//! Wave 62: the compositor's side of the file dialogs. A program's request (from the portal link, CONTRACTS
//! section 8, with its window and room already found) starts a file view process in dialog mode in that room's
//! look (`bitscomp page dateien dialog [bitsos]`); its link gets the request, its answer goes back to the portal
//! link. The dialog's window floats centred over its program's window and is modal for it: the program's window
//! stays drawn, a press on it raises the dialog, the keys stay with the dialog (`modal_hit`, `modal_focus`). The
//! dialog goes with its program's window (that window closed: answered "ended"), minimises with it, and is never
//! saved by the session, kept in the recent list or learnt as a program's window.

use crate::files_dialog::{Answer, Chosen, Request};
use crate::portal_ask::Answer as Reply;
use crate::files_wire::ToView;
use crate::layout::{Floating, Rect};
use crate::room::RoomKind;
use crate::state::App;
use crate::win::Window;

/// A dialog bitscomp started: the request's id (the portal link's), the dialog's process, the request it gets
/// when its link opens, its program's window and room, and whether its window came (it then carries `DialogOf`).
pub struct Running {
    pub id: u64,
    pub pid: u32,
    pub req: Request,
    pub parent: Window,
    pub room: usize,
    pub placed: bool,
}

/// Request ids of bitscomp's own dialogs (PK-F: the Programme page's "Aus Datei installieren"): the portal link
/// counts its requests from 1 and never reaches them; their answers stay in bitscomp.
pub const OWN_IDS: u64 = 1 << 48;

/// The portal link's answer of a dialog's.
pub fn reply_of(a: Answer) -> Reply {
    match a.chosen {
        Some(Chosen { paths, choices, current_filter }) => Reply::Chosen { paths, choices, filter: current_filter },
        None => Reply::Cancelled,
    }
}

/// The request the dialog's process gets for the portal link's `ask`; who asked is its window's app id.
pub fn request_of(ask: &crate::portal_link::Ask) -> Request {
    Request { id: ask.id, method: ask.method, title: ask.title.clone(), opts: ask.opts.clone(), program: crate::ctl::names(&ask.window).0 }
}

/// Marks a dialog's window (its program's window is `parent`).
pub struct DialogOf {
    pub parent: Window,
}

/// Whether `w` is a file dialog's window.
pub fn is_dialog(w: &Window) -> bool {
    w.user_data().get::<DialogOf>().is_some()
}

/// A dialog's argv as `argv` makes it (this bitscomp's `page dateien dialog`): never restarted by a session.
pub fn is_dialog_argv(argv: &[String]) -> bool {
    let page = crate::page_app::argv(crate::page_kind::FILES);
    argv.len() > page.len() && argv[..page.len()] == page[..] && argv[page.len()] == crate::files_proc::dialog::DIALOG_WORD
}

/// The dialog's program: this bitscomp's page `dateien` in dialog mode, in the room's look.
pub fn argv(look: RoomKind) -> Vec<String> {
    let mut a = crate::page_app::argv(crate::page_kind::FILES);
    a.push(crate::files_proc::dialog::DIALOG_WORD.into());
    if look == RoomKind::BitsOs {
        a.push(crate::files_page::BITS_WORD.into());
    }
    a
}

/// The dialog's frame over its program's frame `p` in the work area `area`: 4/5 of the program's size, at least
/// 960x600 logical px and at most the area less 32 on each side, centred over the program and kept reachable.
pub fn frame_over(p: Rect, area: Rect, header: i32) -> Rect {
    let margin = 32;
    let fit = |want: i32, min: i32, room: i32| want.max(min).min((room - 2 * margin).max(1));
    let (w, h) = (fit(p.w * 4 / 5, 960, area.w), fit(p.h * 4 / 5, 600, area.h));
    let r = Rect { x: p.x + (p.w - w) / 2, y: p.y + (p.h - h) / 2, w, h };
    crate::layout::clamp_float(r, area, header)
}

impl App {
    /// The portal link's new requests start their dialogs; the ones it closed end theirs (CONTRACTS section 8).
    pub fn dialog_turn(&mut self) {
        while let Some(ask) = self.dialogs.asks.pop_front() {
            let how = if ask.parented { "named by the program" } else { "found by its pid" };
            eprintln!("bitscomp: file dialog {}: its program's window {} ({how})", ask.id, crate::ctl::win_id(&ask.window));
            let req = request_of(&ask);
            self.dialog_open(req, ask.window, ask.room, ask.kind);
        }
        for id in std::mem::take(&mut self.dialogs.closed) {
            self.dialog_closed(id);
        }
    }

    /// Request `id`'s answer to the portal link (it answers portald and ends the request); a dialog that ends
    /// without the person's answer says why in the journal.
    pub(crate) fn dialog_reply(&mut self, id: u64, r: Reply) {
        match &r {
            Reply::Failed(why) => crate::report::warn("files.dialog_ended", &format!("id={id} why={}", svcevents::q(why))),
            Reply::Chosen { paths, .. } => eprintln!("bitscomp: file dialog {id}: {} chosen", paths.len()),
            Reply::Cancelled => eprintln!("bitscomp: file dialog {id}: cancelled"),
        }
        if id >= crate::pwin::pick::PWIN_IDS {
            return self.pwin_picked(id, r);
        }
        if id >= OWN_IDS {
            return self.prog_file_chosen(id, r);
        }
        self.dialog_answer(id, r);
    }

    /// Starts the dialog for request `req.id` of the program whose window is `parent` (in room `room`, whose
    /// kind is the look). A start that fails ends the request at once.
    pub(crate) fn dialog_open(&mut self, req: Request, parent: Window, room: usize, kind: RoomKind) {
        let id = req.id;
        let a = argv(kind);
        let refs: Vec<&str> = a.iter().map(String::as_str).collect();
        eprintln!("bitscomp: file dialog {id} ({kind:?}) for window {} in room {room}", crate::ctl::win_id(&parent));
        match self.spawn_desktop(&refs) {
            Some(pid) => self.files.dialogs.push(Running { id, pid, req, parent, room, placed: false }),
            None => self.dialog_reply(id, Reply::Failed("Der Dateidialog ließ sich nicht starten.".into())),
        }
    }

    /// The portal link ended request `id` (the program closed it, left the bus): the dialog ends unanswered.
    fn dialog_closed(&mut self, id: u64) {
        let Some(i) = self.files.dialogs.iter().position(|d| d.id == id) else { return };
        let d = self.files.dialogs.remove(i);
        self.files_send(d.pid, &ToView::Ended);
    }

    /// A file view's link opened: a dialog's gets its request.
    pub(crate) fn dialog_greet(&mut self, pid: u32) {
        if let Some(req) = self.files.dialogs.iter().find(|d| d.pid == pid).map(|d| d.req.clone()) {
            self.files_send(pid, &ToView::Dialog(Box::new(req)));
        }
    }

    /// Dialog process `pid` answered; the dialog is done (its process ends, its window with it).
    pub(crate) fn dialog_answered(&mut self, pid: u32, a: Answer) {
        let Some(i) = self.files.dialogs.iter().position(|d| d.pid == pid) else {
            return crate::report::warn("files.dialog_answer_unasked", &format!("pid={pid} id={}", a.id));
        };
        let d = self.files.dialogs.remove(i);
        if a.id != d.id {
            crate::report::warn("files.dialog_answer_mismatch", &format!("pid={pid} id={} asked={}", a.id, d.id));
        }
        self.dialog_reply(d.id, reply_of(a));
    }

    /// Dialog process `pid`'s link ended: a dialog that did not answer ends "otherwise".
    pub(crate) fn dialog_gone(&mut self, pid: u32) {
        if let Some(i) = self.files.dialogs.iter().position(|d| d.pid == pid) {
            let d = self.files.dialogs.remove(i);
            self.dialog_reply(d.id, Reply::Failed("Der Dateidialog endete ohne Antwort.".into()));
        }
    }

    /// Window `w` went: the dialogs of it end "otherwise" (their process is told to end).
    pub(crate) fn dialog_parent_gone(&mut self, w: &Window) {
        let (gone, keep): (Vec<Running>, Vec<Running>) = std::mem::take(&mut self.files.dialogs).into_iter().partition(|d| d.parent == *w);
        self.files.dialogs = keep;
        for d in gone {
            self.files_send(d.pid, &ToView::Ended);
            self.dialog_reply(d.id, Reply::Failed("Das Fenster des Programms ist zu.".into()));
        }
    }

    /// A new window that is a dialog's: it floats centred over its program's window, focused (Chromium needs the
    /// keys at once), in the program's room. False: not a dialog's window.
    pub(crate) fn dialog_place(&mut self, w: &Window) -> bool {
        let pid = self.pid_of(w).max(0) as u32;
        let Some(i) = self.files.dialogs.iter().position(|d| d.pid == pid && !d.placed) else { return false };
        let (id, parent, room) = (self.files.dialogs[i].id, self.files.dialogs[i].parent.clone(), self.files.dialogs[i].room);
        self.files.dialogs[i].placed = true;
        w.user_data().insert_if_missing(|| DialogOf { parent: parent.clone() });
        let shown = room == self.desk.active || room >= self.ws_count();
        let pframe = self.placements().into_iter().find(|p| p.win == parent && p.visible).map(|p| p.frame);
        let area = self.area_full();
        if pframe.is_none() {
            eprintln!("bitscomp: file dialog {id}: its program's window is not shown here, the dialog is centred on the screen");
        }
        let rect = frame_over(pframe.unwrap_or(area), area, self.theme.header_height);
        let ws = if shown { &mut self.ws } else { &mut self.desk.parked[room] };
        ws.floating.push(Floating { win: w.clone(), rect, restore: None });
        ws.focus_window(w);
        if !shown {
            self.space.unmap_elem(w);
        }
        self.layout_dirty = true;
        true
    }

    /// The dialog window open over `w` (while it is there, answered or not; the dialog of a dialog's program
    /// comes first: the topmost holds the keys).
    pub(crate) fn dialog_over(&self, w: &Window) -> Option<Window> {
        let all = self.all_windows();
        let mut over: Option<Window> = None;
        let mut at = w.clone();
        while let Some(d) = all.iter().find(|c| self.dialog_parent(c).as_ref() == Some(&at)).cloned() {
            if over.as_ref() == Some(&d) || d == *w {
                break;
            }
            over = Some(d.clone());
            at = d;
        }
        over
    }

    /// A dialog window's program window (the file dialogs' own relation; xdg's parent is the program's own).
    pub(crate) fn dialog_parent(&self, w: &Window) -> Option<Window> {
        w.user_data().get::<DialogOf>().map(|d| d.parent.clone())
    }

    /// The press or the pointer over a window with a dialog open goes to the dialog: the program's window takes
    /// no input meanwhile (it stays drawn).
    pub(crate) fn modal_hit(&self, h: crate::wm::Hit) -> crate::wm::Hit {
        use crate::wm::Hit;
        let w = match &h {
            Hit::Surface(s, _) => self.window_of_surface(s),
            Hit::Deco(w, _, _) => Some(w.clone()),
            _ => None,
        };
        match w.filter(|w| self.dialog_over(w).is_some()) {
            Some(w) => match self.ws.find(&w) {
                Some(place) => Hit::Deco(w, place, crate::zones::Part::Modal),
                None => Hit::Nothing,
            },
            None => h,
        }
    }

    /// The keys: a window with a dialog open passes the focus to its dialog.
    pub(crate) fn modal_focus(&mut self) {
        if let Some(d) = self.ws.focused().cloned().and_then(|w| self.dialog_over(&w))
            && self.ws.find(&d).is_some()
        {
            self.ws.focus_window(&d);
        }
    }

    /// A press on a window with a dialog open raises the dialog.
    pub(crate) fn modal_press(&mut self, w: &Window) {
        if let Some(d) = self.dialog_over(w)
            && self.ws.find(&d).is_some()
        {
            self.ws.focus_window(&d);
            self.layout_dirty = true;
        }
    }
}

#[cfg(test)]
#[path = "files_dialog_desk_tests.rs"]
pub(crate) mod tests;
