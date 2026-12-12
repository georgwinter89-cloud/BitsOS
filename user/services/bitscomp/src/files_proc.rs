//! Wave 60: `bitscomp page dateien [START]`, the file view's own process (as the person, uid 1000). It owns the
//! engine (bitsfiles), the jobs and the view's state (files_model); its window is a page window (files_wl) whose
//! content bitscomp draws from the look this process sends over `<wayland socket>.files` (files_wire). One loop
//! polls the Wayland socket, bitscomp's socket, the wake-up pipe the engine's threads and jobs ring, and the open
//! folder's watch; it never reads a disk itself, so a hanging stick leaves the window answering.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use bitsfiles::{End, Job, Mounts, Op, Outcome, Report, Room, Watch};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use smithay::input::keyboard::Keysym;
use wayland_client::{Connection, EventQueue};

use crate::files_clip as clip;
use crate::files_engine::{self as engine, Done};
use crate::files_input::Mods;
use crate::files_look::Look;
use crate::files_model::{Clip, Cmd, PasteTo, View};
use crate::files_wire::{Frames, Out, ToDesk, ToView, frame};
use crate::files_wl::{In, Wl};
use crate::room::RoomKind;
use crate::page_kind::PageKind;

#[path = "files_bits_proc.rs"]
mod bits;

#[path = "files_dialog_proc.rs"]
pub mod dialog;

/// The start word for "Dieser PC" (Win+E).
pub const PC_WORD: &str = "pc";

/// A name that cannot travel in a program's arguments (bitscomp starts programs from text).
const NOT_TEXT: &str = "Der Name ist kein gültiger Text: kein Programm kann ihn übergeben bekommen.";

/// The wake-up the engine's threads and jobs ring (one end of a socket pair, the loop polls the other; a full one
/// already rings).
#[derive(Clone)]
pub struct Wake(Arc<UnixStream>);

impl Wake {
    pub fn ring(&self) {
        match (&*self.0).write(&[1]) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => eprintln!("bitscomp files: wake-up lost: {e}"),
        }
    }
}

/// The page's words after `dateien`: a dialog or not, which look (files_page::look_of) and where it begins.
pub fn run(rest: &[String]) -> i32 {
    let is_dialog = dialog::dialog_of(rest).is_some();
    let (look, start) = crate::files_page::look_of(dialog::dialog_of(rest).unwrap_or(rest));
    match serve(look, start, is_dialog) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("bitscomp page dateien: {e}");
            1
        }
    }
}

struct Proc {
    view: View,
    conn: Connection,
    queue: EventQueue<Wl>,
    wl: Wl,
    desk: UnixStream,
    frames: Frames,
    out: Out,
    wake_r: UnixStream,
    wake: Wake,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    jobs: HashMap<u64, Job>,
    watch: Option<Watch>,
    /// Where to begin once the drive map is known.
    start: Option<String>,
    /// A listing is on its way; `again`: the watch saw a change meanwhile.
    listing: bool,
    again: bool,
    sent: Option<Look>,
    /// Wave 62: a file dialog's process (its request comes from bitscomp), and its parts last sent.
    is_dialog: bool,
    dialog_sent: Option<crate::files_dialog_look::DialogLook>,
    /// The key repeat: when the next one is due, and the time it carries.
    repeat: Option<(Instant, Duration)>,
    quit: bool,
}

