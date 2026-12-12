//! The errors the desktop keeps going after (build rule 6): each one is an svcevents line `bitscomp <name> <fields>`
//! to /dev/kmsg (a klog event) and stderr, while the desktop goes on as before. A place that can fail on every pass
//! (a frame, a sampler, a poll) goes through a [`Latch`], so it speaks once when it starts failing and costs one
//! relaxed load while it works. Two line families keep their own writers, because their bytes are not event lines:
//! the start marks (`bootmark`, `bitscomp: boot.*` at Info, on stderr and in the kernel log) and the programs'
//! journal lines (`prog_note`, `<3>` records in the kernel log without a stderr copy, through [`kmsg`]).
//!
//! W67: how bitscomp ends is its last journal line, `bitscomp exit code=<n> why=<plain words>` ([`exit`]): Error for
//! every end but the one asked for, so the journal at loglevel error keeps it (on 03.12. the reason of an exit 1 went
//! to the console's stderr only and scrolled away). The two ends that may not take a lock, the stuck process
//! (`gpu_watch::end_stuck`) and a panic, write their line through [`kmsg`] with one write(2) ([`stuck_exit`]).

pub mod text;

use std::fmt::Display;
use std::fs::File;
use std::io::{self, Write as _};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use svcevents::{Events, Level};

static EVENTS: OnceLock<Events> = OnceLock::new();
/// The kernel log for the lines that are not event lines: the programs' journal lines (`prog_note`), a panic's and
/// the stuck end's. Each is one write(2) of one `<3>` record and takes no lock (`get` after `init` is a load), so a
/// panic or a stuck process whose other threads hold anything can still write.
static KMSG: OnceLock<File> = OnceLock::new();

/// Opens /dev/kmsg for the events and [`kmsg`], and sends a panic to the journal too. Called first in `main`, while a
/// console start is still root: uid 1000 may not open it, and a later first event would then reach stderr only.
pub fn init() {
    events();
    match std::fs::OpenOptions::new().write(true).open("/dev/kmsg") {
        Ok(f) => {
            KMSG.get_or_init(|| f);
        }
        // Not root (a `--user` or host start), or no kernel log: those lines reach stderr only, as the events do.
        Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound) => {}
        Err(e) => failed("report.kmsg_unopened", "/dev/kmsg", &e),
    }
    send_panics();
}

/// The kernel log opened by [`init`], if bitscomp could open it.
pub fn kmsg() -> Option<&'static File> {
    KMSG.get()
}

/// Every panic, on any thread, is also a line in the journal ([`panic_line`]); Rust's own hook still runs after it.
fn send_panics() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        raw_line(&panic_line(std::thread::current().name(), info.location().map(|l| format!("{}:{}", l.file(), l.line())), panic_text(info.payload())));
        prev(info);
    }));
}

/// The text a panic was raised with (`panic!`'s message), or none.
fn panic_text(p: &(dyn std::any::Any + Send)) -> &str {
    p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<String>().map(String::as_str)).unwrap_or("")
}

/// A panic's journal line: on the main thread the desktop ends with it (Rust's exit 101); on another a part of it
/// stops while the desktop goes on. The message is made flat before it is quoted: an assert's message holds newlines,
/// which `q` leaves bare, and the line's spaces for them would split it into several fields.
fn panic_line(thread: Option<&str>, at: Option<String>, msg: &str) -> String {
    let at = at.unwrap_or_else(|| "unknown".into());
    format!("panic thread={} at={} msg={}", svcevents::q(thread.unwrap_or("unnamed")), svcevents::q(&at), svcevents::q(&svcevents::flat(msg)))
}

/// `<3>bitscomp <text>` to [`kmsg`] in one write(2) and no lock: a panic may have struck while a lock of `Events` was
/// held. Control characters become spaces, as in every event line. Without the kernel log (not root, the host)
/// nothing: Rust's panic hook writes the same to stderr.
fn raw_line(text: &str) {
    let Some(mut f) = kmsg() else { return };
    let line = svcevents::flat(text);
    // Its answer changes nothing: this is the panic's last word, and Rust's hook prints it to stderr next.
    drop(f.write_all(crate::prog_end::kmsg_record(&format!("bitscomp {line}")).as_bytes()));
}

