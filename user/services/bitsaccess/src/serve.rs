//! `bitsaccess serve` (init starts it as uid 0): keeps the log in memory until /data can be written (then on
//! /data), switches the kernel's recording as `access.enabled` says, reads `/dev/bitsos/access` twice a second,
//! keeps the entries (`store`), answers `/run/bitsos/access.sock` for root and the desktop (`peer`), and registers
//! the MCP tool `access_log` (the kernel offers it only to a client with full access, MC-10; its local door only to
//! the assistant). Settings are read again every 10 s and at once when settingsd says an `access.*` key changed
//! (its watch), the days written every 30 s and retention applied every 10 minutes.
//!
//! Until settingsd answered once, nothing is read from the node and the kernel's switch is left alone (it records
//! from boot; its rings keep the first records and count what they cannot keep): what Georg switched off must not
//! be stored because settingsd started late. After `SETTINGS_WAIT` without an answer the defaults hold.

use crate::kernel;
use crate::model::Entry;
use crate::peer;
use crate::query;
use crate::settings::{self, Settings};
use crate::store::Store;
use crate::{DIR, NODE, SOCKET, now_ms};
use mcpreg::{Json, Reply, Safety, Service, Tool};
use std::fs;
use settingsd::peer::Seen;
use settingsd::server::{Line, read_line};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long the log waits for settingsd before its defaults hold.
pub const SETTINGS_WAIT: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct State {
    pub store: Store,
    pub settings: Settings,
    /// settingsd answered every key once (until then `settings` are the defaults or only partly read).
    pub known: bool,
    /// settingsd said an `access.*` key changed: read them again now.
    pub reload: bool,
    /// What the last batch could not read, said once per change (a broken writer repeats it every batch).
    pub flaws: kernel::Flaws,
}

pub type Shared = Arc<Mutex<State>>;

fn log(m: &str) {
    svcevents::line("bitsaccess", None, m);
}

/// The longest request line: one JSON line `{id, op, args}` whose one free text is a program's path, at most
/// PATH_MAX (4096) bytes in Linux; bitspkgd's 64 KiB holds it many times over. A longer line is answered with an
/// error and skipped (settingsd's `read_line`), never kept.
pub const REQUEST_MAX: usize = 64 * 1024;
/// How long a client may rest between its requests (the page and the popup ask once per connection).
pub const IDLE: Duration = Duration::from_secs(10);
/// What a refused peer is told: where the log is read instead.
pub const REFUSAL: &str = "nur für den Desktop und root; der Assistent liest über sein Werkzeug access_log";

/// Entries a batch keeps: not this service's own (it reads and writes the log), not an ignored program's.
pub fn keep(entries: Vec<Entry>, s: &Settings, own_pid: u32) -> Vec<Entry> {
    entries.into_iter().filter(|e| e.pid != own_pid && !s.ignored(&e.exe)).collect()
}

/// One batch from the node (reads until the kernel's status line; whole lines each read).
fn read_batch(node: &mut impl Read) -> std::io::Result<String> {
    let mut text = String::new();
    let mut buf = vec![0u8; 256 << 10];
    for _ in 0..4096 {
        let n = node.read(&mut buf)?;
        text.push_str(&String::from_utf8_lossy(&buf[..n]));
        if n == 0 || kernel::complete(&text) {
            break;
        }
    }
    Ok(text)
}

fn switch(node: &mut impl Write, on: bool) {
    if let Err(e) = node.write_all(if on { b"on\n" } else { b"off\n" }) {
        log(&format!("could not switch the kernel's recording {}: {e}", if on { "on" } else { "off" }));
    }
}

/// One round of the reader: nothing before the settings are known (or `waited` reached `SETTINGS_WAIT`); then the
/// kernel switched as `access.enabled` says and, when on, one batch read and stored. Answers whether a batch was
/// stored.
pub fn round(state: &Shared, node: &mut (impl Read + Write), me: u32, was_on: &mut Option<bool>, waited: Duration) -> std::io::Result<bool> {
    let Ok((known, on)) = state.lock().map(|s| (s.known, s.settings.enabled)) else { return Ok(false) };
    if !known && waited < SETTINGS_WAIT {
        return Ok(false);
    }
    if *was_on != Some(on) {
        if !known {
            log(&format!("settingsd did not answer in {} s: the defaults hold", SETTINGS_WAIT.as_secs()));
        }
        switch(node, on);
        log(&format!("recording {}", if on { "on" } else { "off (access.enabled)" }));
        *was_on = Some(on);
        if let Ok(mut s) = state.lock() {
            s.store.on = on;
        }
    }
    if !on {
        return Ok(false);
    }
    let b = kernel::parse(&read_batch(node)?, now_ms());
    let Ok(mut s) = state.lock() else { return Ok(false) };
    for flaw in s.flaws.update(&b) {
        log(&flaw);
    }
    // Switched off while the batch was read: it is not kept (the next round switches the kernel off).
    if !s.settings.enabled {
        return Ok(false);
    }
    let entries = keep(b.entries, &s.settings, me);
    let roots = s.settings.private_roots.clone();
    s.store.on = b.on;
    s.store.lost = b.lost;
    s.store.add(entries, &roots, now_ms());
    Ok(true)
}

