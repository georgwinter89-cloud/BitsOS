//! B6 events of a user-space service (settingsd, assist's serve mode, bitsmusik, the action services): one line
//! per state change, error, retry or fallback, `<who> <name> <fields>`, written to `/dev/kmsg` (the kernel turns
//! each line into a klog event `user kmsg`, crates/vfs-sys/src/kmsg.rs; the `<n>` prefix picks the level as
//! Linux's devkmsg_emit does) and to stderr. Tests capture them instead. Beside them, [`line`] and [`Lines`] write a
//! service's older free-text lines `<who>: <msg>` (kernel log, else stderr) for the services that keep that shape.
//! Two small file helpers services share sit beside them: the socket file (`sockfile`) and a state file written
//! whole (`wholefile`).
#![forbid(unsafe_code)]

pub mod sockfile;
pub mod wholefile;

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// How many failure states [`Events::emit_once`] remembers before it starts over.
pub const ONCE_KEPT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Error = 3,
    Warn = 4,
    Info = 6,
}

#[derive(Clone, Default)]
pub struct Events {
    who: String,
    kmsg: Option<Arc<Mutex<File>>>,
    stderr: bool,
    capture: Option<Arc<Mutex<Vec<String>>>>,
    /// The events (name and fields) [`Events::emit_once`] wrote already (shared by the clones).
    once: Arc<Mutex<HashSet<String>>>,
}

impl Events {
    /// Events of the service `who` to /dev/kmsg (when it can be opened) and stderr.
    pub fn system(who: &str) -> Events {
        let kmsg = OpenOptions::new().write(true).open("/dev/kmsg").ok().map(|f| Arc::new(Mutex::new(f)));
        Events { who: who.to_string(), kmsg, stderr: true, capture: None, once: Arc::default() }
    }

    pub fn capture(who: &str) -> (Events, Arc<Mutex<Vec<String>>>) {
        let c = Arc::new(Mutex::new(Vec::new()));
        (Events { who: who.to_string(), kmsg: None, stderr: false, capture: Some(c.clone()), once: Arc::default() }, c)
    }

    /// `name` like `set` or `fallback`; `fields` already `k=v` formatted (values that may hold spaces quoted
    /// by the caller through [`q`]).
    pub fn emit(&self, level: Level, name: &str, fields: &str) {
        let line = if fields.is_empty() { format!("{} {name}", self.who) } else { format!("{} {name} {fields}", self.who) };
        let line = flat(&line);
        if let Some(c) = &self.capture
            && let Ok(mut v) = c.lock()
        {
            v.push(line.clone());
        }
        if self.stderr {
            eprintln!("{line}");
        }
        if let Some(k) = &self.kmsg
            && let Ok(mut f) = k.lock()
        {
            let _ = f.write_all(format!("<{}>{line}\n", level as u8).as_bytes());
        }
    }

    /// [`Events::emit`] for a failure a loop meets on every pass (a poll, a frame, a sweep): written the first time
    /// per `name` and `fields`, so the journal gets one line per failure state (another path or another error is
    /// another state), not one per pass. Called only on the error path. A daemon that meets ever new paths would
    /// keep ever more keys: past [`ONCE_KEPT`] the set starts empty again, so a failure that lasts is said once
    /// more then, and the memory stays bounded.
    pub fn emit_once(&self, level: Level, name: &str, fields: &str) {
        let key = format!("{name} {fields}");
        let mut seen = self.once.lock().unwrap_or_else(PoisonError::into_inner);
        if !seen.contains(&key) {
            if seen.len() >= ONCE_KEPT {
                seen.clear();
            }
            seen.insert(key);
            drop(seen);
            self.emit(level, name, fields);
        }
    }
}

/// The process's one `Events::system(who)` for `who`, made at its first use and kept to the end: for a tool or a
/// library that reports from many places without a handle passed around. It takes a lock: for errors and rare
/// lines, never on a hot path.
pub fn shared(who: &str) -> &'static Events {
    static ALL: Mutex<Vec<&'static Events>> = Mutex::new(Vec::new());
    let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(e) = all.iter().find(|e| e.who == who) {
        return e;
    }
    let e: &'static Events = Box::leak(Box::new(Events::system(who)));
    all.push(e);
    e
}

/// The fields of a failed step on a file: `path=<path> err=<error>`, both quoted where needed.
pub fn io_fields(path: &std::path::Path, err: &dyn std::fmt::Display) -> String {
    format!("path={} err={}", q(&path.to_string_lossy()), q(&err.to_string()))
}

