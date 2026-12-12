//! WY-3: Xwayland on demand. bitscomp owns the X display's sockets (/tmp/.X11-unix/X<n>, its abstract twin and the
//! lock /tmp/.X<n>-lock); the first X client's connection starts Xwayland (rootless) with those sockets
//! (`-listenfd`), a Wayland connection of its own (WAYLAND_SOCKET), the window manager's connection (`-wm`, `xwm`)
//! and `-displayfd` to say when it is ready. Programs bitscomp starts get DISPLAY=:<n>. When Xwayland ends, its
//! windows go and the sockets wait for the next client; three ends within 2 s of their starts in a row close the
//! display until bitscomp restarts (B6: every step is a line).
//!
//! WY-3b: always glamor and DRI3 on the render node bitscomp draws on, with the Mesa tree's EGL variables for Xwayland
//! alone (`mesa_env`). A start that ends quickly or misses its deadline counts against the display like any other. A
//! lost device ends the whole desktop (`gpu_watch`), Xwayland with it.

use std::io::Read;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use smithay::reexports::wayland_server::backend::DisconnectReason;
use smithay::wayland::selection::{SelectionSource, SelectionTarget};

use crate::ClientState;
use crate::state::App;
use crate::xwm::Xwm;

/// `App::x_unmanaged` holds only X11 windows (`Xwm::try_show` puts override-redirect ones there).
pub const UNMANAGED_IS_X11: &str = "an unmanaged window is an X11 window";

/// Where the stick's Xwayland tree puts it (user/ports/xwayland).
pub const DEFAULT_EXE: &str = "/boot/BITSOS2/xwayland/bin/Xwayland";
const QUICK_END: Duration = Duration::from_secs(2);
const QUICK_ENDS_MAX: u32 = 3;
/// How long Xwayland may take from its start to serving the display (displayfd written and WM_S0 taken). It also starts
/// EGL and the driver, read from the stick the first time.
const READY_DEADLINE: Duration = Duration::from_secs(30);

/// The Mesa tree's variables for Xwayland's EGL and GBM: `child_env` keeps them from every other program.
fn mesa_env() -> Vec<(&'static str, String)> {
    let tree = crate::mesa::tree_root();
    let mut v = crate::mesa::env_values(tree);
    v.push(("AMDGPU_ASIC_ID_TABLE_PATHS", format!("{tree}/share/libdrm")));
    v
}

pub struct Xwayland {
    pub display: u32,
    exe: PathBuf,
    listeners: Vec<UnixListener>,
    lock: PathBuf,
    socket: PathBuf,
    tokens: Vec<RegistrationToken>,
    handle: LoopHandle<'static, App>,
    child: Option<std::process::Child>,
    started: Option<Instant>,
    ready_ms: Option<u128>,
    pub wm: Option<Xwm>,
    sources: Vec<RegistrationToken>,
    quick_ends: u32,
    pub starts: u32,
    failed: bool,
    /// The start that missed READY_DEADLINE (set by its timer, ended by `turn`).
    stuck: bool,
    /// The render node glamor draws on: bitscomp's own.
    node: String,
}

/// The restart budget after one end of Xwayland: the new count of quick ends in a row, and whether the display
/// goes off (QUICK_ENDS_MAX quick ends in a row). An end that is not quick starts the count again.
fn budget(quick_ends: u32, quick: bool) -> (u32, bool) {
    let n = if quick { quick_ends.saturating_add(1) } else { 0 };
    (n, n >= QUICK_ENDS_MAX)
}

