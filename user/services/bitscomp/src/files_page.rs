//! Wave 60: the compositor's side of the file view (`bitscomp page dateien`). The view runs in a process of its
//! own (files_proc: the engine, the jobs, the view's state and its keys and pointer through Wayland), so a slow
//! disk or a job that hangs never stops the desktop; bitscomp draws what the process sends (files_wire) over the
//! window's content, as it draws its other pages, and starts programs for it in the room its window is in. The
//! process meets bitscomp at `<wayland socket>.files`; SO_PEERCRED's pid must be a file view bitscomp started.
//! Nothing here reads a disk or waits: the socket is read when it has bytes, and written without blocking.

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, LoopHandle, Mode as Trigger, PostAction};

use crate::files_look::Look;
use crate::files_wire::{Frames, Geo, Out, ToDesk, ToView, frame};
use crate::page_kind::PageKind;
use crate::room::RoomKind;
use crate::state::App;

/// One file view's link and what it last sent.
pub struct Conn {
    stream: UnixStream,
    frames: Frames,
    out: Out,
    /// The drawing numbers last sent to it.
    sent: Option<Geo>,
    /// The library's index whose programs it was sent last (the index is swapped whole when it changes).
    programs: Option<std::sync::Arc<crate::library::Index>>,
    pub look: Option<Box<Look>>,
    /// Wave 61: the BitsOS look's, when the process shows that look.
    pub bits: Option<Box<crate::files_bits_look::BitsLook>>,
    /// Wave 62: a file dialog's own parts (files_dialog_look), beside its view's look.
    pub dialog: Option<Box<crate::files_dialog_look::DialogLook>>,
    /// Wave 63: the thumbnails the latest look names (files_thumbs).
    pub thumbs: crate::files_thumbs::Pics,
}

impl Conn {
    /// A link as `files_accept` keeps it, on `stream` (its read half and its write half are the same socket).
    fn on(stream: UnixStream) -> Conn {
        Conn { stream, frames: Frames::default(), out: Out::default(), sent: None, programs: None, look: None, bits: None, dialog: None, thumbs: Default::default() }
    }

    /// The same for a test's link.
    #[cfg(test)]
    pub(crate) fn for_test(stream: UnixStream) -> Conn {
        Conn::on(stream)
    }
}

#[derive(Default)]
pub struct FilesPages {
    pub socket: Option<PathBuf>,
    pub conns: HashMap<u32, Conn>,
    pub images: HashMap<u32, crate::files_render::Images>,
    /// Wave 62: the file dialogs running (files_dialog_desk).
    pub dialogs: Vec<crate::files_dialog_desk::Running>,
}

/// Wave 60: the file views' processes meet bitscomp here (no file view, no traffic); None: the file view cannot
/// show, which the log says.
pub fn open(handle: &LoopHandle<'static, App>, socket_name: &str) -> Option<PathBuf> {
    let p = crate::files_wire::socket_path(socket_name);
    let r = crate::rundir::listen(handle, &p, "files", App::files_accept);
    r.map(|()| p).map_err(|e| eprintln!("bitscomp: file view socket: {e} (the file view cannot show)")).ok()
}

impl FilesPages {
    /// bitscomp's end: the socket goes.
    pub fn close(&self) {
        if let Some(p) = &self.socket {
            crate::rundir::remove_if_there(p, "files.socket_unremoved");
        }
    }
}

/// The drawing numbers of the theme.
pub fn geo_of(t: &crate::theme::Theme) -> Geo {
    Geo {
        board: t.board,
        scale: t.scale,
        text_k: t.text_k,
        display: t.fonts.display.name().into(),
        ui: t.fonts.ui.name().into(),
        mono: t.fonts.mono.name().into(),
        dark: t.dark,
    }
}

/// The library's programs a file can be opened with: every program it starts, not bitscomp's own pages (no
/// command) and not Steam's games (they take no file).
pub fn programs_of(ix: &crate::library::Index) -> Vec<crate::files_wire::LibProgram> {
    use crate::library::Source;
    ix.entries
        .iter()
        .filter(|e| !e.exec.is_empty() && !matches!(e.source, Source::Builtin | Source::Steam(_)))
        .map(|e| crate::files_wire::LibProgram {
            id: e.id.clone(),
            name: e.name.clone(),
            argv: e.argv(),
            windows: matches!(e.source, Source::Wine),
            generic: e.generic.clone(),
            keywords: e.keywords.clone(),
            program: e.program_name().to_string(),
            mime_types: e.mime_types.clone(),
            desktop_ids: e.desktop_ids.clone(),
            file_exec: e.file_exec.clone(),
        })
        .collect()
}

