//! WY-5b: changes from the settings page to settingsd (`set`, `undo`, and `register` for the per-workspace
//! Absicht keys of the Bühne, CR DS-3-4; user/services/settingsd/src/proto.rs). One
//! thread of its own sends them in order, one request per connection with the same 5 s limit as the reader (B4:
//! the frame loop never waits for settingsd). The answer comes back to the main loop as a German line for the page;
//! the new value itself arrives through the watch (`settings`), as every other change does, so the screen follows
//! settingsd and never a guess of it.
//!
//! `undo` in settingsd reverts the newest change of anyone (Claude, MCP, the page). Rückgängig on the page is
//! meant for the page's own changes, so the thread first reads the newest change an undo would revert
//! (`history`, the same rule as settingsd's journal: not an undo, not undone) and undoes it only when its source
//! is the page; else the page names the key and who changed it. A request that waited in the queue longer than
//! the limit (settingsd hung) is dropped, not applied late.
//!
//! RV-4: settingsd takes a change of the AI's settings (`ai.*`) from this program alone, by the kernel's identity
//! of the compositor; it cannot see input. So every such change, an undo that would revert one included, is sent
//! only when the click or key that made it was Georg's own (`real`): one check here for every caller, and an
//! injected `ui-act` click never makes bitscomp the writer.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mcpreg::Json;
use smithay::reexports::calloop::LoopHandle;
use smithay::reexports::calloop::channel::{self, Sender};

use crate::state::App;

const LIMIT: Duration = Duration::from_secs(5);
/// Shown as the source of the change in settingsd's history.
pub const SOURCE: &str = "einstellungen";

#[derive(Clone, Debug, PartialEq)]
pub enum Req {
    /// `confirmed`: Georg said "Ändern" in the page's dialog (WY-10); settingsd's `confirmed` for a confirm key.
    Set { key: String, value: Json, confirmed: bool },
    /// `confirmed`: the change Georg confirmed the undo of in the dialog. The thread sends the undo only while
    /// the history still names that change (key and seq) as the newest, and the undo names its seq
    /// (`expect_seq`, WY-10/2): a change by another program between that check and the undo is refused by
    /// settingsd (`changed_meanwhile`) instead of being undone.
    Undo { confirmed: Option<Sure> },
    /// CR DS-3-4: bitscomp's own keys (owner bitscomp, in the shared `desktop` namespace): the Absicht headline of
    /// each workspace, as (key, workspace name).
    Register { keys: Vec<(String, String)> },
    /// GM-6a: bitscomp's own typed keys (the sofa mode's of sofa-mode.md §6), each a full settingsd definition.
    Defs { keys: Vec<Json> },
    /// CL-5: a provider's key Georg typed on the page "KI". It goes as a confirmed change (INT-CL3T: a secret is
    /// written by its owner's program or confirmed) and only while `whilst` (address, kind, place as the page
    /// showed them when he began to type) still holds: settingsd's `while`.
    Secret { key: String, value: Hidden, whilst: Vec<(String, Json)> },
    /// CL-5: a key back to its default (a stored provider key removed); `confirmed` as for `Set`.
    Reset { key: String, confirmed: bool },
    /// CL-5: a change Georg confirmed in a dialog of the page "KI", sent only while `whilst` still holds
    /// (settingsd's `while`): the list of providers as the dialog was built from it, so his yes never removes
    /// more than the dialog named.
    Guarded { key: String, value: Json, whilst: Vec<(String, Json)> },
    /// EINS-B (PLAN K8): bitscomp's keys below `prefix` unregistered and their stored values dropped.
    Unregister { prefix: String },
    /// AS-3: settingsd's list of the usable animation sets (`page_anim::offer`, its op `choices`).
    Choices(Json),
}

/// A secret on its way to settingsd: no Debug output, no log line and no page text ever shows it, and its bytes
/// are overwritten when it is dropped.
#[derive(Clone, PartialEq)]
pub struct Hidden(String);