/// Control characters as spaces: an event line stays one kernel log record (an assert's message holds newlines).
pub fn flat(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// A field value quoted when it holds spaces, `=` or quotes (event lines stay one `k=v` list).
pub fn q(s: &str) -> String {
    if s.is_empty() || s.contains([' ', '=', '"']) { format!("{s:?}") } else { s.to_string() }
}

/// A service's free-text line `<who>: <msg>`, the shape its lines had before B6 events (the journal and the
/// scenarios read them as they are): one record in /dev/kmsg at `level` (None: no prefix, the kernel's default
/// Info), opened for this one line, or the line on stderr when the kernel log cannot be written (not root, the
/// host).
pub fn line(who: &str, level: Option<Level>, msg: &str) {
    let line = format!("{who}: {msg}\n");
    let prio = level.map_or(String::new(), |l| format!("<{}>", l as u8));
    let sent = OpenOptions::new().write(true).open("/dev/kmsg").and_then(|mut f| f.write_all(format!("{prio}{line}").as_bytes())).is_ok();
    if !sent {
        eprint!("{line}");
    }
}

/// [`line`] through a handle opened once ([`Lines::open`]), for a service that closes the file system behind it (a
/// seccomp filter, the drop of root) before its later lines. Not opened (a host run, no kernel log), stderr.
pub struct Lines {
    who: &'static str,
    kmsg: OnceLock<Mutex<File>>,
}

impl Lines {
    pub const fn new(who: &'static str) -> Lines {
        Lines { who, kmsg: OnceLock::new() }
    }

    /// Opens /dev/kmsg for the later lines; false when it cannot be opened (the lines go to stderr) or was already.
    pub fn open(&self) -> bool {
        match OpenOptions::new().write(true).open("/dev/kmsg") {
            Ok(f) => self.kmsg.set(Mutex::new(f)).is_ok(),
            Err(_) => false,
        }
    }

    pub fn info(&self, msg: &str) {
        self.emit(Level::Info, msg);
    }

    pub fn warn(&self, msg: &str) {
        self.emit(Level::Warn, msg);
    }

    fn emit(&self, level: Level, msg: &str) {
        let line = format!("{}: {msg}\n", self.who);
        let sent = self.kmsg.get().is_some_and(|m| m.lock().is_ok_and(|mut f| f.write_all(format!("<{}>{line}", level as u8).as_bytes()).is_ok()));
        if !sent {
            eprint!("{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An event emitted once is written once per name and text across clones of a handle; plain emit always writes.
    #[test]
    fn emit_once_writes_each_name_once_across_clones() {
        let (ev, lines) = Events::capture("t");
        let other = ev.clone();
        ev.emit_once(Level::Warn, "poll.failed", "err=EIO");
        other.emit_once(Level::Warn, "poll.failed", "err=EIO");
        ev.emit_once(Level::Warn, "read.failed", "err=EIO");
        ev.emit(Level::Warn, "poll.failed", "err=again");
        assert_eq!(*lines.lock().unwrap(), ["t poll.failed err=EIO", "t read.failed err=EIO", "t poll.failed err=again"]);
    }

    /// emit_once writes the same name again when its text differs (another path or error), never the same pair twice.
    #[test]
    fn emit_once_writes_a_new_failure_of_the_same_name() {
        let (ev, lines) = Events::capture("t");
        ev.emit_once(Level::Warn, "token.failed", "path=/a err=EIO");
        ev.emit_once(Level::Warn, "token.failed", "path=/b err=EIO");
        ev.emit_once(Level::Warn, "token.failed", "path=/a err=EACCES");
        ev.emit_once(Level::Warn, "token.failed", "path=/a err=EIO");
        assert_eq!(*lines.lock().unwrap(), ["t token.failed path=/a err=EIO", "t token.failed path=/b err=EIO", "t token.failed path=/a err=EACCES"]);
    }

    /// The once-set holds at most ONCE_KEPT pairs; when full it starts over, so a lasting failure is said again.
    #[test]
    fn emit_once_keeps_a_bounded_set_and_says_a_lasting_failure_again_after_it_starts_over() {
        let (ev, lines) = Events::capture("t");
        for i in 0..ONCE_KEPT {
            ev.emit_once(Level::Warn, "read.failed", &format!("path=/{i}"));
        }
        ev.emit_once(Level::Warn, "read.failed", "path=/0");
        assert_eq!(lines.lock().unwrap().len(), ONCE_KEPT);
        ev.emit_once(Level::Warn, "read.failed", "path=/new");
        ev.emit_once(Level::Warn, "read.failed", "path=/0");
        ev.emit_once(Level::Warn, "read.failed", "path=/0");
        assert_eq!(ev.once.lock().unwrap().len(), 2);
        let v = lines.lock().unwrap();
        assert_eq!(v[ONCE_KEPT..], ["t read.failed path=/new", "t read.failed path=/0"]);
    }

    /// A value with a space or an empty value is quoted, and an event without fields is its name alone.
    #[test]
    fn values_with_spaces_are_quoted_and_empty_fields_add_nothing() {
        assert_eq!(q("abc"), "abc");
        assert_eq!(q("a b"), "\"a b\"");
        assert_eq!(q(""), "\"\"");
        let (ev, lines) = Events::capture("t");
        ev.emit(Level::Info, "night.start", "");
        assert_eq!(*lines.lock().unwrap(), ["t night.start"]);
    }

    /// shared() gives the same handle for the same name and another one for another name.
    #[test]
    fn shared_gives_one_handle_per_who() {
        let a = shared("svcevents-test-a");
        assert!(std::ptr::eq(a, shared("svcevents-test-a")));
        assert!(!std::ptr::eq(a, shared("svcevents-test-b")));
        assert_eq!(shared("svcevents-test-b").who, "svcevents-test-b");
    }

    /// io_fields writes path= and err= and quotes a path or error text with a space in it.
    #[test]
    fn io_fields_quote_what_needs_it() {
        let e = std::io::Error::from_raw_os_error(2);
        assert_eq!(io_fields(std::path::Path::new("/a b"), &e), format!("path=\"/a b\" err={:?}", e.to_string()));
        assert_eq!(io_fields(std::path::Path::new("/a"), &"EIO"), "path=/a err=EIO");
    }
}
