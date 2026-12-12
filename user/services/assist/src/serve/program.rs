//! A program's question (Georg 08.12.2026, "Weg 1: eigener Zugang"): a program with its own window, or its
//! `X-BitsOS-Serve` service, asks the AI Georg set up over its window's line. bitscomp judged the program before a
//! byte of that line was read (its pwin judge: the session's uid, not started by MCP's `run`, a program a `.desktop`
//! file with `X-BitsOS-Window` names) and hands the question on here with the program's name from its library. This
//! service serves bitscomp alone (`peer`): no new socket, no new admission, and the key stays here.
//!
//! The question runs the engine `assist --once` runs ([`once::fitting_answer`]): the schema and one repair, the
//! pictures, the role `chat`, no tools, no chat written to disk, never a yes asked, „Nur lokal“ and every other rule
//! of the settings as for any question. Its checks are `--once`'s ([`args`]): at most eight pictures, PNG or JPEG of
//! at most 7.5 MB each, the words within an argument's length, a schema within its size. Nothing of the provider
//! reaches the program: it gets the value that fits or the sentence why not, with every provider's name, model and
//! address and every web or IP address taken out ([`super::unnamed`]; the provider's own words and the key are in no
//! sentence). The journal keeps the whole sentence and the program's name.
//!
//! bitscomp's requests: `program_picture {id, data}` (base64, before its question; each is checked as it comes),
//! `program {id, program, schema, text}` and `program_cancel {id}` (the program went away). Every question gets one
//! line back: `{op:"program", id, code, value | message}`, the code as `assist --once`'s exit code.
//!
//! How many wait: each question holds its entry, its pictures and words until its answer, and while it runs its
//! thread's stack and its session ([`RUNNING`]); all of them together hold at most the service's budget
//! (`limits::budget`: the share of the memory available that bounds one line too), so the budget bounds how many run
//! at once as well. A picture or a question past it is answered at once with code 1: asking later may find the
//! memory. bitscomp sends one question per program line at a time.

use super::events::{Events, Level, q};
use super::out::Out;
use super::{Ctx, proto, unnamed, worker};
use crate::config;
use crate::conv::Image;
use crate::engine::Session;
use crate::json::Json;
use crate::once::{self, Failed, Sink, args};
use crate::provider::program::PICTURES_MAX;
use crate::settings::Settings;
use crate::term::wrap;
use crate::tools::both::Tools;
use crate::tools::local::Why;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What the program reads when the memory for its question is not there now.
pub const FULL: &str = "Der Assistent hält gerade so viele Fragen, wie dieser Rechner im Speicher halten kann. Frag gleich noch einmal.";
/// What the program reads when the reason names what it must not learn and the names could not be read.
pub const UNSAID: &str = "Die KI hat nicht geantwortet; der Grund steht im Protokoll des Assistenten.";

/// A question's thread's stack: Rust's own default for a spawned thread, set here so that [`RUNNING`] counts what
/// it is.
pub const STACK: usize = 2 << 20;
/// What a question at work holds besides its entry, words and pictures: its thread's stack and its session.
pub const RUNNING: usize = STACK + size_of::<Session<'static>>();
/// What every question held holds besides its words and pictures: its entry in the map.
pub const ENTRY: usize = size_of::<((u64, i64), Held)>();

/// One question of a client, from its first picture to its answer.
#[derive(Default)]
struct Held {
    images: Vec<Image>,
    /// What it holds: its pictures' base64 and, once asked, its words.
    bytes: usize,
    /// A picture that was refused: the question is answered with this when it comes, and never asked.
    refused: Option<Failed>,
    /// Its stop flag, once it runs.
    cancel: Option<Arc<AtomicBool>>,
}

impl Held {
    /// What it holds in all.
    fn cost(&self) -> usize {
        let running = if self.cancel.is_some() { RUNNING } else { 0 };
        ENTRY + self.bytes + self.refused.as_ref().map_or(0, |f| f.why.len()) + running
    }
}