impl Hidden {
    pub fn new(s: String) -> Hidden {
        Hidden(s)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// STB: the sudo password dialog types into one (room reserved, so a typed password is not copied around).
    pub fn typed() -> Hidden {
        Hidden(String::with_capacity(256))
    }
    /// False (nothing added) when `c` does not fit the room `typed` reserved: the dialog says so.
    #[must_use]
    pub fn push(&mut self, c: char) -> bool {
        let fits = self.0.len() + c.len_utf8() <= self.0.capacity();
        if fits {
            self.0.push(c);
        }
        fits
    }
    pub fn pop(&mut self) {
        self.0.pop();
    }
    pub fn chars(&self) -> usize {
        self.0.chars().count()
    }
    /// The text itself, only for the one place it goes (sudo's standard input, bitsinstall's first password).
    pub fn secret(&self) -> &str {
        &self.0
    }

    fn is_in(&self, text: &str) -> bool {
        !self.0.is_empty() && text.contains(self.0.as_str())
    }
}

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        wipe(std::mem::take(&mut self.0));
    }
}

/// Overwrites a text that held a secret before its memory goes back.
pub fn wipe(s: String) {
    wipe_bytes(&mut s.into_bytes());
}

/// Overwrites bytes that held a secret or a clipboard's text (the write is kept: `black_box`).
pub fn wipe_bytes(b: &mut [u8]) {
    b.fill(0);
    std::hint::black_box(&*b);
}

/// The change an undo dialog was confirmed for.
#[derive(Clone, Debug, PartialEq)]
pub struct Sure {
    pub key: String,
    /// settingsd's journal `seq` (None: the history line had none).
    pub seq: Option<u64>,
}

impl Req {
    pub fn set(key: &str, value: Json) -> Req {
        Req::Set { key: key.into(), value, confirmed: false }
    }

    pub const UNDO: Req = Req::Undo { confirmed: None };
}

/// settingsd wants a confirmation (`needs_confirm`): the request to send after the page's dialog (already
/// confirmed), its key and the value it would set (`Json::Null`: the key's default).
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub req: Req,
    pub key: String,
    pub to: Json,
    /// STB: settingsd answered `needs_root`: the page asks for the sudo password and the root helper sends `req`
    /// (`sudo_app`), not a confirmation.
    pub root: bool,
}

/// settingsd's answer for the page of `pid`.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub pid: u32,
    pub ok: bool,
    /// The German line for the page (the key's own text is put in by the page).
    pub key: Option<String>,
    pub text: String,
    /// The answer was `needs_confirm`: what the page asks Georg before it sends it again.
    pub ask: Option<Ask>,
}

/// The page, the request, when it was queued, and whether the input that made it was Georg's own.
type Queued = (u32, Req, Instant, bool);

pub struct Writer {
    tx: mpsc::Sender<Queued>,
}

impl Writer {
    /// Queues a change that no input of Georg's made (bitscomp's own keys, its folds and registrations): it never
    /// reaches the AI's settings. False when the thread has ended.
    pub fn send(&self, pid: u32, r: Req) -> bool {
        self.send_by_hand(pid, r, false)
    }

    /// Queues a change made by the click or key being handled; `real`: that input was Georg's own.
    pub fn send_by_hand(&self, pid: u32, r: Req, real: bool) -> bool {
        self.tx.send((pid, r, Instant::now(), real)).is_ok()
    }

    /// A writer whose queue a test reads (no thread, no socket).
    #[cfg(test)]
    pub fn for_test() -> (Writer, mpsc::Receiver<Queued>) {
        let (tx, rx) = mpsc::channel();
        (Writer { tx }, rx)
    }
}

pub fn start(handle: &LoopHandle<'static, App>, socket: String) -> Result<Writer, String> {
    let (done_tx, done_rx) = channel::channel::<Done>();
    handle
        .insert_source(done_rx, |ev, _, app| {
            if let channel::Event::Msg(d) = ev {
                app.page_done(d);
            }
        })
        .map_err(|e| e.to_string())?;
    let (tx, rx) = mpsc::channel::<Queued>();
    std::thread::Builder::new()
        .name("bitscomp-settings-write".into())
        .spawn(move || run(&socket, &rx, &done_tx))
        .map_err(|e| format!("settings writer: {e}"))?;
    Ok(Writer { tx })
}

fn run(socket: &str, rx: &mpsc::Receiver<Queued>, tx: &Sender<Done>) {
    while let Ok((pid, r, queued, real)) = rx.recv() {
        let waited = queued.elapsed();
        let d = if waited > LIMIT {
            eprintln!("bitscomp: settings change dropped after {} ms in the queue: {}", waited.as_millis(), logged_line(&r));
            Done { pid, ok: false, key: key_of(&r), text: "Nicht geändert: der Einstellungsdienst war zu langsam.".into(), ask: None }
        } else {
            one(socket, pid, &r, real)
        };
        if tx.send(d).is_err() {
            return;
        }
    }
}

