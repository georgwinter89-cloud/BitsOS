//! Wave 62 (PB): bitscomp's end of the file dialog's line (plan/CONTRACTS.md section 8). portald connects to
//! `<wayland socket>.dialog` once per request and sends one line; bitscomp finds the program's window and its
//! room and queues the request for the dialog (DV's files_dialog takes `App::dialogs.asks`, ends what lands in
//! `closed`, and answers with `App::dialog_answer`). The peer must be portald: the person's uid and the kernel's
//! record of `/bin/portald`. Nothing here waits: the socket is read when it has bytes, the answer is written by a
//! short thread of its own.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, LoopHandle, Mode as Trigger, PostAction, RegistrationToken};

use crate::portal_ask::{self, Answer, Method, Opts};
use crate::room::RoomKind;
use crate::state::App;
use crate::win::Window;

/// The program that may ask (its installed place on V2).
pub const PORTALD: &str = "/bin/portald";
/// The longest line taken (the contract's).
pub const MAX_LINE: usize = 1 << 20;

/// A request bitscomp found the window for, waiting for the dialog to take it.
#[derive(Clone, Debug)]
pub struct Ask {
    /// bitscomp's own number for this request (one per connection).
    pub id: u64,
    pub method: Method,
    pub title: String,
    pub opts: Opts,
    /// The program's window the dialog belongs to.
    pub window: Window,
    /// The window came from the program's parent_window (else from its pid).
    pub parented: bool,
    /// The window's room when the request came, and its kind: the dialog's look.
    pub room: usize,
    pub kind: RoomKind,
}

struct Conn {
    stream: UnixStream,
    buf: Vec<u8>,
    /// The request was queued (an EOF after it is a close).
    asked: bool,
    token: Option<RegistrationToken>,
}

#[derive(Default)]
pub struct Dialogs {
    /// New requests for the dialog, oldest first.
    pub asks: VecDeque<Ask>,
    /// Requests portald closed (Close, the program left, portald ended): the dialog ends them.
    pub closed: Vec<u64>,
    conns: HashMap<u64, Conn>,
    next: u64,
    pub socket: Option<PathBuf>,
    handle: Option<LoopHandle<'static, App>>,
}

/// The socket beside the control socket, named after the Wayland socket.
pub fn socket_path(wayland_socket: &str) -> PathBuf {
    crate::rundir::dir().join(format!("{wayland_socket}.dialog"))
}

/// Whether the peer may ask: `own` uid and the kernel's record (SO_PEERSEC) of `PORTALD` as that very file.
pub fn judge(cred: Option<(i32, u32)>, own: u32, label: Option<&[u8]>, at: impl FnOnce(&str) -> Option<(u64, u64)>) -> Result<u32, String> {
    crate::clients::program_peer(cred, own, label, at, PORTALD)
}

/// One line to a peer, without waiting (a short thread writes it); the connection ends with it.
fn send_last(stream: UnixStream, line: String, what: &'static str) {
    let spawned = std::thread::Builder::new().name("portal-answer".into()).spawn(move || {
        let mut s = stream;
        let r = s.set_nonblocking(false).and_then(|()| s.write_all(format!("{line}\n").as_bytes()));
        crate::report::written(what, "dialog socket", r);
    });
    if let Err(e) = spawned {
        crate::report::error("dialog.answer_thread", e);
    }
}