/// The page word before the start of the BitsOS look (`bitscomp page dateien bitsos /data/home/1000`); a Windows
/// look's argv has none, so a session saved before wave 61 restores as it was.
pub const BITS_WORD: &str = "bitsos";

// A file view's process shows the look of the room its window was opened in: a Windows room's (Explorer's) or a
// BitsOS room's (Dolphin's, wave 61). One process, one engine, one view's state: the room kind is the look.

/// The program's name in the window title and the library, by the room's look.
pub fn name_in(room: RoomKind) -> &'static str {
    match room {
        RoomKind::Windows => crate::files_text::EXPLORER,
        RoomKind::BitsOs => crate::files_bits_text::FILES,
    }
}

/// What follows the folder's name in the title (Explorer's dash, the BitsOS draft's dot).
pub fn title_tail(room: RoomKind) -> &'static str {
    match room {
        RoomKind::Windows => " – Datei-Explorer",
        RoomKind::BitsOs => " · Dateien",
    }
}

/// The look and the start in the page's words after `dateien`: `bitsos [path]`, else the Windows look's start
/// (`pc` or a path; none: Dieser PC). The BitsOS look's start may be empty: the person's own folder.
pub fn look_of(rest: &[String]) -> (RoomKind, &str) {
    match rest {
        [w, more @ ..] if w == BITS_WORD => (RoomKind::BitsOs, more.first().map_or("", String::as_str)),
        _ => (RoomKind::Windows, rest.first().map_or(crate::files_proc::PC_WORD, String::as_str)),
    }
}

/// The file view's program: this bitscomp's page `dateien`, its look and where it begins (the Windows look: Dieser
/// PC, or a path as typed; the BitsOS look: the person's folder, or a path).
pub fn argv(look: RoomKind, start: Option<&str>) -> Vec<String> {
    let mut argv = crate::page_app::argv(crate::page_kind::FILES);
    match look {
        RoomKind::Windows => argv.push(start.unwrap_or(crate::files_proc::PC_WORD).to_string()),
        RoomKind::BitsOs => {
            argv.push(BITS_WORD.into());
            argv.extend(start.map(str::to_string));
        }
    }
    argv
}

impl App {
    /// Opens the file view as a program of the shown room, in that room's look: at Dieser PC or the person's
    /// folder, or at `start` (a path, its case kept: it travels in the argv, the address stays `dateien`). A drive
    /// path means nothing in a BitsOS room (real Linux paths there): a line says so.
    pub fn files_open(&mut self, start: Option<&str>, w: crate::address::Where, tile: Option<usize>) {
        let room = self.room();
        if room == RoomKind::BitsOs
            && let Some(s) = start.filter(|s| crate::room::drive_path(s))
        {
            return self.notice(crate::files_bits_text::no_letters(s));
        }
        eprintln!("bitscomp: file view ({room:?}) at {}", start.unwrap_or("its start"));
        self.open_program(argv(room, start), w, tile);
    }

    /// Enter in the desktop's address bar with place `at` (Georg 28.11.): when the window shown where a new tab
    /// would open (tile `tile`'s, else the focused one) is a linked file view, not a file dialog, that view goes
    /// there and no new one starts; false when none is shown.
    pub(crate) fn files_go(&mut self, at: &str, tile: Option<usize>) -> bool {
        let Some(pid) = self.shown_in(tile).and_then(|w| self.page_pid(&w)) else { return false };
        if !self.files.conns.contains_key(&pid) || self.files.dialogs.iter().any(|d| d.pid == pid) {
            return false;
        }
        self.files_send(pid, &ToView::Go(at.trim().into()));
        true
    }

    /// The thumbnails file view `pid`'s look names (a copy of the map; the pixels are shared).
    pub(crate) fn files_pics(&self, pid: u32) -> crate::files_thumbs::Pics {
        self.files.conns.get(&pid).map(|c| c.thumbs.clone()).unwrap_or_default()
    }

    /// The icons of "Anderes Programm wählen …"'s rows on screen, from bitscomp's own index by each row's id (the
    /// view process has no pixels; a program the index no longer has shows its letter).
    pub(crate) fn pick_icons(&self, look: Option<&crate::files_look::PickLook>) -> Vec<crate::library::Icon> {
        let Some(l) = look else { return Vec::new() };
        let of = |r: &crate::files_look::PickRow| self.library.entries.iter().find(|e| e.id == r.id).map_or_else(|| crate::library::Icon::Fallback(crate::library::letter(&r.name)), |e| e.icon.clone());
        l.rows.iter().map(of).collect()
    }