fn key_of(r: &Req) -> Option<String> {
    match r {
        Req::Set { key, .. } | Req::Secret { key, .. } | Req::Reset { key, .. } | Req::Guarded { key, .. } => Some(key.clone()),
        Req::Undo { .. } => None,
        Req::Register { keys } => keys.first().map(|(k, _)| k.clone()),
        Req::Defs { keys } => keys.first().and_then(|d| d.get("key")).and_then(Json::as_str).map(String::from),
        Req::Unregister { prefix } => Some(prefix.clone()),
        Req::Choices(_) => Some(crate::page_anim::KEY.into()),
    }
}

/// A key of the AI's settings (`ai.*`, settingsd's `rules::desk_only`).
fn is_ai(key: &str) -> bool {
    key == "ai" || key.starts_with("ai.")
}

/// The key of the AI's settings `r` would change (an undo's is known only from the history).
fn ai_key(r: &Req) -> Option<String> {
    let all: Vec<String> = match r {
        Req::Register { keys } => keys.iter().map(|(k, _)| k.clone()).collect(),
        Req::Defs { keys } => keys.iter().filter_map(|d| d.get("key").and_then(Json::as_str).map(String::from)).collect(),
        Req::Undo { .. } => Vec::new(),
        other => key_of(other).into_iter().collect(),
    };
    all.into_iter().find(|k| is_ai(k))
}

/// The Sofa's line for a change of the AI's settings: they are the desktop page's, whatever the pad pressed.
pub const ONLY_ON_THE_PAGE: &str = "Nicht geändert: die Einstellungen der KI änderst du nur auf der Seite „KI“ der Oberfläche.";

/// The refusal of a change of the AI's settings that no input of Georg's on the page „KI“ made (RV-4). The
/// Sofa's requests are never that, whoever pressed: it says where instead of doubting his hand.
fn not_by_hand(pid: u32, key: &str) -> Done {
    let sofa = pid == crate::sofa_settings::SOFA_PID;
    let why = if sofa { "from the Sofa (the AI's settings are the page KI's)" } else { "from input that is not Georg's own" };
    eprintln!("bitscomp: settings: {key} {why} refused (only his own hand on the page KI changes the AI's settings)");
    let text = if sofa { ONLY_ON_THE_PAGE } else { crate::ki_ask::REAL_INPUT };
    Done { pid, ok: false, key: Some(key.to_string()), text: text.into(), ask: None }
}

fn one(socket: &str, pid: u32, r: &Req, real: bool) -> Done {
    if let Some(k) = ai_key(r).filter(|_| !real) {
        return not_by_hand(pid, &k);
    }
    let mut undoing = None;
    if let Req::Undo { confirmed } = r {
        match newest_undoable(socket) {
            Ok(e) => {
                if let Some(no) = undo_refused(pid, confirmed.as_ref(), e.as_ref()) {
                    return no;
                }
                if let Some(e) = e.as_ref().filter(|e| !real && is_ai(&e.key)) {
                    return not_by_hand(pid, &e.key);
                }
                // Nothing the history names: an undo sent blind could take a change settingsd made meanwhile
                // (a provider's roles, a migration at the stick's return), an AI setting among them.
                if e.is_none() && !real {
                    return Done { pid, ok: false, key: None, text: NOTHING_TO_UNDO.into(), ask: None };
                }
                undoing = e;
            }
            Err(e) => {
                eprintln!("bitscomp: settings history failed: {e}");
                return Done { pid, ok: false, key: None, text: "Der Einstellungsdienst antwortet nicht.".into(), ask: None };
            }
        }
    }
    // The undo names the change checked above: one written meanwhile is `changed_meanwhile`, not undone.
    let line = match (r, &undoing) {
        (Req::Undo { confirmed }, Some(e)) => undo_line(confirmed.is_some(), e.seq),
        _ => request_line(r),
    };
    let mut d = match request(socket, &line) {
        Ok(j) => answer(pid, r, &j),
        Err(e) => {
            eprintln!("bitscomp: settings change failed: {e}");
            Done { pid, ok: false, key: key_of(r).filter(|_| matches!(r, Req::Secret { .. })), text: "Der Einstellungsdienst antwortet nicht.".into(), ask: None }
        }
    };
    if matches!(r, Req::Secret { .. }) {
        wipe(line);
    }
    if !d.ok {
        eprintln!("bitscomp: settingsd refused {}: {}", logged_line(r), d.text);
    }
    // An undo of a confirm key: the page asks first, naming the key and the value it goes back to.
    if let (Some(a), Some(e)) = (d.ask.as_mut(), undoing) {
        a.key = e.key.clone();
        a.to = e.old;
        a.req = Req::Undo { confirmed: Some(Sure { key: e.key.clone(), seq: e.seq }) };
        d.key = Some(e.key);
    }
    d
}