/// The fields of bitscomp's end and their level: Error for every end but the one asked for (code 0).
fn exit_line(code: i32, why: &str) -> (Level, String) {
    (if code == 0 { Level::Info } else { Level::Error }, format!("code={code} why={}", svcevents::q(why)))
}

/// The event `exit code=<code> why=<why>` (see [`exit`]).
fn say_exit(code: i32, why: &str) {
    let (level, fields) = exit_line(code, why);
    emit(level, "exit", &fields);
}

/// bitscomp ends with `code`; `why`, in plain words, is its last line in the journal and on stderr.
pub fn exit(code: i32, why: &str) -> ! {
    say_exit(code, why);
    std::process::exit(code)
}

/// [`exit`] for a process whose other threads may hold any lock or the allocator's: the line is made in a buffer on
/// this stack ([`stuck_record`]) and written with write(2) to stderr and [`kmsg`], then _exit.
pub fn stuck_exit(code: i32, why: std::fmt::Arguments) -> ! {
    let mut buf = [0u8; 320];
    let n = stuck_record(&mut buf, code, why);
    let fd = kmsg().map_or(-1, |f| f.as_raw_fd());
    // SAFETY: write(2) of our own stack buffer to fd 2 (without the level prefix `<3>`) and to our own fd, then
    // _exit: nothing of this process runs after it, so the writes' answers change nothing.
    unsafe {
        libc::write(2, buf[3..].as_ptr().cast(), n - 3);
        if fd >= 0 {
            libc::write(fd, buf.as_ptr().cast(), n);
        }
        libc::_exit(code)
    }
}

/// The kernel log record `<3>bitscomp exit code=<code> why="<why>"` and its newline in `buf`, without allocating;
/// its length. A reason past the buffer is cut, its quote closed so the field stays one value.
fn stuck_record(buf: &mut [u8], code: i32, why: std::fmt::Arguments) -> usize {
    use std::io::Write as _;
    let mut out = io::Cursor::new(&mut buf[..]);
    let whole = write!(out, "<3>bitscomp exit code={code} why=\"{why}\"").is_ok();
    let mut n = out.position() as usize;
    if !whole || n == buf.len() {
        n = buf.len() - 1;
        buf[n - 1] = b'"';
    }
    buf[n] = b'\n';
    n + 1
}

fn events() -> &'static Events {
    EVENTS.get_or_init(|| Events::system("bitscomp"))
}

/// One warning event: something failed and the desktop went on as before.
pub fn warn(name: &str, fields: &str) {
    emit(Level::Warn, name, fields);
}

/// One event at `level`: Error for what the journal must keep at the Mini-PC's loglevel error, something Georg sees
/// (a picture that stands still) whose reason must not be lost.
pub fn emit(level: Level, name: &str, fields: &str) {
    #[cfg(test)]
    if tests::captured(name, fields) {
        return;
    }
    events().emit(level, name, fields);
}

/// The error `err` of the place `name` (a stable `thing.what`): the event `name err=<text>`.
pub fn error(name: &str, err: impl Display) {
    warn(name, &format!("err={}", svcevents::q(&err.to_string())));
}

/// The event `name` for `path` (a file, a socket, a program) failing with `e`: `name path=<path> err=<text>`.
pub fn failed(name: &str, path: &str, e: &dyn Display) {
    warn(name, &svcevents::io_fields(Path::new(path), e));
}