/// The display's sockets and lock, or None (no Xwayland at `exe`, or no free display).
pub fn setup(handle: &LoopHandle<'static, App>, exe: &str, node: &str) -> Option<Xwayland> {
    if !crate::spawn::executable(Path::new(exe)) {
        eprintln!("bitscomp: xwayland: {exe} is not there: no X11 display (X11 programs cannot start)");
        return None;
    }
    let dir = Path::new("/tmp/.X11-unix");
    match std::fs::create_dir(dir) {
        Ok(()) => {
            use std::os::unix::fs::PermissionsExt;
            if let Err(e) = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o1777)) {
                crate::report::failed("xwayland.socket_dir_unopened", &dir.to_string_lossy(), &e);
            }
        }
        // Made by an earlier start or another server: as it is.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        // The claim below then fails on the socket and says so.
        Err(e) => crate::report::failed("xwayland.socket_dir_unmade", &dir.to_string_lossy(), &e),
    }
    // The first free display number; a display whose lock names a live process belongs to someone else.
    let mut n = 0;
    let (display, listeners, lock, socket) = loop {
        if n > 1024 {
            eprintln!("bitscomp: xwayland: no free X display found in :0..:1024");
            return None;
        }
        match claim(n) {
            Ok(Some(v)) => break v,
            Ok(None) => n += 1,
            Err(e) => {
                eprintln!("bitscomp: xwayland: display :{n}: {e}");
                n += 1;
            }
        }
    };
    let mut xw = Xwayland {
        display,
        exe: exe.into(),
        listeners,
        lock,
        socket,
        tokens: Vec::new(),
        handle: handle.clone(),
        child: None,
        started: None,
        ready_ms: None,
        wm: None,
        sources: Vec::new(),
        quick_ends: 0,
        starts: 0,
        failed: false,
        stuck: false,
        node: node.into(),
    };
    for l in &xw.listeners {
        let fd = match l.as_fd().try_clone_to_owned() {
            Ok(fd) => fd,
            Err(e) => {
                crate::report::error("xwayland.socket_unwatched", e);
                continue;
            }
        };
        match handle.insert_source(Generic::new(fd, Interest::READ, Mode::Level), |_, _, app: &mut App| {
            start(app);
            Ok(PostAction::Continue)
        }) {
            Ok(t) => xw.tokens.push(t),
            Err(e) => eprintln!("bitscomp: xwayland: cannot watch the X socket: {e}"),
        }
    }
    eprintln!("bitscomp: xwayland on demand: DISPLAY=:{display} ({exe})");
    Some(xw)
}

/// A display's number, its sockets (path, abstract), its lock and socket file.
type Claimed = (u32, Vec<UnixListener>, PathBuf, PathBuf);

/// Display `n`'s lock and both sockets, Ok(None) when it is taken.
fn claim(n: u32) -> std::io::Result<Option<Claimed>> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let lock = PathBuf::from(format!("/tmp/.X{n}-lock"));
    let socket = PathBuf::from(format!("/tmp/.X11-unix/X{n}"));
    let open = || std::fs::OpenOptions::new().write(true).create_new(true).mode(0o444).open(&lock);
    let mut f = match open() {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let pid = lock_pid(&lock);
            // SAFETY: kill with signal 0 only asks whether the pid exists; nothing is sent.
            let alive = pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM));
            if alive {
                return Ok(None);
            }
            eprintln!("bitscomp: xwayland: stale lock of :{n} (pid {pid} is gone): taken over");
            std::fs::remove_file(&lock)?;
            crate::rundir::remove_if_there(&socket, "xwayland.socket_unremoved");
            open()?
        }
        Err(e) => return Err(e),
    };
    writeln!(f, "{:>10}", std::process::id())?;
    let release = |lock: &Path| crate::rundir::remove_if_there(lock, "xwayland.lock_unremoved");
    use std::os::linux::net::SocketAddrExt;
    let abs = std::os::unix::net::SocketAddr::from_abstract_name(socket.as_os_str().as_encoded_bytes())?;
    let a = match UnixListener::bind_addr(&abs) {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            release(&lock);
            return Ok(None);
        }
        Err(e) => {
            release(&lock);
            return Err(e);
        }
    };
    crate::rundir::remove_if_there(&socket, "xwayland.socket_unremoved");
    let p = match UnixListener::bind(&socket) {
        Ok(l) => l,
        Err(e) => {
            release(&lock);
            return Err(e);
        }
    };
    Ok(Some((n, vec![p, a], lock, socket)))
}

/// The pid an X lock file names; 0 (nobody: the display is taken over) when it is gone, unreadable or holds no
/// number, the last two said as events.
fn lock_pid(lock: &Path) -> i32 {
    match std::fs::read_to_string(lock) {
        Ok(s) => s.trim().parse().unwrap_or_else(|e| {
            crate::report::failed("xwayland.lock_garbled", &lock.to_string_lossy(), &e);
            0
        }),
        Err(e) => {
            if !crate::report::not_found(&e) {
                crate::report::failed("xwayland.lock_unread", &lock.to_string_lossy(), &e);
            }
            0
        }
    }
}