/// Why the page's undo is not sent, given the change `undo n=1` would revert now (`newest`) and the change Georg
/// confirmed the undo of (`confirmed`, None: not confirmed yet).
pub fn undo_refused(pid: u32, confirmed: Option<&Sure>, newest: Option<&Entry>) -> Option<Done> {
    let no = |key: &str, text: String| Some(Done { pid, ok: false, key: Some(key.to_string()), text, ask: None });
    match (newest, confirmed) {
        (Some(e), _) if e.source != SOURCE => {
            eprintln!("bitscomp: page undo refused: the newest change ({} by {:?}) is not the page's", e.key, e.source);
            no(&e.key, foreign(&e.source))
        }
        (Some(e), Some(c)) if c.key != e.key || c.seq != e.seq => {
            eprintln!("bitscomp: confirmed undo of {} seq {:?} not sent: the newest change is now {} seq {:?}", c.key, c.seq, e.key, e.seq);
            no(&e.key, MEANWHILE.into())
        }
        // Nothing to check the confirmation against: it is not sent blind.
        (None, Some(c)) => {
            eprintln!("bitscomp: confirmed undo of {} not sent: the history names no undoable change", c.key);
            no(&c.key, MEANWHILE.into())
        }
        _ => None,
    }
}

/// The page's line when there is no change left to undo.
pub const NOTHING_TO_UNDO: &str = "Nichts mehr rückgängig zu machen.";

/// The answer line of a `Reset` settingsd took.
pub const DONE_RESET: &str = "Zurückgesetzt";

/// The page's line when settingsd does not take this bitscomp as the screen's for the AI's settings (a second
/// bitscomp, or the kernel's word on the screen could not be read).
pub const NOT_THE_SCREENS: &str = "Nicht geändert: der Einstellungsdienst nimmt die Einstellungen der KI nur von der Oberfläche, die gerade den Bildschirm hat.";

/// The page's line for a system setting (kernel, logs): settingsd takes it from root alone.
pub const NEEDS_ROOT: &str = "Nicht geändert: das ist eine Systemeinstellung, die nur root ändert (mit dem sudo-Passwort).";

/// The page's line when a confirmed undo no longer matches the newest change.
pub const MEANWHILE: &str = "inzwischen neu geändert: nichts rückgängig gemacht.";

/// CL-5: the page's line when the list of providers is no longer the one a removal's dialog was built from.
/// A confirmed change whose value changed elsewhere while the dialog was open.
pub const GUARD_MOVED: &str = "Der Wert hat sich inzwischen anderswo geändert: nichts geändert, bitte neu ansehen.";
pub const LIST_MOVED: &str = "Die Liste der Anbieter hat sich geändert: nichts entfernt, bitte neu ansehen.";

/// The page's line when the newest change came from someone else.
pub fn foreign(source: &str) -> String {
    let who = match source {
        "" | "socket" | "cli" => "einem anderen Programm".to_string(),
        s => format!("„{s}“"),
    };
    format!("zuletzt geändert von {who}, nicht auf dieser Seite: nicht rückgängig gemacht.")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub key: String,
    pub source: String,
    /// The value an undo goes back to (`Json::Null`: the default).
    pub old: Json,
    pub seq: Option<u64>,
}