/// Whether an io error only says "there is none" (a file, a socket that is not there).
pub fn not_found(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

/// A write into a pipe or socket another program reads: a reader that left (EPIPE, a reset) ended the exchange
/// itself; any other error is the event `name`.
pub fn written(name: &str, path: &str, r: std::io::Result<()>) {
    if let Err(e) = r
        && !matches!(e.kind(), std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset)
    {
        failed(name, path, &e);
    }
}

/// A socket option (a non-zero deadline, blocking mode) on an open socket. Linux never refuses one; should the
/// kernel refuse it all the same, the exchange goes on without it as before, and that is the event
/// `socket.option_refused`.
pub fn socket_option(what: &str, r: std::io::Result<()>) {
    if let Err(e) = r {
        failed("socket.option_refused", what, &e);
    }
}

/// Shuts a socket after its exchange failed. A peer that left already makes it ENOTCONN; it is shut either way,
/// any other error is the event `socket.shutdown_failed`.
pub fn shut(what: &str, s: &std::os::unix::net::UnixStream) {
    if let Err(e) = s.shutdown(std::net::Shutdown::Both)
        && e.kind() != std::io::ErrorKind::NotConnected
    {
        failed("socket.shutdown_failed", what, &e);
    }
}

/// An environment variable: not set is None quietly; one that is no UTF-8 is None too and the event
/// `env.not_unicode` (nothing in BitsOS sets such a value).
pub fn env(k: &str) -> Option<String> {
    var_value(k, std::env::var(k))
}

/// What [`env`] makes of the environment's answer for `k`.
fn var_value(k: &str, answer: Result<String, std::env::VarError>) -> Option<String> {
    match answer {
        Ok(v) => Some(v),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            warn("env.not_unicode", &format!("name={k}"));
            None
        }
    }
}

/// A worker's answer to the thread that asked. `send` fails only when that receiver is gone: the desktop or the
/// page that asked has ended and nobody waits for the answer, so there is nothing to tell.
pub fn receiver_may_be_gone<T>(sent: Result<(), std::sync::mpsc::SendError<T>>) {
    drop(sent);
}

/// A named thread (B4); one that cannot start (no memory, no thread left) is the event `thread.spawn_failed` and
/// its work is not done, as before.
pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        failed("thread.spawn_failed", name, &e);
    }
}

/// A mutex whose data stays valid even if a holder panicked: the panic itself was printed by Rust's panic hook,
/// so taking the guard on reports nothing twice.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One error place that may fail again and again: each key (a path, a socket) is reported when it starts failing
/// and again only after it worked once in between.
pub struct Latch {
    any: AtomicBool,
    failing: Mutex<Vec<String>>,
}

impl Latch {
    pub const fn new() -> Latch {
        Latch { any: AtomicBool::new(false), failing: Mutex::new(Vec::new()) }
    }

    /// `key` failed: the event `name` with `fields()` unless it is failing already.
    pub fn fail(&self, key: &str, name: &str, fields: impl FnOnce() -> String) {
        let mut f = lock(&self.failing);
        if f.iter().any(|k| k == key) {
            return;
        }
        f.push(key.to_string());
        self.any.store(true, Ordering::Relaxed);
        drop(f);
        warn(name, &fields());
    }

    /// The failing keys `gone` names (a path that is never read again) are dropped, quietly.
    pub fn forget(&self, gone: impl Fn(&str) -> bool) {
        if !self.any.load(Ordering::Relaxed) {
            return;
        }
        let mut f = lock(&self.failing);
        f.retain(|k| !gone(k));
        if f.is_empty() {
            self.any.store(false, Ordering::Relaxed);
        }
    }

    /// `r`'s value, for a latch that guards one place: its error is the event `name err=<text>` when the place
    /// starts failing, and again only after it worked once more.
    pub fn check<T, E: Display>(&self, name: &str, r: Result<T, E>) -> Option<T> {
        match r {
            Ok(v) => {
                self.works(name);
                Some(v)
            }
            Err(e) => {
                self.error(name, e);
                None
            }
        }
    }

    /// The one place of this latch failed with `err` (see [`Latch::check`]).
    pub fn error(&self, name: &str, err: impl Display) {
        self.fail(name, name, || format!("err={}", svcevents::q(&err.to_string())));
    }