fn reader(state: Shared, mut node: fs::File) {
    let me = std::process::id();
    let started = Instant::now();
    let mut was_on: Option<bool> = None;
    loop {
        if let Err(e) = round(&state, &mut node, me, &mut was_on, started.elapsed()) {
            log(&format!("{NODE}: {e}; trying again in 10 s"));
            std::thread::sleep(Duration::from_secs(10));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// settingsd's watch of `access.*`: every change asks for a new read of the settings (the switch reaches the
/// kernel within a second instead of the 10 s poll).
fn watch_settings(state: Shared) {
    loop {
        if let Ok(s) = UnixStream::connect(settings::socket())
            && let Ok(mut w) = s.try_clone()
            && writeln!(w, r#"{{"op":"watch","prefix":"access."}}"#).is_ok()
        {
            for line in BufReader::new(s).lines() {
                let Ok(line) = line else { break };
                if !line.contains("\"watching\"")
                    && let Ok(mut st) = state.lock()
                {
                    st.reload = true;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// One connection a peer [`peer::seen`] let through, on its own thread: [`peer::settle`] (the file at the program's
/// path `at`, the compositor grant's `holder`), then one answer line per request line, each request within its
/// deadlines (`usys::paced`).
pub fn handle(stream: UnixStream, state: &Shared, seen: Seen, at: impl FnOnce(&str) -> Option<(u64, u64)>, holder: &dyn Fn() -> Result<Option<String>, String>) {
    let mut w = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => return log(&format!("sock.clone_failed: {e}; connection dropped")),
    };
    if let Err(why) = peer::settle(seen, at, holder) {
        return refuse(&w, &why);
    }
    let mut rd = match usys::paced::Paced::new(stream, IDLE) {
        Ok(p) => BufReader::new(p),
        Err(e) => return log(&format!("sock.deadline_failed: {e}; connection dropped")),
    };
    loop {
        usys::paced::start_line(&mut rd);
        let answer = match read_line(&mut rd, REQUEST_MAX) {
            Ok(Line::Text(line)) if line.trim().is_empty() => continue,
            Ok(Line::Text(line)) => match state.lock() {
                Ok(s) => query::answer(&s.store, &line, &s.settings.private_roots, now_ms()),
                // Poisoned: a thread panicked holding the log, and its panic message said so.
                Err(_) => Json::obj(vec![("error", Json::str("intern"))]).to_string(),
            },
            Ok(Line::TooLong) => Json::obj(vec![("error", Json::str(&format!("Anfrage länger als {REQUEST_MAX} Bytes")))]).to_string(),
            Ok(Line::End) => return,
            Err(e) => {
                if !usys::paced::deadline(&e) && !peer_gone(&e) {
                    log(&format!("sock.read_failed: {e}"));
                }
                return;
            }
        };
        if let Err(e) = writeln!(w, "{answer}") {
            if !peer_gone(&e) && !usys::paced::deadline(&e) {
                log(&format!("sock.write_failed: {e}"));
            }
            return;
        }
    }
}

/// A refused peer: the one refusal line (non-blocking: a peer that does not read it holds nobody up) and an event.
fn refuse(s: &UnixStream, why: &str) {
    log(&format!("sock.refused: {why}"));
    if let Err(e) = s.set_nonblocking(true) {
        log(&format!("sock.refusal_unsent: {e}"));
        return;
    }
    let mut w = s;
    if let Err(e) = writeln!(w, "{}", Json::obj(vec![("error", Json::str(REFUSAL))]))
        && !peer_gone(&e)
        && e.kind() != std::io::ErrorKind::WouldBlock
    {
        log(&format!("sock.refusal_unsent: {e}"));
    }
}

/// A write to a peer that already went (it closed or hung up): its absence, nothing to report.
fn peer_gone(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionReset, NotConnected};
    matches!(e.kind(), BrokenPipe | ConnectionReset | NotConnected)
}

fn listen(state: Shared, path: &str) {
    if let Err(e) = fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log(&format!("sock.stale_kept: {path}: {e}"));
    }
    let l = match UnixListener::bind(path) {
        Ok(l) => l,
        Err(e) => return log(&format!("{path}: {e}; no answers for the page")),
    };
    // Everyone may connect; the peer's uid and program decide (`peer`).
    use std::os::unix::fs::PermissionsExt;
    if let Err(e) = fs::set_permissions(path, fs::Permissions::from_mode(0o666)) {
        log(&format!("sock.mode_failed: {path}: {e}; only root can connect"));
    }
    let (mut spawn_failed, mut accept_failed) = (false, false);
    for s in l.incoming() {
        // A failing accept fails again at once (no descriptors left): said once per change.
        let s = match s {
            Ok(s) => {
                accept_failed = false;
                s
            }
            Err(e) => {
                if !std::mem::replace(&mut accept_failed, true) {
                    log(&format!("accept_failed: {path}: {e}; the next connection is tried"));
                }
                continue;
            }
        };
        // A stranger by uid is answered here and gets no thread.
        let seen = match peer::seen(&s, &settingsd::peer::ProcFs) {
            Ok(seen) => seen,
            Err(why) => {
                refuse(&s, &why);
                continue;
            }
        };
        let st = state.clone();
        // Without a thread the connection is dropped; under thread exhaustion every accept fails, so said once.
        match std::thread::Builder::new().name("bitsaccess-conn".into()).spawn(move || handle(s, &st, seen, usys::label::on_disk, &settingsd::vouch::holder_file)) {
            Ok(_) => spawn_failed = false,
            Err(e) if !spawn_failed => {
                log(&format!("thread_failed: bitsaccess-conn: {e}; connections are dropped"));
                spawn_failed = true;
            }
            Err(_) => {}
        }
    }
}

const TOOL_SCHEMA: &str = r#"{"type":"object","properties":{"op":{"type":"string","enum":["summary","events"],"description":"summary (default): per program its folders, hosts, devices and rights; events: the entries, newest first"},"since_s":{"type":"integer","minimum":1,"description":"how far back, in seconds (default 86400)"},"app":{"type":"string","description":"one program: its path or file name"},"kind":{"type":"string","description":"events: read write create unlink rename exec device connect listen accept netclose setid caps ptrace, or files/net/rights"},"max":{"type":"integer","minimum":1,"maximum":2000,"description":"events: at most this many (default 200)"}}}"#;

pub fn tools() -> Vec<Tool> {
    vec![Tool::new(
        "access_log",
        "Who did what (DB2, Durchblick): per program the folders it read and wrote, the hosts and ports it talked to (bytes per connection), the devices it opened (microphone, camera, sound, input, drives, GPU, USB) and rights it raised, kept on this machine up to 30 days. Times are unix ms. Only offered with Georg's full-access grant.",
        TOOL_SCHEMA,
        Safety::Read,
    )
    .expect("schema is JSON")]
}

/// The tool's answer (`op` summary or events), the socket's ops with the same arguments.
pub fn tool_answer(state: &Shared, args: &Json) -> Reply {
    let op = args.get("op").and_then(Json::as_str).unwrap_or("summary");
    if op != "summary" && op != "events" {
        return Reply::bad_argument("op: summary or events");
    }
    let req = Json::obj(vec![("id", Json::Num(0.0)), ("op", Json::str(op)), ("args", args.clone())]).to_string();
    match state.lock() {
        Ok(s) => Reply::text(query::answer(&s.store, &req, &s.settings.private_roots, now_ms())),
        // Poisoned: a thread panicked holding the log, and its panic message said so.
        Err(_) => Reply::text("bitsaccess: internal error".to_string()),
    }
}

fn mcp_loop(state: Shared) {
    let mut delay = 1;
    loop {
        let r = Service::connect(settings::OWNER).and_then(|mut s| {
            s.register(&tools())?;
            log("MCP tool access_log registered");
            delay = 1;
            s.serve(|c, _| {
                // A local program through MCP: the kernel's door lets only the assistant in (`peer::tool_caller`).
                if c.caller.is_some_and(|p| !peer::tool_caller(p.uid)) {
                    return Reply::bad_argument("access_log: only root and the session's user");
                }
                if c.name == "access_log" { tool_answer(&state, &c.arguments) } else { Reply::bad_argument(format!("unknown tool {}", c.name)) }
            })
        });
        if let Err(e) = r {
            log(&format!("MCP: {e}; retrying in {delay} s"));
        }
        std::thread::sleep(Duration::from_secs(delay));
        delay = (delay * 2).min(60);
    }
}

/// Whether /data can be written now; `said` keeps the last reason logged.
fn data_ready(said: &mut String) -> bool {
    let (state, unread) = bitsjournal::read_data_state();
    if let Some(e) = unread
        && e != *said
    {
        log(&format!("data_state.unreadable: {e}; kept in memory"));
        *said = e;
    }
    match state {
        bitsjournal::DataState::Ready => true,
        bitsjournal::DataState::Pending => false,
        bitsjournal::DataState::Never(why) => {
            if why != *said {
                log(&format!("no writable /data on this boot ({why}): kept in memory only"));
                *said = why;
            }
            false
        }
    }
}

fn say_trouble(store: &mut Store) {
    for t in store.trouble.drain(..) {
        log(&t);
    }
}

fn prepare(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(dir.join("days"))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

pub fn serve() -> i32 {
    let dir = Path::new(DIR);
    let node = match fs::OpenOptions::new().read(true).write(true).open(NODE) {
        Ok(f) => f,
        Err(e) => {
            log(&format!("{NODE}: {e} (a kernel without the access log?)"));
            return 1;
        }
    };
    let (set, note, bad) = settings::load(&settings::socket());
    if let Some(n) = &note {
        log(&format!("settings: {n}"));
    }
    for b in &bad {
        log(&format!("settings.bad_value: {b}"));
    }
    // The log runs from memory until /data can be written (a boot without /data still shows today).
    let store = Store::in_memory(dir);
    log(&format!("started: enabled={}, keep_days={}, max_mb={}{}", set.enabled, set.keep_days, set.max_mb, if note.is_some() { " (not from settingsd yet: waiting)" } else { "" }));
    let state: Shared = Arc::new(Mutex::new(State { store, settings: set, known: note.is_none(), reload: false, flaws: kernel::Flaws::default() }));
    // decision for Georg, cleanup-survey.md: a thread that cannot start leaves the service running without it
    // (no settings watch, no reader, no socket or no MCP tool) and nothing says so.
    let st = state.clone();
    let _ = std::thread::Builder::new().name("bitsaccess-watch".into()).spawn(move || watch_settings(st));
    let st = state.clone();
    let _ = std::thread::Builder::new().name("bitsaccess-read".into()).spawn(move || reader(st, node));
    let st = state.clone();
    let _ = std::thread::Builder::new().name("bitsaccess-sock".into()).spawn(move || listen(st, SOCKET));
    let st = state.clone();
    let _ = std::thread::Builder::new().name("bitsaccess-mcp".into()).spawn(move || mcp_loop(st));
    let (mut last_set, mut last_flush, mut last_retain) = (Instant::now(), Instant::now(), None::<Instant>);
    // Until settingsd answered once without a complaint (it may start after this service), asked every second.
    let (mut on_disk, mut said, mut last_note, mut last_bad) = (false, String::new(), note, bad);
    loop {
        if !on_disk && data_ready(&mut said) {
            match prepare(dir) {
                Ok(()) => {
                    on_disk = true;
                    if let Ok(mut s) = state.lock() {
                        s.store.load_disk();
                        log(&format!("{DIR}: {} days kept", s.store.days.len()));
                        say_trouble(&mut s.store);
                    }
                }
                Err(e) => log(&format!("{DIR}: {e}; kept in memory only")),
            }
        }
        std::thread::sleep(Duration::from_millis(250));
        let asked = state.lock().map(|mut s| std::mem::take(&mut s.reload)).unwrap_or(false);
        if asked || last_set.elapsed() >= Duration::from_secs(if last_note.is_some() { 1 } else { 10 }) {
            last_set = Instant::now();
            let (set, note, bad) = settings::load(&settings::socket());
            if note != last_note {
                log(&format!("settings: {}", note.as_deref().unwrap_or("read")));
            }
            if bad != last_bad {
                for b in &bad {
                    log(&format!("settings.bad_value: {b}"));
                }
                last_bad = bad;
            }
            if let Ok(mut s) = state.lock() {
                s.settings = set;
                s.known |= note.is_none();
            }
            last_note = note;
        }
        if !on_disk {
            if let Ok(mut s) = state.lock() {
                let now = now_ms();
                s.store.forget_before(now.saturating_sub(86_400_000));
            }
            continue;
        }
        if last_retain.is_none_or(|t| t.elapsed() >= Duration::from_secs(600))
            && let Ok(mut s) = state.lock()
        {
            last_retain = Some(Instant::now());
            let (keep, max) = (s.settings.keep_days, s.settings.max_bytes());
            let gone = s.store.retain(now_ms(), keep, max);
            if !gone.is_empty() {
                log(&format!("retention: removed the days {} (access.keep_days={keep}, access.max_mb={})", gone.join(" "), max >> 20));
            }
            say_trouble(&mut s.store);
        }
        if last_flush.elapsed() >= Duration::from_secs(30)
            && let Ok(mut s) = state.lock()
        {
            last_flush = Instant::now();
            if let Err(e) = s.store.flush() {
                log(&format!("{DIR}: not written: {e} (kept in memory, tried again)"));
            }
        }
    }
}