/// The change settingsd's `undo n=1` reverts now (journal.rs `undo_candidates`), read from `history`; `None`
/// when there is none. The window grows until it is found or the history ends (no fixed depth, R1).
fn newest_undoable(socket: &str) -> Result<Option<Entry>, String> {
    let mut n = 32usize;
    loop {
        let line = Json::obj(vec![("op", Json::str("history")), ("n", Json::Num(n as f64))]).to_string();
        let j = request(socket, &line)?;
        let (found, more) = undoable_in(&j, n)?;
        if found.is_some() || !more {
            return Ok(found);
        }
        n = n.saturating_mul(4);
    }
}

/// The newest undoable entry in a `history` answer of `n` asked, and whether older entries may follow.
pub fn undoable_in(j: &Json, n: usize) -> Result<(Option<Entry>, bool), String> {
    if j.get("ok").and_then(Json::as_bool) != Some(true) {
        return Err(format!("history refused: {j}"));
    }
    let es = j.get("entries").and_then(Json::as_array).ok_or("history without entries")?;
    let s = |e: &Json, k: &str| e.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let hit = es.iter().find(|e| s(e, "op") != "undo" && e.get("undone").and_then(Json::as_bool) != Some(true));
    let old = |e: &Json| e.get("old").cloned().unwrap_or(Json::Null);
    let seq = |e: &Json| e.get("seq").and_then(Json::as_i64).and_then(|q| u64::try_from(q).ok());
    Ok((hit.map(|e| Entry { key: s(e, "key"), source: s(e, "source"), old: old(e), seq: seq(e) }), es.len() >= n))
}

/// GM-6d: the secrets bitscomp writes (the sofa mode's Wi-Fi password): their value never reaches a log line.
pub const SECRETS: [&str; 1] = ["net.wifi.psk"];

/// CL-5: a key whose value never reaches a log line: the listed ones and every provider's key
/// (`ai.provider.<id>.key`), whatever the request that carries it.
pub fn is_secret(key: &str) -> bool {
    SECRETS.contains(&key) || key.strip_prefix("ai.provider.").and_then(|r| r.strip_suffix(".key")).is_some_and(|id| !id.is_empty() && !id.contains('.'))
}

/// The request line as the log shows it: a secret's value is `***`.
pub fn logged_line(r: &Req) -> String {
    match r {
        Req::Set { key, confirmed, .. } if is_secret(key) => {
            request_line(&Req::Set { key: key.clone(), value: Json::str("***"), confirmed: *confirmed })
        }
        Req::Secret { key, whilst, .. } => request_line(&Req::Secret { key: key.clone(), value: Hidden::new("***".into()), whilst: whilst.clone() }),
        _ => request_line(r),
    }
}

pub fn request_line(r: &Req) -> String {
    match r {
        Req::Set { key, value, confirmed } => {
            let mut v =
                vec![("op", Json::str("set")), ("key", Json::str(key)), ("value", value.clone()), ("source", Json::str(SOURCE))];
            if *confirmed {
                v.push(("confirmed", Json::Bool(true)));
            }
            Json::obj(v)
        }
        Req::Undo { confirmed } => return undo_line(confirmed.is_some(), confirmed.as_ref().and_then(|c| c.seq)),
        Req::Register { keys } => {
            let defs = keys.iter().map(|(k, name)| absicht_def(k, name)).collect();
            Json::obj(vec![("op", Json::str("register")), ("owner", Json::str(OWNER)), ("keys", Json::Arr(defs))])
        }
        Req::Defs { keys } => Json::obj(vec![("op", Json::str("register")), ("owner", Json::str(OWNER)), ("keys", Json::Arr(keys.clone()))]),
        Req::Unregister { prefix } => Json::obj(vec![("op", Json::str("unregister")), ("owner", Json::str(OWNER)), ("prefix", Json::str(prefix)), ("forget", Json::Bool(true))]),
        Req::Choices(line) => line.clone(),
        Req::Secret { key, value, whilst } => Json::obj(vec![
            ("op", Json::str("set")),
            ("key", Json::str(key)),
            ("value", Json::str(&value.0)),
            ("source", Json::str(SOURCE)),
            ("confirmed", Json::Bool(true)),
            ("while", Json::obj(whilst.iter().map(|(k, v)| (k.as_str(), v.clone())).collect())),
        ]),
        Req::Reset { key, confirmed } => {
            let mut v = vec![("op", Json::str("reset")), ("key", Json::str(key)), ("source", Json::str(SOURCE))];
            if *confirmed {
                v.push(("confirmed", Json::Bool(true)));
            }
            Json::obj(v)
        }
        Req::Guarded { key, value, whilst } => Json::obj(vec![
            ("op", Json::str("set")),
            ("key", Json::str(key)),
            ("value", value.clone()),
            ("source", Json::str(SOURCE)),
            ("confirmed", Json::Bool(true)),
            ("while", Json::obj(whilst.iter().map(|(k, v)| (k.as_str(), v.clone())).collect())),
        ]),
    }
    .to_string()
}