    /// A file view bitscomp started is a page of kind `Files` under the peer's pid; anyone else is turned away.
    fn files_accept(&mut self, handle: &LoopHandle<'static, App>, s: UnixStream) {
        let pid = crate::clients::peer_pid(&s);
        let Some(pid) = u32::try_from(pid).ok().filter(|p| self.page_kind_of(*p) == Some(PageKind::Files)) else {
            crate::report::warn("files.peer_refused", &format!("pid={pid}"));
            return;
        };
        if self.files.conns.contains_key(&pid) {
            crate::report::warn("files.peer_refused", &format!("pid={pid} second=1"));
            return;
        }
        let (read, write) = match s.set_nonblocking(true).and_then(|()| s.try_clone()) {
            Ok(w) => (s, w),
            Err(e) => return crate::report::error("files.peer_dropped", e),
        };
        let token = handle.insert_source(Generic::new(read, Interest::READ, Trigger::Level), move |_, r, app| {
            Ok(if app.files_read(pid, &mut &**r) { PostAction::Continue } else { PostAction::Remove })
        });
        if let Err(e) = token {
            return crate::report::error("files.peer_dropped", e);
        }
        self.files.conns.insert(pid, Conn::on(write));
        self.files_geo(pid);
        self.dialog_greet(pid);
    }

    /// What arrived from file view `pid`; false: the link ended (the window goes with its process).
    fn files_read(&mut self, pid: u32, r: &mut impl std::io::Read) -> bool {
        let Some(c) = self.files.conns.get_mut(&pid) else { return false };
        let open = match c.frames.fill(r) {
            Ok(open) => open,
            Err(e) => {
                crate::report::error("files.read_failed", format!("pid={pid} {e}"));
                false
            }
        };
        let mut msgs = Vec::new();
        while let Some(m) = c.frames.next::<ToDesk>() {
            msgs.push(m);
        }
        for m in msgs {
            match m {
                Ok(ToDesk::Look(l)) => {
                    if let Some(c) = self.files.conns.get_mut(&pid) {
                        let ids = crate::files_thumbs::ids_of(&l);
                        c.thumbs.retain(|id, _| ids.contains(id));
                        c.look = Some(l);
                    }
                    self.needs_frame = true;
                }
                Ok(ToDesk::Thumb(id, img)) => {
                    if let Some(c) = self.files.conns.get_mut(&pid) {
                        c.thumbs.insert(id, std::sync::Arc::new(img));
                    }
                }
                Ok(ToDesk::Start(argv)) => self.files_start(pid, argv),
                Ok(ToDesk::Bits(l)) => {
                    if let Some(c) = self.files.conns.get_mut(&pid) {
                        let ids = crate::files_thumbs::ids_of_bits(&l);
                        c.thumbs.retain(|id, _| ids.contains(id));
                        c.bits = Some(l);
                    }
                    self.needs_frame = true;
                }
                Ok(ToDesk::Dialog(l)) => {
                    if let Some(c) = self.files.conns.get_mut(&pid) {
                        c.dialog = Some(l);
                    }
                    self.needs_frame = true;
                }
                Ok(ToDesk::Answer(a)) => self.dialog_answered(pid, a),
                Err(e) => {
                    crate::report::error("files.bad_frame", format!("pid={pid} {e}"));
                    self.files_drop(pid);
                    return false;
                }
            }
        }
        if !open {
            self.files_drop(pid);
        }
        open
    }