impl App {
    /// Listens for portald (no request, no traffic); None: no file dialog for programs, which the log says.
    pub fn dialogs_open(&mut self, handle: &LoopHandle<'static, App>, socket_name: &str) {
        let p = socket_path(socket_name);
        crate::rundir::remove_if_there(&p, "dialog.socket_unremoved");
        let listening = UnixListener::bind(&p).and_then(|l| l.set_nonblocking(true).map(|()| l));
        let l = match listening {
            Ok(l) => l,
            Err(e) => return crate::report::failed("dialog.socket_failed", &p.to_string_lossy(), &e),
        };
        let h = handle.clone();
        let added = handle.insert_source(Generic::new(l, Interest::READ, Trigger::Level), move |_, l, app| {
            static ACCEPT: crate::report::Latch = crate::report::Latch::new();
            loop {
                match l.accept() {
                    Ok((s, _)) => {
                        ACCEPT.works("dialog.accept_failed");
                        app.dialog_accept(&h, s);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => {
                        ACCEPT.error("dialog.accept_failed", e);
                        break;
                    }
                }
            }
            Ok(PostAction::Continue)
        });
        match added {
            Ok(_) => {
                self.dialogs.socket = Some(p);
                self.dialogs.handle = Some(handle.clone());
            }
            Err(e) => crate::report::error("dialog.socket_failed", e.to_string()),
        }
    }

    fn dialog_accept(&mut self, handle: &LoopHandle<'static, App>, s: UnixStream) {
        let judged = judge(crate::clients::peer_cred(&s), crate::drop_root::euid(), crate::clients::peer_label(&s).as_deref(), usys::label::on_disk);
        if let Err(why) = judged {
            crate::report::warn("dialog.peer_refused", &format!("why={}", svcevents::q(&why)));
            return send_last(s, portal_ask::answer_line(&Answer::Failed(format!("Abgelehnt: {why}"))), "dialog.refusal_unsent");
        }
        self.dialog_link(handle, s);
    }

    /// portald's accepted connection: read when it has bytes, under a number of its own.
    fn dialog_link(&mut self, handle: &LoopHandle<'static, App>, s: UnixStream) {
        let read = match s.set_nonblocking(true).and_then(|()| s.try_clone()) {
            Ok(r) => r,
            Err(e) => return crate::report::error("dialog.peer_dropped", e),
        };
        self.dialogs.next += 1;
        let id = self.dialogs.next;
        let token = handle.insert_source(Generic::new(read, Interest::READ, Trigger::Level), move |_, r, app| {
            Ok(if app.dialog_read(id, &mut &**r) { PostAction::Continue } else { PostAction::Remove })
        });
        match token {
            Ok(t) => {
                self.dialogs.conns.insert(id, Conn { stream: s, buf: Vec::new(), asked: false, token: Some(t) });
            }
            Err(e) => crate::report::error("dialog.peer_dropped", e),
        }
    }

    /// What portald sent on request `id`; false: its link ended. Called in the source's own callback, so the
    /// source goes by returning false, never through its token.
    fn dialog_read(&mut self, id: u64, r: &mut impl Read) -> bool {
        let token = self.dialogs.conns.get_mut(&id).and_then(|c| c.token.take());
        let keep = self.dialog_take(id, r);
        if let (true, Some(c)) = (keep, self.dialogs.conns.get_mut(&id)) {
            c.token = token;
        }
        keep
    }

    fn dialog_take(&mut self, id: u64, r: &mut impl Read) -> bool {
        let Some(c) = self.dialogs.conns.get_mut(&id) else { return false };
        let mut chunk = [0u8; 16 * 1024];
        let open = loop {
            match r.read(&mut chunk) {
                Ok(0) => break false,
                Ok(n) => c.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break true,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    crate::report::error("dialog.read_failed", format!("id={id} {e}"));
                    break false;
                }
            }
        };
        if !open {
            let c = self.dialogs.conns.remove(&id).expect("looked up above");
            let queued = self.dialogs.asks.len();
            self.dialogs.asks.retain(|a| a.id != id);
            // Taken by the dialog already: it ends it. Still queued: it never showed.
            if c.asked && self.dialogs.asks.len() == queued {
                self.dialogs.closed.push(id);
            }
            return false;
        }
        if c.asked {
            // Nothing more is said on a request's line: further bytes are portald's fault, not a new request.
            c.buf.clear();
            return true;
        }
        let Some(end) = c.buf.iter().position(|b| *b == b'\n') else {
            if c.buf.len() > MAX_LINE {
                self.dialog_fail(id, "Die Anfrage ist zu lang".into());
                return false;
            }
            return true;
        };
        let Ok(line) = String::from_utf8(c.buf[..end].to_vec()) else {
            self.dialog_fail(id, "Die Anfrage ist kein UTF-8".into());
            return false;
        };
        match portal_ask::parse(&line) {
            Ok(req) => self.dialog_ask(id, req),
            Err(e) => {
                self.dialog_fail(id, format!("Die Anfrage liest sich nicht: {e}"));
                false
            }
        }
    }

    /// The request's window and room; none: ended at once (stop instead of guess).
    fn dialog_ask(&mut self, id: u64, req: portal_ask::Request) -> bool {
        let Some((window, parented)) = self.dialog_window(&req.parent, req.pid) else {
            self.dialog_fail(id, format!("Kein Fenster des Programms gefunden (pid {}, Elternfenster {:?})", req.pid, req.parent));
            return false;
        };
        let Some(room) = self.room_holding(&window) else {
            self.dialog_fail(id, format!("Das Fenster des Programms (pid {}) ist in keinem Raum", req.pid));
            return false;
        };
        let kind = self.room_kind(room);
        if let Some(c) = self.dialogs.conns.get_mut(&id) {
            c.asked = true;
            c.buf.clear();
        }
        self.dialogs.asks.push_back(Ask { id, method: req.method, title: req.title, opts: req.opts, window, parented, room, kind });
        self.needs_frame = true;
        true
    }

    /// The window a request belongs to: its parent_window when that names one, else the caller's (portal_ask::pick).
    pub fn dialog_window(&self, parent: &str, pid: u32) -> Option<(Window, bool)> {
        let all = self.all_windows();
        let by_parent = if let Some(h) = parent.strip_prefix("wayland:") {
            self.foreign.surface_of(h).and_then(|s| self.find_window(s))
        } else {
            portal_ask::x11_id(parent).and_then(|x| all.iter().find(|w| w.x11().is_some_and(|s| s.xid == x)).cloned())
        };
        if let Some(w) = by_parent {
            return Some((w, true));
        }
        let pids: Vec<u32> = all.iter().map(|w| u32::try_from(self.pid_of(w)).unwrap_or(0)).collect();
        portal_ask::pick(pid, &pids, App::group_of, crate::ending::ppid).map(|i| (all[i].clone(), false))
    }

    /// Ends request `id` with response 2 and `why` (said in the journal too).
    fn dialog_fail(&mut self, id: u64, why: String) {
        crate::report::warn("dialog.ended", &format!("id={id} why={}", svcevents::q(&why)));
        self.dialog_answer(id, Answer::Failed(why));
    }

    /// The dialog's one answer to request `id`; an id that is gone (closed meanwhile) is said and dropped.
    pub fn dialog_answer(&mut self, id: u64, a: Answer) {
        let Some(mut c) = self.dialogs.conns.remove(&id) else {
            return crate::report::warn("dialog.answer_gone", &format!("id={id}"));
        };
        if let (Some(t), Some(h)) = (c.token.take(), &self.dialogs.handle) {
            h.remove(t);
        }
        self.dialogs.asks.retain(|a| a.id != id);
        send_last(c.stream, portal_ask::answer_line(&a), "dialog.answer_unsent");
    }
}

impl Dialogs {
    /// bitscomp's end: the socket goes.
    pub fn close(&self) {
        if let Some(p) = &self.socket {
            crate::rundir::remove_if_there(p, "dialog.socket_unremoved");
        }
    }
}

#[cfg(test)]
#[path = "portal_link_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "portal_e2e_tests.rs"]
mod e2e;