    /// `key` worked: its next failure is reported again. Nothing but one load while nothing fails.
    pub fn works(&self, key: &str) {
        if !self.any.load(Ordering::Relaxed) {
            return;
        }
        let mut f = lock(&self.failing);
        f.retain(|k| k != key);
        if f.is_empty() {
            self.any.store(false, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    use svcevents::{Events, Level};

    thread_local! {
        static CAPTURE: RefCell<Option<Events>> = const { RefCell::new(None) };
    }

    /// The events this test thread reports from now on, captured instead of written.
    pub fn capture() -> Arc<Mutex<Vec<String>>> {
        let (e, c) = Events::capture("bitscomp");
        CAPTURE.with(|x| *x.borrow_mut() = Some(e));
        c
    }

    /// The capture keeps the line only; a level is checked where it is decided (`exit_line`, `GpuSide::note_late`).
    pub(super) fn captured(name: &str, fields: &str) -> bool {
        CAPTURE.with(|x| x.borrow().as_ref().map(|e| e.emit(Level::Warn, name, fields)).is_some())
    }

    /// The captured lines so far.
    pub fn lines(c: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        super::lock(c).clone()
    }

    /// The end's line names its code and its reason in plain words and reaches the journal at Error unless the end was
    /// asked for, so the journal at loglevel error keeps it. Fails while the reason went to stderr only (03.12.: an exit
    /// 1 whose cause scrolled away on the console), or while the line goes out at Warn, below loglevel error.
    #[test]
    fn the_end_is_said_with_its_code_and_reason() {
        let c = capture();
        let why = "gpu: the GL context reports a reset: the desktop ends, the console takes the screen back";
        super::say_exit(1, why);
        super::say_exit(0, "asked to end (Strg+Alt+Q or a signal)");
        assert_eq!(lines(&c), [format!("bitscomp exit code=1 why=\"{why}\""), "bitscomp exit code=0 why=\"asked to end (Strg+Alt+Q or a signal)\"".to_string()]);
        let level = |code| super::exit_line(code, "x").0;
        assert_eq!([level(1), level(0), level(69), level(75)], [Level::Error, Level::Info, Level::Error, Level::Error]);
    }

    /// Fails if a cut reason left its quote or line open: the next kernel log record would join the why field, or the
    /// stuck end's line would not be one record at all.
    #[test]
    fn the_stuck_end_is_one_record_in_its_buffer() {
        let mut b = [0u8; 320];
        let n = super::stuck_record(&mut b, 75, format_args!("gpu: a present has not returned for {} ms", 6012));
        assert_eq!(&b[..n], b"<3>bitscomp exit code=75 why=\"gpu: a present has not returned for 6012 ms\"\n");
        let mut small = [0u8; 40];
        let long = "x".repeat(100);
        assert_eq!(super::stuck_record(&mut small, 75, format_args!("{long}")), 40);
        assert!(small.starts_with(b"<3>bitscomp exit code=75 why=\"xx") && small.ends_with(b"x\"\n"), "{:?}", String::from_utf8_lossy(&small));
    }

    /// Fails if the line lost the panicking thread or place, which the journal needs to tell a dead helper thread
    /// from the desktop's own end, or if a message with spaces split into several fields.
    #[test]
    fn a_panic_line_names_thread_place_and_message() {
        assert_eq!(super::panic_line(Some("main"), Some("src/x.rs:3".into()), "boom here"), "panic thread=main at=src/x.rs:3 msg=\"boom here\"");
        assert_eq!(super::panic_line(None, None, ""), "panic thread=unnamed at=unknown msg=\"\"");
    }

    /// What the kernel log's read end holds within 10 s that contains `want`.
    fn record_with(r: &mut std::fs::File, got: &mut String, want: &str) -> bool {
        use std::io::Read;
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut buf = [0u8; 4096];
        while !got.contains(want) && std::time::Instant::now() < end {
            match r.read(&mut buf) {
                Ok(n) => got.push_str(&String::from_utf8_lossy(&buf[..n])),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(std::time::Duration::from_millis(5)),
                Err(e) => panic!("reading the kernel log's pipe: {e}"),
            }
        }
        got.contains(want)
    }

    /// The two writers that take no lock reach the kernel log: a message with a newline in it is one `<3>` record and
    /// one field, and a panic on a named helper thread is its own record through the hook. Fails while a panic's line
    /// went to stderr only, or if a newline split the record or the field (assert messages hold newlines).
    #[test]
    fn a_panic_reaches_the_kernel_log_as_one_record() {
        use std::os::fd::{FromRawFd, OwnedFd};
        let mut fds = [0; 2];
        // SAFETY: pipe2 writes two descriptors into `fds`, which lives for the call.
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) }, 0, "pipe2");
        // SAFETY: both descriptors were just made by pipe2 and are owned by nobody else.
        let (mut r, w) = unsafe { (std::fs::File::from(OwnedFd::from_raw_fd(fds[0])), std::fs::File::from(OwnedFd::from_raw_fd(fds[1]))) };
        super::KMSG.set(w).expect("no other test opened the kernel log");
        let mut got = String::new();
        super::raw_line(&super::panic_line(Some("t"), None, "a\nb"));
        assert!(record_with(&mut r, &mut got, "<3>bitscomp panic thread=t at=unknown msg=\"a b\"\n"), "{got:?}");
        super::send_panics();
        let t = std::thread::Builder::new().name("report-panics".into()).spawn(|| panic!("on purpose")).expect("thread");
        assert!(t.join().is_err());
        assert!(record_with(&mut r, &mut got, "<3>bitscomp panic thread=report-panics at="), "{got:?}");
        assert!(got.contains("msg=\"on purpose\"\n"), "{got:?}");
    }