/// The program questions of all clients, by (client, id).
#[derive(Default)]
pub struct Programs(Mutex<HashMap<(u64, i64), Held>>);

impl Programs {
    fn lock(&self) -> MutexGuard<'_, HashMap<(u64, i64), Held>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `client` is gone: its questions at work stop, what it gathered goes.
    pub fn left(&self, client: u64) {
        self.lock().retain(|(c, _), h| {
            if *c != client {
                return true;
            }
            if let Some(stop) = &h.cancel {
                stop.store(true, Ordering::SeqCst);
            }
            h.cancel.is_some()
        });
    }
}

fn line(id: i64) -> Json {
    Json::obj().with("op", "program").with("id", id)
}

fn failed_line(id: i64, f: &Failed) -> Json {
    line(id).with("code", i64::from(f.code)).with("message", f.why.as_str())
}

fn wrong(why: impl Into<String>) -> Failed {
    Failed { code: 2, why: why.into() }
}

fn full() -> Failed {
    Failed { code: 1, why: FULL.into() }
}

fn id_of(j: &Json) -> Result<i64, Json> {
    j.get("id").and_then(Json::as_i64).ok_or_else(|| proto::err("bad_request", "Der Anfrage fehlt „id“ (Zahl).").with("op", j.str("op").unwrap_or("")))
}

/// `program_picture`: one picture of a question that has not come yet. Nothing is answered: a refused picture
/// refuses its question when that comes.
pub fn picture(ctx: &Ctx, n: u64, j: &Json) -> Option<Json> {
    let id = match id_of(j) {
        Ok(i) => i,
        Err(e) => return Some(e),
    };
    // Read and checked before the lock: the lock is held for a few instructions only.
    let checked = mcpreg::base64_decode(j.str("data").unwrap_or("")).map_err(|e| wrong(format!("Ein Bild der Frage ist kein gültiges Base64 ({e}).")));
    let checked = checked.and_then(|b| args::picture("Ein Bild der Frage", &b).map_err(wrong));
    let budget = (ctx.parts.budget)();
    let mut m = ctx.programs.lock();
    let others = held_besides(&m, (n, id));
    let h = m.entry((n, id)).or_default();
    if h.cancel.is_some() {
        drop(m);
        ctx.parts.events.emit(Level::Warn, "serve.program.late_picture", &format!("client={n} id={id}"));
        return None;
    }
    if h.refused.is_some() {
        return None;
    }
    let refusal = match checked {
        Err(f) => f,
        Ok(_) if h.images.len() == PICTURES_MAX => wrong(args::too_many("ein weiteres Bild")),
        Ok(i) if others + h.cost() + i.base64.len() > budget => full(),
        Ok(i) => {
            h.bytes += i.base64.len();
            h.images.push(i);
            return None;
        }
    };
    *h = Held { refused: Some(refusal), ..Held::default() };
    None
}

/// What all questions but `key`'s hold.
fn held_besides(m: &HashMap<(u64, i64), Held>, key: (u64, i64)) -> usize {
    m.iter().filter(|(k, _)| **k != key).map(|(_, h)| h.cost()).sum()
}

/// `program_cancel`: the program went away; its question stops (its line still comes) or what it gathered goes.
pub fn cancel(ctx: &Ctx, n: u64, j: &Json) -> Option<Json> {
    let id = match id_of(j) {
        Ok(i) => i,
        Err(e) => return Some(e),
    };
    let mut m = ctx.programs.lock();
    match m.get(&(n, id)).map(|h| h.cancel.clone()) {
        Some(Some(stop)) => stop.store(true, Ordering::SeqCst),
        Some(None) => {
            m.remove(&(n, id));
        }
        None => {}
    }
    None
}

