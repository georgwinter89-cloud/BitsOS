//! The program windows' socket, `<wayland socket>.prog` in the session's run folder. A peer is judged (judge.rs)
//! the moment it is accepted, before a byte of it is read: refused, it gets one `bye` with the reason and the
//! line ends. Accepted, its first message must be the hello naming a window its `.desktop` file allows; then
//! bitscomp opens that window (`bitscomp page program ID APP_ID TITLE`) and keeps the program's look. A program's
//! service (its entry's `X-BitsOS-Serve`) says `serve` instead of hello: its line has no window, only the desktop's
//! services and the questions to the AI. Either line may ask the AI (ask.rs). A broken frame or message, an unknown
//! version, a look or patch that does not hold end the line with a plain reason, which the program gets as `bye` and
//! Georg sees in the desktop's notice line; the window closes with its line; a line that ends takes its open file
//! dialog and its converter with it.
//! Nothing here waits: the socket is read when it has bytes, and written when it takes them; what a busy program
//! did not take yet goes on when its socket takes more (as libwayland-server flushes a client), and a program that
//! takes nothing while more than a frame's worth waits for it is ended, so bitscomp never holds without bound. The
//! other way alike: while the requests waiting for the assistant are past their bound (assist_client's `BACKLOG`),
//! no program's line is read on (`held`); each goes on when the assistant has taken them.

use std::io::Read;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use progwin::frame::{Frames, MAX_FRAME, Out};
use progwin::line::{Change, Line};
use progwin::{Event, ToProg};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, LoopHandle, Mode as Trigger, PostAction, RegistrationToken};

use crate::pwin::judge::{Allowed, Judged};
use crate::pwin::page::Win;
use crate::state::App;

/// The socket's name beside the Wayland socket `socket_name` in the run folder `dir` (as files_wire's `.files`);
/// progwin's client finds it there by the session's environment (`progwin::client::socket_path`).
pub fn socket_path(dir: &Path, socket_name: &str) -> PathBuf {
    dir.join(format!("{socket_name}.prog"))
}

/// One program's line.
pub struct Link {
    pub no: u64,
    stream: UnixStream,
    frames: Frames,
    out: Out,
    pub line: Line,
    pub judged: Judged,
    /// The window it opened (after its hello).
    pub shown: Option<Allowed>,
    /// The window whose service it is (after the service's hello; such a line opens no window).
    pub serves: Option<Allowed>,
    /// Its PDF being made into pictures (pages.rs; one at a time).
    pub pages: Option<crate::pwin::pages::Job>,
    pub win: Win,
    /// The loop its socket is read on (none for a line a test made by hand).
    handle: Option<LoopHandle<'static, App>>,
    /// The watch for its socket having bytes.
    reading: Option<RegistrationToken>,
    /// Not read on while the assistant's backlog is past its bound: a whole frame waits, the watch is off.
    pub held: bool,
    /// The watch for its socket taking more, while output waits.
    writing: Option<RegistrationToken>,
}

/// Listens for programs; None: no program window can open this session, which the log says.
pub fn open(handle: &LoopHandle<'static, App>, socket_name: &str) -> Option<PathBuf> {
    let p = socket_path(&crate::rundir::dir(), socket_name);
    let r = crate::rundir::listen(handle, &p, "prog", App::pwin_accept);
    r.map(|()| p).map_err(|e| eprintln!("bitscomp: program window socket: {e} (no program window can open)")).ok()
}

/// The program's argv of window `a`: this bitscomp's page `program` with the window's id, app id and title.
pub fn argv(a: &Allowed) -> Vec<String> {
    let mut v = crate::page_start::argv(crate::pwin::WORD);
    v.extend([a.window.clone(), a.entry.clone(), a.name.clone()]);
    v
}

impl Link {
    /// The window the line belongs to: the one it opened, or the one whose service it is.
    pub fn program(&self) -> Option<&Allowed> {
        self.shown.as_ref().or(self.serves.as_ref())
    }
}