fn serve(look: RoomKind, start: &str, is_dialog: bool) -> Result<(), String> {
    // One rule for both looks: V2 starts the person with HOME=/ (drop_root), and the person's folder is BitsOS's
    // /data/home/<uid> then (the Windows look's pinned Downloads are not /Downloads).
    let home = crate::helpers::home(crate::drop_root::euid());
    let socket = std::env::var("WAYLAND_DISPLAY").map_err(|_| "WAYLAND_DISPLAY is not set")?;
    let path = crate::files_wire::socket_path(&socket);
    let desk = UnixStream::connect(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let conn = Connection::connect_to_env().map_err(|e| format!("no Wayland display: {e}"))?;
    serve_on(look, start, home, desk, conn, is_dialog)
}

/// The file view on its two links (bitscomp's socket and the Wayland connection) until its window closes.
pub fn serve_on(look: RoomKind, start: &str, home: PathBuf, desk: UnixStream, conn: Connection, is_dialog: bool) -> Result<(), String> {
    desk.set_nonblocking(true).map_err(|e| e.to_string())?;
    let (conn, queue, mut wl) = crate::page_client::window_on(conn, PageKind::Files, crate::files_page::name_in(look))?;
    wl.title_tail = crate::files_page::title_tail(look);
    let (wake_r, wake_w) = UnixStream::pair().map_err(|e| e.to_string())?;
    wake_r.set_nonblocking(true).and_then(|()| wake_w.set_nonblocking(true)).map_err(|e| e.to_string())?;
    let (tx, rx) = channel();
    let mut p = Proc {
        view: match look {
            RoomKind::Windows => View::new(Room::BitsOs, home.clone()),
            RoomKind::BitsOs => View::bits(home.clone()),
        },
        conn,
        queue,
        wl,
        desk,
        frames: Frames::default(),
        out: Out::default(),
        wake_r,
        wake: Wake(Arc::new(wake_w)),
        tx,
        rx,
        jobs: HashMap::new(),
        watch: None,
        // A dialog begins where its request says, not at a start of its own.
        start: (!is_dialog).then(|| start.to_string()),
        listing: false,
        again: false,
        sent: None,
        is_dialog,
        dialog_sent: None,
        repeat: None,
        quit: false,
    };
    match look {
        RoomKind::Windows => engine::spawn(&p.tx, &p.wake, "pc", move || engine::pc(home)),
        RoomKind::BitsOs => p.bits_begin(),
    }
    eprintln!("bitscomp page dateien {start}: mapped");
    while !p.quit {
        p.turn()?;
    }
    if let Err(e) = crate::files_drain::drain(&mut p.out, &p.desk, crate::files_drain::STALL) {
        crate::report::warn("files.unsent_at_end", &e);
    }
    Ok(())
}

/// A key press into the view of either look (`held`: the key repeats while held) and the repeat it arms (when the first repeat
/// is due, the event time it carries): none for a press on an open question of the copy window. Such a press
/// answers it; held, its repeats would reach the view behind (Enter opens, F2 renames) or answer the next
/// conflict (FW's second look). A new press after the release repeats again.
pub(crate) fn pressed(view: &mut View, key: (Keysym, &str, Mods, Duration), held: bool, delay_ms: i32, now: Instant) -> (Option<(Instant, Duration)>, Vec<Cmd>) {
    let (sym, text, m, time) = key;
    // Enter and Esc close "Anderes Programm wählen …" (wave 63): held, they would reach the view behind it.
    let closes = view.pick.is_some() && matches!(sym, Keysym::Return | Keysym::KP_Enter | Keysym::Escape);
    let repeat = (held && !view.asks() && !closes).then(|| (now + Duration::from_millis(delay_ms.max(0) as u64), time));
    (repeat, dialog::key(view, (sym, text, m, time)))
}

impl Proc {
    fn turn(&mut self) -> Result<(), String> {
        let guard = loop {
            match self.queue.prepare_read() {
                Some(g) => break g,
                None => {
                    self.queue.dispatch_pending(&mut self.wl).map_err(|e| e.to_string())?;
                }
            }
        };
        match self.conn.flush() {
            Ok(()) => {}
            Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.to_string()),
        }
        // What woke the loop: the Wayland socket readable, bitscomp's socket, the wake-up, the watch, and (wave 61)
        // the other pane's watch of the BitsOS look's split view.
        let (wayland, desk, wake, watch, parked) = {
            let out = if self.out.pending() { PollFlags::OUT } else { PollFlags::empty() };
            let mut fds = vec![PollFd::from_borrowed_fd(guard.connection_fd(), PollFlags::IN), PollFd::new(&self.desk, PollFlags::IN | out), PollFd::new(&self.wake_r, PollFlags::IN)];
            let watch_at = self.watch.as_ref().map(|w| {
                fds.push(PollFd::from_borrowed_fd(w.as_fd(), PollFlags::IN));
                fds.len() - 1
            });
            let parked_at = self.parked_watch().map(|w| {
                fds.push(PollFd::from_borrowed_fd(w.as_fd(), PollFlags::IN));
                fds.len() - 1
            });
            let timeout = self.due().map(|d| {
                let t = d.saturating_duration_since(Instant::now()).min(Duration::from_secs(60));
                Timespec { tv_sec: t.as_secs() as i64, tv_nsec: i64::from(t.subsec_nanos()) }
            });
            match poll(&mut fds, timeout.as_ref()) {
                Ok(_) => {}
                Err(e) if e == Errno::INTR => {}
                Err(e) => return Err(format!("poll: {e}")),
            }
            let woke = |i: usize| fds.get(i).is_some_and(|f| !f.revents().is_empty());
            (fds[0].revents().contains(PollFlags::IN), woke(1), woke(2), watch_at.is_some_and(woke), parked_at.is_some_and(woke))
        };
        if wayland {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.to_string()),
            }
        } else {
            drop(guard);
        }
        self.queue.dispatch_pending(&mut self.wl).map_err(|e| e.to_string())?;
        if let Some(e) = self.wl.fatal.take() {
            return Err(e);
        }
        if let Some(e) = self.wl.failed.take() {
            self.view.note = Some(e);
        }
        let mut cmds = Vec::new();
        let sel = self.view.sel.set.clone();
        for ev in std::mem::take(&mut self.wl.events) {
            cmds.extend(self.input(ev));
        }
        // A dialog's name field follows the selection while nothing is typed there.
        if self.view.dialog.is_some() && self.view.sel.set != sel {
            self.view.dialog_mirror();
        }
        if desk {
            cmds.extend(self.desk_turn()?);
        }
        if wake {
            self.drain_wake();
        }
        while let Ok(d) = self.rx.try_recv() {
            cmds.extend(self.done(d));
        }
        cmds.extend(self.jobs_turn());
        if watch {
            cmds.extend(self.watched());
        }
        if parked {
            self.parked_watched();
        }
        // A job's window that is due shows with the look sent below.
        self.view.tick(Instant::now());
        self.repeat_turn();
        self.run(cmds);
        self.send_look();
        Ok(())
    }

    /// The next time something is due without an event: a key repeat, a job's window.
    fn due(&self) -> Option<Instant> {
        let job = self.view.jobs.iter().filter(|j| !j.shown && j.end.is_none()).map(|j| j.since + crate::files_jobs::SHOW_AFTER).min();
        [job, self.repeat.map(|(t, _)| t)].into_iter().flatten().min()
    }

    fn drain_wake(&mut self) {
        let mut b = [0u8; 256];
        while matches!((&self.wake_r).read(&mut b), Ok(n) if n > 0) {}
    }

    /// Design px of a logical point (None before bitscomp told its drawing numbers).
    fn design(&self, x: f64, y: f64) -> Option<(f32, f32)> {
        let g = self.view.geo.as_ref()?;
        let k = (g.scale / g.board) as f32;
        Some((x as f32 * k, y as f32 * k))
    }

    fn input(&mut self, ev: In) -> Vec<Cmd> {
        if let Some(cmds) = self.dialog_input(&ev) {
            return cmds;
        }
        if self.view.bits.is_some()
            && let Some(cmds) = self.bits_input(&ev)
        {
            return cmds;
        }
        let m = self.wl.mods;
        match ev {
            In::Size(w, h) => {
                self.view.size = (w, h);
                self.view.wheel(0.0);
                Vec::new()
            }
            In::Motion(x, y) => self.design(x, y).map(|(x, y)| self.view.motion(x, y, m)).unwrap_or_default(),
            In::Leave => {
                self.view.hover = None;
                Vec::new()
            }
            In::Button { button, pressed, time } => {
                let (x, y) = self.view.pointer;
                if pressed { self.view.press(x, y, button, m, time) } else { self.view.release(x, y, button, m) }
            }
            In::Wheel(n) => {
                self.view.wheel(n as f32 * 3.0);
                let (x, y) = self.view.pointer;
                self.view.motion(x, y, m)
            }
            In::Key { sym, text, time } => {
                let (repeat, cmds) = pressed(&mut self.view, (sym, &text, m, time), self.wl.held.is_some(), self.wl.repeat.1, Instant::now());
                self.repeat = repeat;
                cmds
            }
            In::Unfocused => {
                self.view.menu = None;
                self.repeat = None;
                Vec::new()
            }
            In::Close => {
                self.quit = true;
                Vec::new()
            }
            In::Offer(files) => {
                self.view.can_paste = files;
                Vec::new()
            }
            In::ClipGone => {
                self.view.clip = None;
                Vec::new()
            }
        }
    }

    fn repeat_turn(&mut self) {
        let Some((at, time)) = self.repeat else { return };
        if self.wl.held.is_none() {
            self.repeat = None;
            return;
        }
        let now = Instant::now();
        if now < at || self.wl.repeat.0 <= 0 {
            return;
        }
        let every = Duration::from_secs(1) / self.wl.repeat.0 as u32;
        let time = time + every;
        self.wl.repeat_key(time);
        self.repeat = Some((now + every, time));
        let evs = std::mem::take(&mut self.wl.events);
        let mut cmds = Vec::new();
        for ev in evs {
            if let In::Key { sym, text, time } = ev {
                cmds.extend(dialog::key(&mut self.view, (sym, &text, self.wl.mods, time)));
            }
        }
        self.run(cmds);
    }

    fn desk_turn(&mut self) -> Result<Vec<Cmd>, String> {
        if self.out.pending() {
            self.out.flush(&mut self.desk).map_err(|e| format!("bitscomp: {e}"))?;
        }
        let open = self.frames.fill(&mut self.desk).map_err(|e| format!("bitscomp: {e}"))?;
        let mut cmds = Vec::new();
        while let Some(m) = self.frames.next::<ToView>() {
            match m.map_err(|e| e.to_string())? {
                ToView::Geo(g) => {
                    self.view.geo = Some(g);
                    if let Some(win) = self.view.dialog.as_ref().map(|d| d.win) {
                        self.dialog_size(win);
                    }
                    self.view.wheel(0.0);
                }
                ToView::StartFailed(s) => self.view.note = Some(s),
                ToView::Programs(p) => self.view.programs = p,
                ToView::Dialog(r) if self.is_dialog => {
                    let look = if self.view.bits.is_some() { RoomKind::BitsOs } else { RoomKind::Windows };
                    self.dialog_begin(*r, look);
                }
                ToView::Dialog(r) => eprintln!("bitscomp files: a dialog request ({}) for a file view that is none is not taken", r.id),
                ToView::Ended => {
                    eprintln!("bitscomp files: the dialog ends unanswered (its program window went)");
                    self.quit = true;
                }
                ToView::Go(t) if self.is_dialog => eprintln!("bitscomp files: a dialog does not go to „{t}“ from the address bar"),
                ToView::Go(t) => cmds.extend(self.view.address_moved(&t)),
            }
        }
        if !open {
            return Err("bitscomp closed the file view's link".into());
        }
        Ok(cmds)
    }

    fn send(&mut self, m: &ToDesk) {
        self.out.push(frame(m));
        if let Err(e) = self.out.flush(&mut self.desk) {
            eprintln!("bitscomp files: to bitscomp: {e}");
            self.quit = true;
        }
    }

    fn send_look(&mut self) {
        self.dialog_send_look();
        if self.view.bits.is_some() {
            return self.bits_send_look();
        }
        let Some(look) = self.view.look() else { return };
        self.thumbs_sync(crate::files_thumbs::ids_of(&look));
        if self.sent.as_ref() != Some(&look) {
            self.send(&ToDesk::Look(Box::new(look.clone())));
            self.sent = Some(look);
        }
        self.thumbs_plan();
    }

    /// The thumbnails a look about to go names that bitscomp does not hold yet go first (files_thumbs).
    pub(super) fn thumbs_sync(&mut self, ids: std::collections::HashSet<u64>) {
        for (id, px) in self.view.thumbs.to_send(ids) {
            self.send(&ToDesk::Thumb(id, (*px).clone()));
        }
    }

    /// The thumbnails the look asked for and has not start decoding, as many at once as the processor has threads.
    pub(super) fn thumbs_plan(&mut self) {
        let asked = self.view.thumbs.take_asked();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let bx = self.view.thumb_box();
        for key in self.view.thumbs.plan(&asked, threads) {
            self.spawn("thumb", move || {
                let r = crate::files_thumbs::make(&key, bx, threads);
                Done::Thumb(key, r)
            });
        }
    }

    fn spawn(&self, name: &str, f: impl FnOnce() -> Done + Send + 'static) {
        engine::spawn(&self.tx, &self.wake, name, f);
    }

    fn run(&mut self, cmds: Vec<Cmd>) {
        let mut todo = std::collections::VecDeque::from(cmds);
        while let Some(c) = todo.pop_front() {
            // A dialog starts no program and keeps the program's title (View::gate).
            match self.view.gate(c) {
                Ok(c) => todo.extend(self.one(c)),
                Err(more) => todo.extend(more),
            }
        }
    }

    fn one(&mut self, c: Cmd) -> Vec<Cmd> {
        match c {
            Cmd::List(dir) if self.view.bits.is_some() => return self.bits_list(dir),
            Cmd::List(dir) => {
                // A listing of an older place may still come: its answer is dropped by its number (View::listed).
                self.listing = true;
                self.again = false;
                self.watch = None;
                let (seq, room, hidden, order) = (self.view.seq, self.view.room.clone(), self.view.show_hidden, self.view.order);
                self.spawn("list", move || engine::list(seq, dir, room, hidden, order, true));
            }
            Cmd::Pc => {
                let home = self.view.home.clone();
                self.spawn("pc", move || engine::pc(home));
            }
            Cmd::Trash => self.spawn("trash", engine::trash),
            Cmd::Job(id, op) => return self.start_job(id, op),
            Cmd::NewFolder(dir) => self.spawn("name", move || engine::free_name(dir)),
            Cmd::Open(argv) => self.start(argv),
            Cmd::OpenFile(p) => {
                let (programs, room) = (self.view.programs.clone(), self.view.room.clone());
                self.spawn("open", move || engine::choices(p, true, programs, room));
            }
            Cmd::OpenWindow(p) => match p.into_os_string().into_string() {
                Ok(p) => self.start(crate::files_page::argv(self.look(), Some(&p)).into_iter().map(OsString::from).collect()),
                Err(_) => self.view.note = Some(NOT_TEXT.into()),
            },
            Cmd::Choices(p) => {
                let (programs, room) = (self.view.programs.clone(), self.view.room.clone());
                self.spawn("choices", move || engine::choices(p, false, programs, room));
            }
            Cmd::Props(p) => {
                let room = self.view.room.clone();
                self.spawn("props", move || engine::props(p, room));
            }
            Cmd::Clip(c) => {
                let types = match &c {
                    Clip::Files { cut, paths } => [clip::GNOME, clip::URIS, clip::TEXT, "text/plain"].iter().filter_map(|t| clip::encode(t, *cut, paths).map(|b| (t.to_string(), b))).collect(),
                    Clip::Text(s) => clip::TEXTS.iter().map(|t| (t.to_string(), s.clone().into_bytes())).collect(),
                };
                let qh = self.queue.handle();
                self.wl.offer(types, &qh);
            }
            Cmd::Paste(to) => {
                let types: &[&str] = match to {
                    PasteTo::Folder(_) => &[clip::GNOME, clip::URIS],
                    PasteTo::Field => &clip::TEXTS,
                };
                match self.wl.receive(types) {
                    Ok(Some((mime, r))) => self.spawn("paste", move || engine::paste(to, mime, r)),
                    Ok(None) if matches!(to, PasteTo::Folder(_)) => self.view.note = Some("In der Zwischenablage liegen keine Dateien.".into()),
                    Ok(None) => {}
                    Err(e) => self.view.note = Some(e),
                }
            }
            Cmd::Answer(id, ch, all) => self.with_job(id, |j| j.answer(ch, all)),
            Cmd::Pause(id) => self.with_job(id, Job::pause),
            Cmd::Resume(id) => self.with_job(id, Job::resume),
            Cmd::Cancel(id) => self.with_job(id, Job::cancel),
            Cmd::Title(t) if !t.is_empty() => self.wl.set_title(&t),
            Cmd::Title(_) => {}
            Cmd::Bits(c) => return self.bits_cmd(c),
            Cmd::Dialog(c) => self.dialog_cmd(c),
        }
        Vec::new()
    }

    fn with_job(&self, id: u64, f: impl FnOnce(&Job)) {
        if let Some(j) = self.jobs.get(&id) {
            f(j);
        }
    }

    /// A program for the compositor to start in this window's room.
    fn start(&mut self, argv: Vec<OsString>) {
        match argv.into_iter().map(|a| a.into_string()).collect::<Result<Vec<String>, _>>() {
            Ok(a) if !a.is_empty() => self.send(&ToDesk::Start(a)),
            Ok(_) => {}
            Err(_) => self.view.note = Some(NOT_TEXT.into()),
        }
    }

    fn start_job(&mut self, id: u64, op: Op) -> Vec<Cmd> {
        let wake = self.wake.clone();
        let notify: bitsfiles::Notify = Arc::new(move || wake.ring());
        let started = Mounts::read().and_then(|m| Job::start(op, m, notify).map_err(|e| bitsfiles::Error { kind: bitsfiles::kind_of(&e), path: None }));
        match started {
            Ok(j) => {
                self.jobs.insert(id, j);
                Vec::new()
            }
            Err(e) => self.view.job_done(id, Outcome { end: End::Failed(e), report: Report::default() }),
        }
    }

    /// Each job's state into the view; a job that ended is waited for and its outcome said.
    fn jobs_turn(&mut self) -> Vec<Cmd> {
        let mut out = Vec::new();
        let ids: Vec<u64> = self.jobs.keys().copied().collect();
        for id in ids {
            let Some(j) = self.jobs.get(&id) else { continue };
            self.view.job_state(id, j.progress(), j.question());
            if j.finished() {
                let j = self.jobs.remove(&id).expect("job just found");
                let o = j.wait();
                // The dialog's trash job before "ersetzen?" answers the dialog, not the copy window.
                match self.view.dialog_replaced(id, &o) {
                    Some(cmds) => out.extend(cmds),
                    None => out.extend(self.view.job_done(id, o)),
                }
            }
        }
        out
    }

    fn watched(&mut self) -> Vec<Cmd> {
        let Some(w) = &mut self.watch else { return Vec::new() };
        match w.changes() {
            Ok(c) if c.is_empty() => Vec::new(),
            Ok(_) if self.listing => {
                self.again = true;
                Vec::new()
            }
            Ok(_) => self.view.refresh(),
            Err(e) => {
                self.watch = None;
                self.view.note = Some(format!("Änderungen in diesem Ordner sieht die Ansicht nicht mehr: {e}"));
                Vec::new()
            }
        }
    }

    fn done(&mut self, d: Done) -> Vec<Cmd> {
        match d {
            Done::Listed(seq, l, w) => {
                let current = seq == self.view.seq;
                let more = self.view.listed(seq, l);
                if !more.is_empty() {
                    self.listing = false;
                    return more;
                }
                if current {
                    self.listing = false;
                    match w {
                        Some(Ok(w)) => self.watch = Some(w),
                        Some(Err(e)) => self.view.note = Some(format!("Änderungen in diesem Ordner sieht die Ansicht nicht: {e}")),
                        None => {}
                    }
                    if std::mem::take(&mut self.again) {
                        return self.view.refresh();
                    }
                }
                Vec::new()
            }
            Done::Pc(r) => {
                match r {
                    Ok((room, data)) => {
                        self.view.pc_read(room, data);
                    }
                    Err(e) => self.view.note = Some(format!("Die Laufwerke ließen sich nicht lesen: {e}")),
                }
                match self.start.take() {
                    Some(s) => self.view.start_at(&s),
                    None => Vec::new(),
                }
            }
            Done::Trash(r) => {
                self.view.trash_read(r);
                Vec::new()
            }
            Done::Thumb(key, r) => {
                self.view.thumbs.done(key, r);
                Vec::new()
            }
            Done::Bits(d) => self.bits_done(*d),
            Done::Dialog(d) => self.dialog_done(*d),
            Done::Choices(p, r, open) => {
                let r = r.map(|found| self.view.with_package_install(&p, self.view.with_picture_default(&p, found)));
                if !open {
                    self.view.choices = Some((p, r));
                    return Vec::new();
                }
                match r {
                    Ok(list) => match list.iter().find(|p| p.default).or(list.first()) {
                        Some(prog) => vec![Cmd::Open(prog.argv.clone())],
                        None => {
                            let name = p.file_name().map_or_else(String::new, |n| bitsfiles::Name::new(n).shown);
                            self.view.note = Some(format!("Kein Programm öffnet „{name}“."));
                            Vec::new()
                        }
                    },
                    Err(e) => {
                        self.view.note = Some(e);
                        Vec::new()
                    }
                }
            }
            Done::Props(p, r) => match r {
                Ok((card, folder)) => {
                    self.view.props = Some(card);
                    if folder { self.view.start_job(Op::Size { path: p }) } else { Vec::new() }
                }
                Err(e) => {
                    self.view.note = Some(e);
                    Vec::new()
                }
            },
            Done::FreeName(dir, r) => match r {
                Ok(name) => self.view.new_folder_named(dir, name),
                Err(e) => {
                    self.view.note = Some(e.to_string());
                    Vec::new()
                }
            },
            Done::Paste(to, r) => match (to, r) {
                (PasteTo::Folder(f), Ok((mime, text))) => match clip::decode(&mime, text.as_bytes()) {
                    Some((cut, paths)) => {
                        // Cut files move once: the clipboard is emptied, as Explorer and Nautilus do.
                        if cut {
                            self.wl.clear_selection();
                        }
                        self.view.pasted(f, cut, paths)
                    }
                    None => {
                        self.view.note = Some("In der Zwischenablage liegen keine Dateien.".into());
                        Vec::new()
                    }
                },
                (PasteTo::Field, Ok((_, text))) => {
                    self.view.paste_text(&text);
                    Vec::new()
                }
                (_, Err(e)) => {
                    self.view.note = Some(e);
                    Vec::new()
                }
            },
        }
    }
}