    /// What the ended process `pid` still left on its link, read as if the link had woken bitscomp.
    fn files_read_last(&mut self, pid: u32) {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let Some(s) = self.files.conns.get(&pid).and_then(|c| c.stream.try_clone().ok()) else { return };
        // Only while it has bytes or its end to give: a helper the process left may still hold the link open.
        let ready = || {
            let mut fds = [PollFd::new(&s, PollFlags::IN)];
            poll(&mut fds, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })).is_ok_and(|n| n > 0)
        };
        while self.files.conns.contains_key(&pid) && ready() && self.files_read(pid, &mut &s) {}
    }

    fn files_drop(&mut self, pid: u32) {
        self.dialog_gone(pid);
        self.files.conns.remove(&pid);
        self.files.images.remove(&pid);
        self.needs_frame = true;
    }

    pub(crate) fn files_send(&mut self, pid: u32, m: &ToView) {
        let Some(c) = self.files.conns.get_mut(&pid) else { return };
        c.out.push(frame(m));
        if let Err(e) = c.out.flush(&mut c.stream) {
            crate::report::error("files.write_failed", format!("pid={pid} {e}"));
            self.files_drop(pid);
        }
    }

    /// The theme's drawing numbers and the library's programs to the view when they changed (and what waits from
    /// before goes on).
    fn files_geo(&mut self, pid: u32) {
        let g = geo_of(&self.theme);
        let library = self.library.clone();
        let Some(c) = self.files.conns.get_mut(&pid) else { return };
        let geo = (c.sent.as_ref() != Some(&g)).then(|| {
            c.sent = Some(g.clone());
            ToView::Geo(g)
        });
        let programs = c.programs.as_ref().is_none_or(|p| !std::sync::Arc::ptr_eq(p, &library)).then(|| {
            c.programs = Some(library.clone());
            ToView::Programs(programs_of(&library))
        });
        if geo.is_none() && programs.is_none() {
            if c.out.pending()
                && let Err(e) = c.out.flush(&mut c.stream)
            {
                crate::report::error("files.write_failed", format!("pid={pid} {e}"));
                self.files_drop(pid);
            }
            return;
        }
        // The drawing numbers first: the view lays nothing out before it has them.
        for m in [geo, programs].into_iter().flatten() {
            self.files_send(pid, &m);
        }
    }

    /// A program the view opens, started in the room the view's window is in (not the one shown now), in a tile
    /// of its own there.
    fn files_start(&mut self, pid: u32, argv: Vec<String>) {
        let Some(w) = self.all_windows().into_iter().find(|w| self.page_pid(w) == Some(pid)) else {
            return self.files_send(pid, &ToView::StartFailed("Das Fenster der Dateiansicht ist nicht mehr da.".into()));
        };
        let room = self.room_holding(&w).unwrap_or(self.desk.active);
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        eprintln!("bitscomp: file view {pid} opens {argv:?} in room {room}");
        match self.spawn_desktop(&refs) {
            Some(child) => self.pending_open.push(crate::room_place::PendingOpen { pid: child, target: None, room }),
            None => {
                let name = argv.first().map_or(String::new(), |a| a.rsplit('/').next().unwrap_or(a).to_string());
                self.files_send(pid, &ToView::StartFailed(format!("„{name}“ ließ sich nicht starten.")));
            }
        }
    }

    /// The open folder file view `pid` shows, as its look names it for the address bar.
    pub(crate) fn files_place(&self, pid: u32) -> Option<String> {
        self.files.conns.get(&pid)?.look.as_ref()?.place.clone()
    }

    /// What bitscomp's bars show as window `w`'s address: a file view's open folder (Georg 27.11.), else the
    /// window's own address (which the recent list and the session keep: `dateien` for a file view).
    pub(crate) fn shown_address_of(&self, w: &crate::win::Window) -> String {
        self.page_pid(w).and_then(|p| self.files_place(p)).unwrap_or_else(|| self.address_of(w))
    }

    pub(crate) fn page_kind_of(&self, pid: u32) -> Option<PageKind> {
        self.pages.by_pid.get(&pid).map(|s| s.kind)
    }

    /// The look file view `pid` sent and the layout it was made for; the theme's numbers go to it first.
    pub(crate) fn files_look(&mut self, pid: u32) -> Option<Box<Look>> {
        self.files_geo(pid);
        self.files.conns.get(&pid)?.look.clone()
    }

    /// A file dialog's own parts (None: the window is a file view, or the dialog sent none yet).
    pub(crate) fn files_dialog_look(&self, pid: u32) -> Option<Box<crate::files_dialog_look::DialogLook>> {
        self.files.conns.get(&pid)?.dialog.clone()
    }

    /// The same for a window of the BitsOS look.
    pub(crate) fn files_bits_look(&mut self, pid: u32) -> Option<Box<crate::files_bits_look::BitsLook>> {
        self.files_geo(pid);
        self.files.conns.get(&pid)?.bits.clone()
    }

    /// The images of file views whose process is gone are dropped with them, and a dialog whose process ended
    /// before its link opened ends "otherwise".
    pub(crate) fn files_reap(&mut self) {
        let alive: Vec<u32> = self.pages.by_pid.keys().copied().collect();
        // A dialog answers and ends at once: its end may be seen before its link is read, and the answer waits
        // there (Mini-PC 09.12.: every download in Brave was dropped). What it left is read before the link goes.
        let ended: Vec<u32> = self.files.conns.keys().filter(|p| !alive.contains(p)).copied().collect();
        for pid in ended {
            self.files_read_last(pid);
        }
        let dead: Vec<u32> = self.files.dialogs.iter().filter(|d| !alive.contains(&d.pid)).map(|d| d.pid).collect();
        for pid in dead {
            self.dialog_gone(pid);
        }
        self.files.conns.retain(|p, _| alive.contains(p));
        self.files.images.retain(|p, _| alive.contains(p));
    }
}

/// A cached image and what it was drawn from.
pub type Cached<K> = Option<(K, MemoryRenderBuffer)>;

#[cfg(test)]
#[path = "files_page_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "files_proc_tests.rs"]
pub(crate) mod proc_tests;