/// The name of a program in Georg's words: its window's title, else its file's name.
fn name_of(l: &Link) -> String {
    l.program().map(|a| a.name.clone()).unwrap_or_else(|| l.judged.exe.rsplit('/').next().unwrap_or(&l.judged.exe).to_string())
}

/// How a line ends. `Lost`: the line broke (the words are Georg's); `Rule`: the program sent what a line does not
/// take (the reason is the program's and the log's, Georg reads `RULE`).
pub enum End {
    Clean,
    Lost(String),
    Rule(String),
}

/// What Georg reads when a program broke the line's rules.
pub const RULE: &str = "es schickte etwas, das ein Programmfenster nicht annimmt";
/// What Georg reads when a program took nothing while more than a frame's worth waited for it.
pub const STUCK: &str = "es nimmt nichts mehr an";

impl crate::pwin::Pwin {
    /// bitscomp's end: the socket goes.
    pub fn close(&self) {
        if let Some(p) = &self.socket {
            crate::rundir::remove_if_there(p, "prog.socket_unremoved");
        }
    }
}

impl App {
    fn pwin_accept(&mut self, handle: &LoopHandle<'static, App>, s: UnixStream) {
        let verdict = crate::pwin::judge::judge(crate::clients::peer_cred(&s), crate::drop_root::euid(), crate::clients::peer_label(&s).as_deref(), usys::label::on_disk, &self.library);
        self.pwin_link(handle, s, verdict);
    }

    /// A judged peer: refused, it gets the reason and nothing of it is read; accepted, its line is read from now.
    pub(crate) fn pwin_link(&mut self, handle: &LoopHandle<'static, App>, s: UnixStream, verdict: Result<Judged, String>) -> Option<u64> {
        let j = match verdict {
            Ok(j) => j,
            Err(why) => {
                crate::report::warn("prog.peer_refused", &format!("why={}", svcevents::q(&why)));
                refuse(s, &why);
                return None;
            }
        };
        let (read, write) = match s.set_nonblocking(true).and_then(|()| s.try_clone()) {
            Ok(w) => (s, w),
            Err(e) => {
                crate::report::error("prog.peer_dropped", e);
                return None;
            }
        };
        let no = self.pwin_add(write, j);
        let token = handle.insert_source(Generic::new(read, Interest::READ, Trigger::Level), move |_, r, app| {
            Ok(if app.pwin_read(no, &mut &**r) { PostAction::Continue } else { PostAction::Remove })
        });
        let token = match token {
            Ok(t) => t,
            Err(e) => {
                crate::report::error("prog.peer_dropped", e);
                self.pwin.links.retain(|l| l.no != no);
                return None;
            }
        };
        if let Some(l) = self.pwin.link_mut(no) {
            l.handle = Some(handle.clone());
            l.reading = Some(token);
        }
        Some(no)
    }

    /// The line of an accepted program, its number.
    pub(crate) fn pwin_add(&mut self, stream: UnixStream, judged: Judged) -> u64 {
        self.pwin.next += 1;
        let no = self.pwin.next;
        eprintln!("bitscomp: program {} (pid {}) linked as {no}", judged.exe, judged.pid);
        let l = Link { no, stream, frames: Frames::default(), out: Out::default(), line: Line::default(), judged, shown: None, serves: None, pages: None, win: Win::default(), handle: None, reading: None, held: false, writing: None };
        self.pwin.links.push(l);
        no
    }

    /// What arrived on line `no`; false: the line ended.
    fn pwin_read(&mut self, no: u64, r: &mut impl Read) -> bool {
        let (open, argv) = self.pwin_feed(no, r);
        open && self.pwin_open(no, argv)
    }