impl Drop for Xwayland {
    fn drop(&mut self) {
        if let Some(c) = self.child.as_mut() {
            crate::spawn::end_child(c, "xwayland.end_failed");
        }
        crate::rundir::remove_if_there(&self.socket, "xwayland.socket_unremoved");
        crate::rundir::remove_if_there(&self.lock, "xwayland.lock_unremoved");
    }
}

/// `f` with the WM, if Xwayland runs and bitscomp is not inside another WM call.
pub fn with_wm<T>(app: &mut App, f: impl FnOnce(&mut Xwm, &mut App) -> T) -> Option<T> {
    let mut xw = app.xwayland.take()?;
    let out = xw.wm.as_mut().map(|wm| {
        let r = f(wm, app);
        wm.conn.flush();
        r
    });
    app.xwayland = Some(xw);
    out
}

fn start(app: &mut App) {
    let Some(mut xw) = app.xwayland.take() else { return };
    if xw.child.is_none()
        && !xw.failed
        && let Err(e) = xw.spawn(app)
    {
        eprintln!("bitscomp: xwayland: cannot start {}: {e}", xw.exe.display());
        xw.ended(app, false);
    }
    // While Xwayland runs it accepts on the sockets itself (`ended` watches them again).
    if xw.child.is_some() {
        for t in &xw.tokens {
            if let Err(e) = xw.handle.disable(t) {
                crate::report::error("xwayland.socket_watch_kept", e);
            }
        }
    }
    app.xwayland = Some(xw);
}

/// Xwayland's ends of its connections and of `-displayfd`: passed to it, closed here once it runs.
struct Theirs {
    wl: UnixStream,
    wm: UnixStream,
    ready: OwnedFd,
}

/// `-displayfd`'s pipe (read end, write end), both close-on-exec (`inherit` passes the write end on).
fn ready_pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: pipe2 writes two new fds into the array; each is owned once below.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both were just made by pipe2 and belong to nobody else.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Clears FD_CLOEXEC so the fd reaches the exec'd Xwayland under the same number.
fn inherit(fd: i32) {
    // SAFETY: fcntl on an fd that is open in this (forked) process; only its descriptor flags change.
    unsafe {
        libc::fcntl(fd, libc::F_SETFD, 0);
    }
}

impl Xwayland {
    fn spawn(&mut self, app: &mut App) -> std::io::Result<()> {
        let (wl_ours, wl_theirs) = UnixStream::pair()?;
        let (wm_ours, wm_theirs) = UnixStream::pair()?;
        let (ready_r, ready_w) = ready_pipe()?;
        let theirs = Theirs { wl: wl_theirs, wm: wm_theirs, ready: ready_w };
        let child = self.command(&theirs).spawn()?;
        drop(theirs);
        let pid = child.id() as i32;
        // Kept at once: an error below ends it through `ended` (std's Child is neither killed nor reaped on drop).
        self.child = Some(child);
        self.starts += 1;
        self.started = Some(Instant::now());
        self.ready_ms = None;
        self.stuck = false;
        let deadline_after = READY_DEADLINE;
        let data = ClientState { pid, start: crate::ending::start_time(pid), ..Default::default() };
        let client = app.dh.insert_client(wl_ours, Arc::new(data)).map_err(std::io::Error::other)?;
        let mut wm = Xwm::new(wm_ours, client)?;
        wm.sel.handle = Some(self.handle.clone());
        let watch = wm.conn.fd().try_clone_to_owned()?;
        self.wm = Some(wm);
        self.watch_wm(watch)?;
        self.watch_ready(ready_r, pid)?;
        self.arm_deadline(pid, deadline_after);
        eprintln!("bitscomp: xwayland: started {} :{} with glamor on {} (pid {pid}, start {})", self.exe.display(), self.display, self.node, self.starts);
        Ok(())
    }