/// An undo of the newest change, `expect`: the journal number it must be (settingsd's `expect_seq`).
fn undo_line(confirmed: bool, expect: Option<u64>) -> String {
    let mut v = vec![("op", Json::str("undo")), ("n", Json::Num(1.0)), ("source", Json::str(SOURCE))];
    if confirmed {
        v.push(("confirmed", Json::Bool(true)));
    }
    if let Some(q) = expect {
        v.push(("expect_seq", Json::Num(q as f64)));
    }
    Json::obj(v).to_string()
}

/// The owner bitscomp registers its keys as (settingsd checks it against the key's applier).
pub const OWNER: &str = "bitscomp";

/// One Absicht key: free text up to 400 bytes (about 200 characters with umlauts), empty by default (no headline).
fn absicht_def(key: &str, name: &str) -> Json {
    let text = Json::obj(vec![
        ("de", Json::str(&format!("Absicht des Arbeitsraums „{name}“ (Überschrift auf der Bühne; leer: keine)"))),
        ("en", Json::str(&format!("Intent of workspace \"{name}\" (headline on the stage; empty: none)"))),
    ]);
    Json::obj(vec![
        ("key", Json::str(key)),
        ("schema", Json::obj(vec![("type", Json::str("text")), ("max_bytes", Json::Num(400.0))])),
        ("default", Json::str("")),
        ("text", text),
        ("restart", Json::str("none")),
        ("safety", Json::str("normal")),
    ])
}

fn request(socket: &str, line: &str) -> Result<Json, String> {
    let mut s = UnixStream::connect(socket).map_err(|e| format!("{socket}: {e}"))?;
    s.set_read_timeout(Some(LIMIT)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(LIMIT)).map_err(|e| e.to_string())?;
    writeln!(s, "{line}").map_err(|e| e.to_string())?;
    let mut out = String::new();
    BufReader::new(s).read_line(&mut out).map_err(|e| e.to_string())?;
    Json::parse(out.trim()).map_err(|e| format!("answer is not JSON: {e}"))
}