    /// Opens the window the hello of line `no` asked for (`argv`, when one came); false: it could not, the line ended.
    fn pwin_open(&mut self, no: u64, argv: Option<Vec<String>>) -> bool {
        let Some(argv) = argv else { return true };
        if let Some(pid) = self.open_program(argv, crate::address::Where::Tab, None) {
            eprintln!("bitscomp: program window of line {no} is pid {pid}");
            return true;
        }
        self.pwin_end(no, End::Lost("sein Fenster ließ sich nicht öffnen".into()));
        false
    }

    /// Reads what line `no` has (the reading half of `pwin_read`): whether it is still open, and the argv of the
    /// window to open when the hello came.
    pub(crate) fn pwin_feed(&mut self, no: u64, r: &mut impl Read) -> (bool, Option<Vec<String>>) {
        let Some(l) = self.pwin.link_mut(no) else { return (false, None) };
        if l.held {
            return (true, None);
        }
        let open = match l.frames.fill(r) {
            Ok(open) => open,
            Err(e) => {
                self.pwin_end(no, End::Lost(format!("die Verbindung brach ab ({e})")));
                return (false, None);
            }
        };
        let (taken, window) = self.pwin_take_all(no);
        if !taken {
            return (false, None);
        }
        if self.pwin.link(no).is_some_and(|l| l.held) {
            // An end it read comes again when its watch is on again.
            return (true, window);
        }
        if !open {
            let mid = self.pwin.link(no).is_some_and(|l| l.frames.unread() > 0);
            self.pwin_end(no, if mid { End::Lost("es endete mitten in einer Nachricht".into()) } else { End::Clean });
            return (false, None);
        }
        (true, window)
    }

    /// Takes the whole frames line `no` has read, until the assistant's backlog is past its bound (the line is held
    /// then): whether the line is still open, and the argv of the window to open when the hello came.
    fn pwin_take_all(&mut self, no: u64) -> (bool, Option<Vec<String>>) {
        let mut window = None;
        loop {
            let Some(l) = self.pwin.link(no) else { return (false, None) };
            if !l.frames.has_whole() {
                return (true, window);
            }
            if self.assist_client.as_ref().is_some_and(|c| c.backlog.over()) {
                return (self.pwin_hold(no), window);
            }
            let Some(l) = self.pwin.link_mut(no) else { return (false, None) };
            let Some(body) = l.frames.next_body() else { return (true, window) };
            match body.and_then(|b| self.pwin_take(no, &b)) {
                Ok(None) => {}
                Ok(Some(argv)) => window = Some(argv),
                Err(why) => {
                    self.pwin_end(no, End::Rule(why));
                    return (false, None);
                }
            }
        }
    }

    /// Line `no` is not read on until the assistant's backlog is within its bound; false: its watch could not be
    /// turned off, the line ended.
    fn pwin_hold(&mut self, no: u64) -> bool {
        let Some(l) = self.pwin.link_mut(no).filter(|l| !l.held) else { return true };
        l.held = true;
        let off = match (&l.handle, &l.reading) {
            (Some(h), Some(t)) => h.disable(t),
            _ => Ok(()),
        };
        if let Err(e) = off {
            self.pwin_end(no, End::Lost(format!("die Verbindung brach ab ({e})")));
            return false;
        }
        eprintln!("bitscomp: line {no} waits until the assistant took what waits for it");
        true
    }

    /// The assistant took what waited for it: the held lines go on with the frames they have, and are read again
    /// unless the backlog is past its bound once more.
    pub(crate) fn pwin_go_on(&mut self) {
        let held: Vec<u64> = self.pwin.links.iter().filter(|l| l.held).map(|l| l.no).collect();
        for no in held {
            let (open, argv) = self.pwin_take_all(no);
            if !open || !self.pwin_open(no, argv) {
                continue;
            }
            let Some(l) = self.pwin.link_mut(no).filter(|l| !l.frames.has_whole()) else { continue };
            l.held = false;
            let on = match (&l.handle, &l.reading) {
                (Some(h), Some(t)) => h.enable(t),
                _ => Ok(()),
            };
            if let Err(e) = on {
                self.pwin_end(no, End::Lost(format!("die Verbindung brach ab ({e})")));
            }
        }
    }