    /// Xwayland's command line, environment and the fds it inherits (the sockets, its Wayland and WM connections,
    /// `-displayfd`).
    fn command(&self, theirs: &Theirs) -> std::process::Command {
        let pass: Vec<i32> = self
            .listeners
            .iter()
            .map(|l| l.as_raw_fd())
            .chain([theirs.wl.as_raw_fd(), theirs.wm.as_raw_fd(), theirs.ready.as_raw_fd()])
            .collect();
        let mut c = std::process::Command::new(&self.exe);
        c.arg(format!(":{}", self.display)).arg("-rootless");
        for l in &self.listeners {
            c.arg("-listenfd").arg(l.as_raw_fd().to_string());
        }
        c.arg("-wm").arg(theirs.wm.as_raw_fd().to_string()).arg("-displayfd").arg(theirs.ready.as_raw_fd().to_string());
        c.env("WAYLAND_SOCKET", theirs.wl.as_raw_fd().to_string()).env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY");
        for k in crate::mesa::GLES_ENV {
            c.env_remove(k);
        }
        c.env_remove("XWAYLAND_NO_GLAMOR").envs(mesa_env());
        c.stdin(std::process::Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: only async-signal-safe calls (fcntl, prctl, getppid, raise, sigprocmask) between fork and exec.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut c, move || {
                for fd in &pass {
                    inherit(*fd);
                }
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                if libc::getppid() != parent {
                    libc::raise(libc::SIGTERM);
                }
                crate::spawn::unblock_all();
                Ok(())
            });
        }
        c
    }

    /// The WM connection wakes the loop for its replies and events.
    fn watch_wm(&mut self, watch: OwnedFd) -> std::io::Result<()> {
        let t = self
            .handle
            .insert_source(Generic::new(watch, Interest::READ, Mode::Level), |_, _, app: &mut App| {
                // A closed connection stays readable (EOF): the source rests and `turn` ends this Xwayland.
                match with_wm(app, |wm, app| {
                    wm.dispatch(app);
                    wm.conn.closed
                }) {
                    Some(false) => Ok(PostAction::Continue),
                    _ => Ok(PostAction::Disable),
                }
            })
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        self.sources.push(t);
        Ok(())
    }

    /// `-displayfd`: the display number Xwayland writes once it serves the display.
    fn watch_ready(&mut self, ready_r: OwnedFd, pid: i32) -> std::io::Result<()> {
        let mut ready = std::fs::File::from(ready_r);
        let mut said = Vec::new();
        let t = self
            .handle
            .insert_source(Generic::new(ready.try_clone()?, Interest::READ, Mode::Level), move |_, _, app: &mut App| {
                let mut b = [0u8; 32];
                match ready.read(&mut b) {
                    Ok(n) if n > 0 => {
                        said.extend_from_slice(&b[..n]);
                        if !said.contains(&b'\n') {
                            return Ok(PostAction::Continue);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::Interrupted => {
                        return Ok(PostAction::Continue);
                    }
                    // EOF or a broken pipe before the display number: not ready (`turn` sees its end).
                    end => {
                        let why = match end {
                            Err(e) => e.to_string(),
                            _ => "end of the pipe".into(),
                        };
                        eprintln!("bitscomp: xwayland: pid {pid} closed -displayfd before it was ready ({why})");
                        return Ok(PostAction::Remove);
                    }
                }
                if let Some(xw) = app.xwayland.as_mut() {
                    xw.ready_ms = xw.started.map(|s| s.elapsed().as_millis());
                    eprintln!(
                        "bitscomp: xwayland: ready on :{} after {} ms (pid {pid})",
                        String::from_utf8_lossy(&said).trim(),
                        xw.ready_ms.unwrap_or(0)
                    );
                }
                Ok(PostAction::Remove)
            })
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        self.sources.push(t);
        Ok(())
    }

    /// The start that is not ready `after` its start is ended by the next `turn`.
    fn arm_deadline(&mut self, pid: i32, after: Duration) {
        let start = self.starts;
        let deadline = self.handle.insert_source(Timer::from_duration(after), move |_, _, app: &mut App| {
            if let Some(xw) = app.xwayland.as_mut()
                && xw.starts == start
                && xw.child.is_some()
                && !(xw.ready_ms.is_some() && xw.wm.as_ref().is_some_and(|w| w.ready))
            {
                eprintln!("bitscomp: xwayland: pid {pid} is not ready {} s after its start: ended", after.as_secs());
                xw.stuck = true;
                app.needs_frame = true;
            }
            TimeoutAction::Drop
        });
        if let Err(e) = deadline {
            eprintln!("bitscomp: xwayland: no start deadline ({e}): a hung start is not noticed");
        }
    }

    /// Xwayland is gone or given up (`clean`: it ran, and its end or the end of its WM connection counts as quick
    /// only within QUICK_END of the start; false: it could not start or missed READY_DEADLINE, always quick).
    /// A child still running is killed and reaped here.
    fn ended(&mut self, app: &mut App, clean: bool) {
        if let Some(mut c) = self.child.take() {
            crate::spawn::end_child(&mut c, "xwayland.end_failed");
        }
        self.stuck = false;
        if let Some(mut wm) = self.wm.take() {
            wm.forget_all(app);
            app.dh.backend_handle().kill_client(wm.client.id(), DisconnectReason::ConnectionClosed);
        }
        for t in self.sources.drain(..) {
            self.handle.remove(t);
        }
        let quick = !clean || self.started.is_some_and(|s| s.elapsed() < QUICK_END);
        let (n, off) = budget(self.quick_ends, quick);
        self.quick_ends = n;
        if off {
            self.failed = true;
            for t in self.tokens.drain(..) {
                self.handle.remove(t);
            }
            // The sockets close: an X client is refused at once instead of waiting.
            self.listeners.clear();
            crate::rundir::remove_if_there(&self.socket, "xwayland.socket_unremoved");
            eprintln!(
                "bitscomp: xwayland: {QUICK_ENDS_MAX} quick ends in a row (within {} s of the start, or not ready): :{} is off until bitscomp restarts",
                QUICK_END.as_secs(),
                self.display
            );
            return;
        }
        for t in &self.tokens {
            if let Err(e) = self.handle.enable(t) {
                crate::report::error("xwayland.socket_watch_lost", e);
            }
        }
    }

    /// `ctl xwayland`: one line.
    pub fn describe(&self) -> String {
        let state = if self.failed {
            "failed"
        } else if self.child.is_none() {
            "idle"
        } else if self.wm.as_ref().is_some_and(|w| w.ready) {
            "ready"
        } else {
            "starting"
        };
        let pid = self.child.as_ref().map_or(0, |c| c.id());
        let (windows, sel) = self.wm.as_ref().map_or((0, String::from("clipboard=none")), |w| (w.windows(), w.sel.describe()));
        let dri3 = self.wm.as_ref().is_some_and(|w| w.dri3);
        format!(
            "xwayland display=:{} state={state} pid={pid} starts={} ready_ms={} windows={windows} {sel} dri3={dri3} glamor={}",
            self.display,
            self.starts,
            self.ready_ms.map_or(-1, |m| m as i64),
            self.node
        )
    }
}

/// Once per loop turn (before the frame): Xwayland's end, then the WM's turn (places, focus, closes, writes).
pub fn turn(app: &mut App) {
    let Some(mut xw) = app.xwayland.take() else { return };
    let pid = xw.child.as_ref().map_or(0, |c| c.id());
    let gone = match xw.child.as_mut().map(|c| c.try_wait()) {
        Some(Ok(Some(status))) => {
            eprintln!("bitscomp: xwayland: pid {pid} ended ({status}); its X11 windows are gone");
            true
        }
        Some(Err(e)) => {
            eprintln!("bitscomp: xwayland: waiting for it failed: {e}");
            true
        }
        _ => false,
    };
    let lost = xw.child.is_some() && xw.wm.as_ref().is_some_and(|w| w.conn.closed);
    if gone {
        xw.ended(app, true);
    } else if xw.stuck {
        // Not serving the display in time: every X client would hang in its setup. Always a quick end.
        eprintln!("bitscomp: xwayland: pid {pid} missed its start deadline: ended");
        xw.ended(app, false);
    } else if lost {
        // No WM connection (EOF: it is ending, or refused setup, no Composite): the display would never be served
        // again. Quick only when it comes within QUICK_END of the start, as for an end of the process itself.
        eprintln!("bitscomp: xwayland: pid {pid} closed or refused its window manager connection: ended");
        xw.ended(app, true);
    } else if let Some(wm) = xw.wm.as_mut() {
        wm.turn(app);
    }
    app.xwayland = Some(xw);
}

/// The DISPLAY for programs bitscomp starts (none while no X display is up).
pub fn display(app: &App) -> Option<String> {
    app.xwayland.as_ref().filter(|x| !x.failed).map(|x| format!(":{}", x.display))
}

/// Selection hooks (`handlers`): a Wayland client's clipboard for X clients, X data for Wayland clients.
pub fn new_selection(app: &mut App, ty: SelectionTarget, source: Option<SelectionSource>) {
    let set = source.is_some();
    if ty == SelectionTarget::Clipboard {
        app.sys_clip_lost();
        app.paste_new_selection(set);
        let from = if set { app.focus_room() } else { None };
        app.clip_owner(from, source.map(|s| s.mime_types()).unwrap_or_default());
    }
    with_wm(app, |wm, _| crate::xsel_serve::wl_selection(wm, ty, set));
}

pub fn send_selection(app: &mut App, ty: SelectionTarget, mime: String, fd: OwnedFd) {
    if ty == SelectionTarget::Clipboard {
        // SYS-A: bitscomp's own text ("Bericht für Claude kopieren") when it owns the clipboard.
        let Some(fd) = crate::sys_clip::serve(app, &mime, fd) else { return };
        with_wm(app, |wm, _| crate::xsel::send_selection(wm, &mime, fd));
    }
}

impl App {
    /// An X11 window of pid `pid` is on the screen: its start is answered (WY-7, as `note_first_frame` does).
    pub fn x11_mapped(&mut self, pid: u32) {
        // SAFETY: getpgid only reads the pid; an ended or foreign pid answers -1 (ESRCH).
        let pgid = unsafe { libc::getpgid(pid as libc::pid_t) };
        let group = u32::try_from(pgid).unwrap_or(pid);
        self.prog_mapped(pid);
        if self.launches.mapped(pid) | self.launches.mapped(group) {
            self.needs_frame = true;
        }
    }

    /// The X11 windows drawn over everything (menus, tooltips of X11 programs); none while no X display is up.
    pub fn x_unmanaged(&self) -> Vec<crate::win::Window> {
        self.xwayland.as_ref().and_then(|x| x.wm.as_ref()).map(|w| w.unmanaged.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xwayland_gets_the_trees_egl_and_the_drm_ids() {
        let names: Vec<&str> = mesa_env().iter().map(|(k, _)| *k).collect();
        // The shader cache's folder only when bitscomp set its own (`mesa::set_shader_cache`).
        for k in crate::mesa::GLES_ENV.iter().filter(|k| **k != crate::mesa::SHADER_CACHE || std::env::var_os(k).is_some()) {
            assert!(names.contains(k), "{k}");
        }
        assert!(names.contains(&"AMDGPU_ASIC_ID_TABLE_PATHS"));
    }

    #[test]
    fn a_lock_without_a_live_pid_is_taken_over_and_a_garbled_one_is_said() {
        let d = std::env::temp_dir().join(format!("bitscomp-xlock-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let c = crate::report::tests::capture();
        let said = |name: &str| crate::report::tests::lines(&c).iter().filter(|l| l.starts_with(&format!("bitscomp {name} ")) && l.contains(d.to_str().unwrap())).count();
        std::fs::write(d.join("ok"), format!("{:>10}\n", 4321)).unwrap();
        assert_eq!(lock_pid(&d.join("ok")), 4321);
        assert_eq!(lock_pid(&d.join("missing")), 0, "gone: nobody holds it");
        std::fs::write(d.join("bad"), "not a pid\n").unwrap();
        assert_eq!(lock_pid(&d.join("bad")), 0, "garbled: taken over as before");
        assert_eq!((said("xwayland.lock_garbled"), said("xwayland.lock_unread")), (1, 0));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn three_quick_ends_in_a_row_switch_the_display_off() {
        let (n, off) = budget(0, true);
        assert_eq!((n, off), (1, false));
        let (n, off) = budget(n, true);
        assert_eq!((n, off), (2, false));
        assert_eq!(budget(n, true), (3, true));
        // A run that lasted resets the count: the next quick end is the first again.
        assert_eq!(budget(n, false), (0, false));
        assert_eq!(budget(0, true), (1, false));
        assert_eq!(budget(u32::MAX, true), (u32::MAX, true));
    }
}