/// The op and id at the head of a request line that was too long to keep, when bitscomp put them first (it does for
/// a program's requests).
pub fn named(head: &[u8]) -> Option<(&str, i64)> {
    let rest = std::str::from_utf8(head).ok()?.strip_prefix(r#"{"op":""#)?;
    let (op, rest) = rest.split_once('"')?;
    let digits = rest.strip_prefix(r#","id":"#)?;
    let end = digits.find(|c: char| !c.is_ascii_digit() && c != '-').unwrap_or(digits.len());
    Some((op, digits[..end].parse().ok()?))
}

/// A program's request line longer than the service's budget: its question is past what the memory holds now (code
/// 1, answered when the question comes, or now when this was the question).
pub fn too_long(ctx: &Ctx, n: u64, op: &str, id: i64) -> Option<Json> {
    let mut m = ctx.programs.lock();
    match op {
        "program_picture" => {
            let h = m.entry((n, id)).or_default();
            if h.cancel.is_none() {
                *h = Held { refused: Some(full()), ..Held::default() };
            }
            None
        }
        "program" if m.get(&(n, id)).is_none_or(|h| h.cancel.is_none()) => {
            m.remove(&(n, id));
            Some(failed_line(id, &full()))
        }
        _ => Some(proto::err("bad_request", "Die Zeile ist länger, als dieser Rechner gerade im Speicher halten kann.").with("op", op).with("id", id)),
    }
}

/// A question as it was checked, ready to run.
struct Asked {
    id: i64,
    name: String,
    form: crate::form::Form,
    text: String,
}

/// `program`: one question begun on a thread of its own; None while it runs (its line comes when it ends), else its
/// line now.
pub fn ask(ctx: &Arc<Ctx>, n: u64, out: &Arc<Out>, j: &Json) -> Option<Json> {
    let id = match id_of(j) {
        Ok(i) => i,
        Err(e) => return Some(e),
    };
    let name = wrap::inline(j.str("program").unwrap_or("").trim(), 80);
    let checked = (|| -> Result<Asked, Failed> {
        if name.is_empty() {
            return Err(wrong("Die Frage nennt kein Programm."));
        }
        let schema = j.get("schema").ok_or_else(|| wrong("Der Frage fehlt das Schema der Antwort."))?;
        let form = args::form_of(&schema.to_text()).map_err(|e| wrong(format!("Das Schema: {e}")))?;
        let text = args::question(j.str("text").unwrap_or("")).map_err(wrong)?.to_string();
        Ok(Asked { id, name: name.clone(), form, text })
    })();
    let ev = &ctx.parts.events;
    let budget = (ctx.parts.budget)();
    let mut m = ctx.programs.lock();
    let others = held_besides(&m, (n, id));
    if m.get(&(n, id)).is_some_and(|h| h.cancel.is_some()) {
        drop(m);
        ev.emit(Level::Warn, "serve.program.twice", &format!("client={n} id={id} program={}", q(&name)));
        return None;
    }
    let mut h = m.remove(&(n, id)).unwrap_or_default();
    let had = h.cost();
    let refused = match (h.refused.take(), checked) {
        (Some(f), _) | (None, Err(f)) => f,
        (None, Ok(a)) if others + had + a.text.len() + RUNNING > budget => full(),
        (None, Ok(a)) => {
            let stop = Arc::new(AtomicBool::new(false));
            let bytes = h.bytes + a.text.len();
            let pictures = h.images.len();
            m.insert((n, id), Held { images: Vec::new(), bytes, refused: None, cancel: Some(stop.clone()) });
            drop(m);
            ev.emit(Level::Info, "serve.program", &format!("client={n} id={id} program={} pictures={pictures} bytes={bytes}", q(&a.name)));
            return start(ctx, n, out, a, h.images, stop);
        }
    };
    drop(m);
    ev.emit(Level::Warn, "serve.program.refused", &format!("client={n} id={id} program={} code={} why={}", q(&name), refused.code, q(&refused.why)));
    Some(failed_line(id, &refused))
}

/// The question's thread; its line when none could be made.
fn start(ctx: &Arc<Ctx>, n: u64, out: &Arc<Out>, a: Asked, images: Vec<Image>, stop: Arc<AtomicBool>) -> Option<Json> {
    let (c, o, id) = (ctx.clone(), out.clone(), a.id);
    let begun = std::thread::Builder::new().name("assist-program".into()).stack_size(STACK).spawn(move || {
        let ev = &c.parts.events;
        let tag = format!("client={n} id={} program={}", a.id, q(&a.name));
        let r = catch_unwind(AssertUnwindSafe(|| one(&c, &a, images, &stop, &o, &tag))).unwrap_or_else(|_| Err(Failed { code: 1, why: worker::FAULT.into() }));
        c.programs.lock().remove(&(n, a.id));
        let settings: &dyn Settings = &*c.parts.settings;
        let reply = match &r {
            Ok(v) => line(a.id).with("code", 0i64).with("value", v.clone()),
            Err(f) => failed_line(a.id, &Failed { code: f.code, why: unnamed(settings, &f.why, ev) }),
        };
        let why = r.as_ref().err().map_or(String::new(), |f| format!(" why={}", q(&f.why)));
        let code = r.as_ref().map_or_else(|f| f.code, |_| 0);
        ev.emit(Level::Info, "serve.program.end", &format!("{tag} code={code} cancelled={}{why}", stop.load(Ordering::SeqCst)));
        // A client that is gone reads no line: its question was stopped with it.
        o.line(&reply);
    });
    match begun {
        Ok(_) => None,
        Err(e) => {
            ctx.programs.lock().remove(&(n, id));
            ctx.parts.events.emit(Level::Error, "serve.program.thread", &format!("client={n} id={id} reason={}", q(&e.to_string())));
            Some(failed_line(id, &Failed { code: 1, why: "Für die Frage ließ sich gerade keine Arbeit beginnen. Stell sie gleich noch einmal.".into() }))
        }
    }
}

/// The program's line seen from the engine: the sentences go to the journal, a stop comes from the program.
struct Wire<'a> {
    ev: &'a Events,
    tag: &'a str,
    stop: &'a AtomicBool,
    out: &'a Out,
}

impl Sink for Wire<'_> {
    fn text(&mut self, _clean: &str) {
        // With a form the answer is held for the fit check and goes out as the one value; no piece of it comes here.
    }
    fn note(&mut self, line: &str) {
        self.ev.emit(Level::Info, "serve.program.note", &format!("{} line={}", self.tag, q(line)));
    }
    fn log(&mut self, line: &str) {
        self.ev.emit(Level::Info, "serve.program.log", &format!("{} line={}", self.tag, q(line)));
    }
    fn cancelled(&mut self) -> bool {
        // bitscomp gone: nobody reads the answer, the question ends as if stopped.
        if self.out.dead() {
            self.stop.store(true, Ordering::SeqCst);
        }
        self.stop.load(Ordering::SeqCst)
    }
}

fn one(ctx: &Ctx, a: &Asked, images: Vec<Image>, stop: &AtomicBool, out: &Out, tag: &str) -> Result<Json, Failed> {
    let settings: &dyn Settings = &*ctx.parts.settings;
    // Never offered (a program's question has no tools); the engine wants a source.
    let tools = Tools::new(settings, Err(Why::NotAsked("a program's question offers no tools")));
    let mut session = Session::new(settings, &tools, (ctx.parts.budget)());
    session.program = true;
    session.unnamed = true;
    let mut sink = Wire { ev: &ctx.parts.events, tag, stop, out };
    once::fitting_answer(&mut session, &a.form, &a.text, images, &mut sink)
}

/// `why` as the program may read it ([`unnamed::sentence`]): that and why the AI did not answer, never who it is.
/// When the settings cannot be read to know the names, the program reads [`UNSAID`] and the journal says why.
fn unnamed(settings: &dyn Settings, why: &str, ev: &Events) -> String {
    match config::load(settings) {
        Ok(cfg) => unnamed::sentence(&cfg, why),
        Err(e) => {
            ev.emit(Level::Warn, "serve.program.unnamed", &format!("reason={}", q(&e.to_string())));
            UNSAID.into()
        }
    }
}