    /// One message of line `no`: the argv of the window to open when it was the hello, or why the line ends.
    pub(crate) fn pwin_take(&mut self, no: u64, body: &[u8]) -> Result<Option<Vec<String>>, String> {
        let l = self.pwin.link_mut(no).ok_or("the line is gone")?;
        match l.line.take(body)? {
            Change::Hello(id) => {
                let Some(a) = l.judged.windows.iter().find(|a| a.window == id).cloned() else {
                    return Err(format!("its .desktop file names no window {id:?}"));
                };
                if self.pwin.links.iter().any(|o| o.no != no && o.shown.as_ref().is_some_and(|s| s.window == id)) {
                    return Err(format!("the window {id:?} is open already"));
                }
                let l = self.pwin.link_mut(no).ok_or("the line is gone")?;
                l.shown = Some(a.clone());
                l.out.push(progwin::msg::encode(&ToProg::Hello { version: progwin::VERSION }));
                eprintln!("bitscomp: program {} opens window {id}", l.judged.exe);
                self.pwin_flush(no);
                Ok(Some(argv(&a)))
            }
            Change::Picture { id, data } => self.pwin_picture(no, id, &data).map(|()| None),
            Change::Ask { id, schema, text } => self.pwin_ask(no, id, &schema, &text).map(|()| None),
            Change::Look => {
                l.win.answered.clear();
                l.win.changed();
                self.pwin_changed(no);
                Ok(None)
            }
            Change::Patch(id) => {
                l.win.answered.remove(&id);
                l.win.changed();
                self.pwin_changed(no);
                Ok(None)
            }
            Change::Serve(id) => {
                let Some(a) = l.judged.windows.iter().find(|a| a.window == id && a.serve).cloned() else {
                    return Err(format!("its .desktop file names no service of window {id:?}"));
                };
                if self.pwin.links.iter().any(|o| o.no != no && o.serves.as_ref().is_some_and(|s| s.window == id)) {
                    return Err(format!("the service of window {id:?} is linked already"));
                }
                let l = self.pwin.link_mut(no).ok_or("the line is gone")?;
                l.serves = Some(a);
                l.out.push(progwin::msg::encode(&ToProg::Hello { version: progwin::VERSION }));
                eprintln!("bitscomp: program {} links as the service of window {id}", l.judged.exe);
                self.pwin_flush(no);
                Ok(None)
            }
            Change::Notify(n) => {
                self.pwin_notify(no, n);
                Ok(None)
            }
            Change::Pick(p) => {
                self.pwin_pick(no, p);
                Ok(None)
            }
            Change::Pages(p) => {
                self.pwin_pages(no, p);
                Ok(None)
            }
        }
    }

    /// A new look or patch on line `no`: its pictures, its question, a frame.
    fn pwin_changed(&mut self, no: u64) {
        self.pwin_images_ask(no);
        self.pwin_sync_dialog(no);
        self.needs_frame = true;
    }

    /// Sends `e` to line `no` (a line that cannot take it ends).
    pub(crate) fn pwin_send(&mut self, no: u64, e: Event) {
        self.pwin_send_frame(no, progwin::msg::encode(&ToProg::Event(e)));
    }

    /// Sends a message encoded already to line `no` (a line that cannot take it ends).
    pub(crate) fn pwin_send_frame(&mut self, no: u64, frame: Vec<u8>) {
        let Some(l) = self.pwin.link_mut(no) else { return };
        l.out.push(frame);
        self.pwin_flush(no);
    }