/// The page's line for settingsd's answer `j` to `r`.
pub fn answer(pid: u32, r: &Req, j: &Json) -> Done {
    let ok = j.get("ok").and_then(Json::as_bool) == Some(true);
    if !ok {
        let code = j.get("error").and_then(Json::as_str).unwrap_or("");
        let msg = j.get("message").and_then(Json::as_str).unwrap_or("");
        // A refusal never repeats a secret it was sent (settingsd does not; this holds whatever it answers).
        let msg = match r {
            Req::Secret { value, .. } if value.is_in(msg) => "der Wert wurde abgelehnt",
            _ => msg,
        };
        let text = match code {
            "nothing_to_undo" => NOTHING_TO_UNDO.to_string(),
            "changed_meanwhile" if matches!(r, Req::Secret { .. }) => {
                "Nicht gespeichert: Adresse, Art oder Ort haben sich geändert, während du getippt hast. Bitte ansehen und neu eingeben.".to_string()
            }
            "changed_meanwhile" if matches!(r, Req::Guarded { key, .. } if key == crate::ki::LIST) => LIST_MOVED.to_string(),
            "changed_meanwhile" if matches!(r, Req::Guarded { .. }) => GUARD_MOVED.to_string(),
            // A stored key binds address, kind and place: settingsd's sentence names console commands, the
            // page says the same with its own buttons.
            "key_bound" => key_of(r).as_deref().and_then(crate::ki::provider_of).map_or_else(|| msg.to_string(), |(id, _)| crate::ki_kinds::key_bound(id)),
            // CL-5: settingsd's own German sentence, as it is (INT-CL-4: this bitscomp's yes does not count, it
            // does not hold the screen).
            "not_confirmer" => msg.to_string(),
            // RV-4: settingsd did not take this bitscomp for the one that holds the screen.
            "not_desktop" => NOT_THE_SCREENS.to_string(),
            // A system setting (settingsd's rules.rs): root's alone.
            "needs_root" => NEEDS_ROOT.to_string(),
            "changed_meanwhile" => MEANWHILE.to_string(),
            "not_undoable" if msg.is_empty() => NOTHING_TO_UNDO.to_string(),
            "not_undoable" => format!("Nicht rückgängig zu machen: {msg}"),
            "bad_value" | "bad_request" => format!("Abgelehnt: {msg}"),
            "" => "Der Einstellungsdienst hat nicht geantwortet.".to_string(),
            "unknown_key" => format!("Unbekannte Einstellung: {msg}"),
            "needs_confirm" => format!("Braucht eine Bestätigung: {msg}"),
            _ => format!("Abgelehnt ({code}): {msg}"),
        };
        // Asked again only when this request was not confirmed yet (a confirmed one refused stays refused).
        let ask = match r {
            Req::Set { key, value, confirmed: false } if code == "needs_confirm" => {
                Some(Ask { req: Req::Set { key: key.clone(), value: value.clone(), confirmed: true }, key: key.clone(), to: value.clone(), root: false })
            }
            // A reset back to a default that gives the assistant more freedom (settingsd's leash): asked like a set.
            Req::Reset { key, confirmed: false } if code == "needs_confirm" => {
                Some(Ask { req: Req::Reset { key: key.clone(), confirmed: true }, key: key.clone(), to: Json::Null, root: false })
            }
            // The thread fills in the key and its old value from the history it read.
            Req::Undo { confirmed: None } if code == "needs_confirm" => Some(Ask { req: Req::UNDO, key: String::new(), to: Json::Null, root: false }),
            // STB: a system setting goes again through sudo (the page's password dialog, then the root helper).
            Req::Set { key, value, .. } if code == "needs_root" => Some(Ask { req: r.clone(), key: key.clone(), to: value.clone(), root: true }),
            Req::Reset { key, .. } if code == "needs_root" => Some(Ask { req: r.clone(), key: key.clone(), to: Json::Null, root: true }),
            Req::Undo { confirmed: Some(c) } if code == "needs_root" => Some(Ask { req: r.clone(), key: c.key.clone(), to: Json::Null, root: true }),
            _ => None,
        };
        let key = match r {
            Req::Undo { confirmed: Some(c) } if code == "changed_meanwhile" => Some(c.key.clone()),
            _ => key_of(r),
        };
        return Done { pid, ok, key, text, ask };
    }
    match r {
        Req::Set { key, .. } | Req::Guarded { key, .. } => Done { pid, ok, key: Some(key.clone()), text: "Geändert".into(), ask: None },
        Req::Secret { key, .. } => Done { pid, ok, key: Some(key.clone()), text: "Gespeichert".into(), ask: None },
        Req::Reset { key, .. } => Done { pid, ok, key: Some(key.clone()), text: DONE_RESET.into(), ask: None },
        Req::Register { .. } | Req::Defs { .. } => Done { pid, ok, key: key_of(r), text: "Angemeldet".into(), ask: None },
        Req::Unregister { .. } => Done { pid, ok, key: key_of(r), text: "Abgemeldet".into(), ask: None },
        Req::Choices(_) => Done { pid, ok, key: key_of(r), text: "Gemeldet".into(), ask: None },
        Req::Undo { .. } => {
            let key = j
                .get("undone")
                .and_then(Json::as_array)
                .and_then(|a| a.first())
                .and_then(|e| e.get("key"))
                .and_then(Json::as_str)
                .map(String::from);
            if let Req::Undo { confirmed: Some(c) } = r
                && key.as_deref() != Some(c.key.as_str())
            {
                // The window WY-10/2 closes: another program changed something between the check and the undo.
                eprintln!("bitscomp: confirmed undo of {} undid {key:?} instead (changed meanwhile)", c.key);
                return Done { pid, ok, key, text: format!("Achtung: inzwischen geändert, statt {} rückgängig gemacht", c.key), ask: None };
            }
            Done { pid, ok, key, text: "Rückgängig gemacht".into(), ask: None }
        }
    }
}

#[cfg(test)]
#[path = "settings_write_tests.rs"]
mod tests;