    #[test]
    fn a_latch_speaks_once_per_failure_and_again_after_it_worked() {
        let c = capture();
        let l = super::Latch::new();
        l.fail("a", "x.failed", || "n=1".into());
        l.fail("a", "x.failed", || "n=2".into());
        l.fail("b", "x.failed", || "n=3".into());
        l.works("a");
        l.fail("a", "x.failed", || "n=4".into());
        l.works("a");
        l.works("b");
        assert!(!l.any.load(std::sync::atomic::Ordering::Relaxed));
        assert_eq!(lines(&c), ["bitscomp x.failed n=1", "bitscomp x.failed n=3", "bitscomp x.failed n=4"]);
    }

    #[test]
    fn a_failing_place_says_its_error_once_until_it_worked_again() {
        let c = capture();
        let f = super::Latch::new();
        let count = || lines(&c).iter().filter(|l| l.as_str() == "bitscomp report.test.failing err=\"bad one\"").count();
        assert_eq!(f.check("report.test.failing", Ok::<_, &str>(3)), Some(3));
        assert_eq!(count(), 0);
        assert_eq!(f.check::<u8, _>("report.test.failing", Err("bad one")), None);
        assert_eq!(f.check::<u8, _>("report.test.failing", Err("bad one")), None);
        assert_eq!(count(), 1, "said once while it keeps failing");
        assert_eq!(f.check("report.test.failing", Ok::<_, &str>(4)), Some(4));
        assert_eq!(f.check::<u8, _>("report.test.failing", Err("bad one")), None);
        assert_eq!(count(), 2, "said again after it worked once more");
    }

    #[test]
    fn a_variable_that_is_no_text_counts_as_unset_and_is_said() {
        use std::env::VarError;
        use std::os::unix::ffi::OsStringExt;
        let c = capture();
        let said = |key: &str| lines(&c).iter().filter(|l| **l == format!("bitscomp env.not_unicode name={key}")).count();
        assert_eq!(super::var_value("WY_T1", Ok("x".into())), Some("x".into()));
        assert_eq!(super::var_value("WY_T2", Err(VarError::NotPresent)), None);
        assert_eq!(said("WY_T2"), 0, "an unset variable is no error");
        let bad = std::ffi::OsString::from_vec(vec![0xff]);
        assert_eq!(super::var_value("WY_T3", Err(VarError::NotUnicode(bad))), None);
        assert_eq!(said("WY_T3"), 1);
    }
}