    /// Writes what line `no` takes now; what it does not take goes on when its socket takes more.
    pub(crate) fn pwin_flush(&mut self, no: u64) {
        let Some(l) = self.pwin.link_mut(no) else { return };
        if let Err(e) = l.out.flush(&mut l.stream) {
            return self.pwin_end(no, End::Lost(format!("{STUCK} ({e})")));
        }
        if l.out.held() > MAX_FRAME {
            return self.pwin_end(no, End::Lost(format!("{STUCK} (mehr als {} MiB warten)", MAX_FRAME >> 20)));
        }
        if !l.out.pending() {
            return self.pwin_drained(no);
        }
        if l.writing.is_some() {
            return;
        }
        let Some(h) = l.handle.clone() else { return };
        let watched = l.stream.try_clone().map_err(|e| e.to_string()).and_then(|s| {
            h.insert_source(Generic::new(s, Interest::WRITE, Trigger::Level), move |_, _, app| Ok(if app.pwin_writable(no) { PostAction::Continue } else { PostAction::Remove })).map_err(|e| e.to_string())
        });
        match watched {
            Ok(t) => l.writing = Some(t),
            Err(e) => self.pwin_end(no, End::Lost(format!("{STUCK} ({e})"))),
        }
    }

    /// Line `no`'s socket takes more: what waits goes on; false once nothing waits (or the line is gone), which ends
    /// the watch.
    fn pwin_writable(&mut self, no: u64) -> bool {
        let Some(l) = self.pwin.link_mut(no) else { return false };
        // Taken while it writes: a line that ends now must not remove the watch that is running.
        let token = l.writing.take();
        if let Err(e) = l.out.flush(&mut l.stream) {
            self.pwin_end(no, End::Lost(format!("{STUCK} ({e})")));
            return false;
        }
        let more = l.out.pending();
        if more {
            l.writing = token;
        } else {
            self.pwin_drained(no);
        }
        more
    }

    /// Line `no` ends: with a reason the program gets it as `bye`, the log has it and Georg reads in the notice line
    /// what happened, in his words; its window closes.
    pub(crate) fn pwin_end(&mut self, no: u64, end: End) {
        let Some(i) = self.pwin.links.iter().position(|l| l.no == no) else { return };
        self.pwin_asks_end(no);
        let mut l = self.pwin.links.remove(i);
        if let (Some(t), Some(h)) = (l.writing.take(), &l.handle) {
            h.remove(t);
        }
        // A watch that is off never comes again to remove itself (a running one does, after this).
        if let (true, Some(t), Some(h)) = (l.held, l.reading.take(), &l.handle) {
            h.remove(t);
        }
        let name = name_of(&l);
        self.pwin_requests_end(&mut l);
        if let End::Lost(why) | End::Rule(why) = &end {
            crate::report::warn("prog.line_ended", &format!("exe={} why={}", svcevents::q(&l.judged.exe), svcevents::q(why)));
            l.out.push(progwin::msg::encode(&ToProg::Bye { why: why.clone() }));
            crate::report::written("prog.bye_unsent", &l.judged.exe, l.out.flush(&mut l.stream));
            let said = match &end {
                End::Rule(_) => RULE,
                _ => why,
            };
            self.notice(format!("„{name}“ wurde geschlossen: {said}."));
        } else {
            eprintln!("bitscomp: program {} ended its line {no}", l.judged.exe);
        }
        if let Some(a) = &l.shown {
            for w in self.all_windows() {
                if self.page_pid(&w).is_some_and(|p| self.pwin_window_of(p) == Some(a.window.as_str())) {
                    crate::xwm::close(&w);
                }
            }
        }
        self.needs_frame = true;
    }
}

/// A refused peer's one message: why, then the end (best effort: it may be gone already).
fn refuse(mut s: UnixStream, why: &str) {
    use std::io::Write;
    let r = s.set_nonblocking(true).and_then(|()| s.write_all(&progwin::msg::encode(&ToProg::Bye { why: why.into() })));
    crate::report::written("prog.bye_unsent", "refused peer", r);
}
