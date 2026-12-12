//! The socket's ops (plan 1.10), one JSON request per line; every answer ends with one line that has `ok`
//! (settingsd's style: `{"ok":false,"error":<code>,"message":<German>}`); `do`, `refresh` and the plan of a file
//! send `progress` lines before it.
//!
//! | op | fields | answer | who |
//! |---|---|---|---|
//! | `search` | `query`, `limit` (default 50) | `hits: [{repo,name,version,desc,rust,csize,isize,hidden_by}]` | all |
//! | `info` | `name` | `installed` (see `info`) and `repo` (the database's lines) | all |
//! | `plan` | `action` install/remove/update, `name`, `keep_data` (remove only), `with` (install only) | the closure, sizes, refusals, Zusätze, `with` (taken), permissions, `summary`, `plan_id` | all |
//! | `plan` | `action` install, `file` (a package file's full path, PK-F; read with the asker's rights) | `progress` lines (`file` with `done_bytes`/`total_bytes`, then `plan`), then as above with `from_file` and `file` (what it is and brings) | all |
//! | `do` | `plan_id` | `progress` lines, then `done` with the report, or the error | change |
//! | `switch` | `name`, `version` | `current`, `previous` | change |
//! | `rollback` | `name` | `from`, `to`, the closure difference | change |
//! | `space` | `name` (optional) | per program: package, own, shared, data | all |
//! | `list` | – | `programs: [{name,current,previous,versions,id,from_file,clash}]` | all |
//! | `sources` | – | per source: servers, packages, age, signatures | all |
//! | `refresh` | – | `progress` lines, then the report (`loaded`, `refused`: how many sources, `kinds`: each refused one's kind) | change |
//! | `clean` | `name` (optional) | `freed`, `report` (see bitspkg::leftovers) | change |
//! | `status` | – | what runs, the last update check, plans kept, `features` beyond the first protocol | all |
//! | `update_*` | see `update` | the update page's ops (UPDATE) | status: all; the rest: change |
//!
//! Errors: `bad_request`, `read_only` (the peer may only read: `peer`), `unknown_plan`, `stale_plan`, `refused`
//! (the library's German reason), `busy`, `timeout`, `failed`, `config`, `gone` (nobody waited for the answer).
//! Every error answer has a `kind` (CR-PK-7a-8, plan/PACKAGES.md 6.9): for `refused` the library's word
//! (bitspkg::kind), else the error code.

use crate::Ctx;
use crate::peer::Right;
use crate::plans::Action;
use crate::{planning, progress, work};
use bitspkg::kind::{Kind, Refusal};
use bitspkg::repo::{refresh, search, sources, update};
use settingsd::json::{self, Json};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const REQUEST_MAX: usize = 64 * 1024;
/// `status.features`: the ops and fields beyond the first protocol (PK-6f) that this bitspkgd has.
pub const FEATURES: &[&str] = &["keep_data", "with", "clean", "file"];
/// B4: a reader's deadline (local files only; settingsd answers within its own 10 s).
pub const READ_DEADLINE: Duration = Duration::from_secs(30);
/// A `do`: downloads have their own deadlines (fetch: 30 s idle, 600 s per file); this bounds the client's wait.
pub const DO_DEADLINE: Duration = Duration::from_secs(3600);
pub const REFRESH_DEADLINE: Duration = Duration::from_secs(1800);
pub const SHORT_DEADLINE: Duration = Duration::from_secs(120);

/// An error answer whose code is its kind (the service's own errors).
pub fn err(code: &str, msg: impl Into<String>) -> Json {
    Json::obj().with("ok", false).with("error", code).with("kind", code).with("message", msg.into())
}

/// The library refused: `refused` with the library's kind.
pub fn refused(r: impl Into<Refusal>) -> Json {
    let r = r.into();
    Json::obj().with("ok", false).with("error", "refused").with("kind", r.kind.word()).with("message", r.text)
}

fn s(v: &str) -> Json {
    Json::Str(v.to_string())
}

fn need<'a>(j: &'a Json, k: &str) -> Result<&'a str, Json> {
    j.str(k).filter(|v| !v.is_empty()).ok_or_else(|| err("bad_request", format!("{k} fehlt")))
}

/// CR-PK-7a-2: the Zusätze of an install plan (`with`: the %OPTDEPENDS% texts the plan listed).
fn with_of(j: &Json, a: Action) -> Result<Vec<String>, Json> {
    let with: Vec<String> = match j.get("with") {
        None | Some(Json::Null) => return Ok(Vec::new()),
        Some(Json::Arr(v)) => v.iter().map(|x| x.as_str().filter(|t| !t.is_empty()).map(String::from)).collect::<Option<_>>().ok_or_else(|| err("bad_request", "with: eine Liste von Zusätzen (Texten)"))?,
        Some(_) => return Err(err("bad_request", "with: eine Liste von Zusätzen (Texten)")),
    };
    if !with.is_empty() && a != Action::Install {
        return Err(err("bad_request", "with gilt nur beim Installieren"));
    }
    Ok(with)
}

/// A reader in a thread of its own, answered within `READ_DEADLINE` (it never waits for a changing run). Readers
/// that outlive their deadline keep running to their end; how many run at once follows the machine
/// (`Ctx::reader_limit`), beyond that a reader is told `busy` instead of adding threads (B4, a flood of local
/// clients cannot grow the service without bound).
fn read(cx: &Arc<Ctx>, what: &str, f: impl FnOnce(&Ctx) -> Json + Send + 'static) -> Json {
    let Some(slot) = cx.reader() else {
        crate::event("pkg.op.busy", &[("op", what), ("readers", &cx.reader_limit().to_string())]);
        return err("busy", format!("{what}: gerade laufen {} Leseanfragen; bitte gleich erneut versuchen", cx.reader_limit()));
    };
    let (tx, rx) = mpsc::channel();
    let c = cx.clone();
    if let Err(e) = std::thread::Builder::new().name("pkg-read".into()).spawn(move || {
        let _slot = slot;
        // A reader past its deadline finds nobody waiting (the receiver is gone): its answer is not needed.
        match tx.send(f(&c)) {
            Ok(()) | Err(_) => {}
        }
    }) {
        return err("failed", format!("kein Thread: {e}"));
    }
    match rx.recv_timeout(READ_DEADLINE) {
        Ok(j) => j,
        // The reader ended without an answer (a panic in it): said, and answered like a timeout as before.
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            crate::event("pkg.op.reader_died", &[("op", what)]);
            err("timeout", format!("{what}: keine Antwort nach {} s", READ_DEADLINE.as_secs()))
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            crate::event("pkg.op.timeout", &[("op", what), ("after_s", &READ_DEADLINE.as_secs().to_string())]);
            err("timeout", format!("{what}: keine Antwort nach {} s", READ_DEADLINE.as_secs()))
        }
    }
}

/// A streamed reader's lines to the connection: progress, then its answer.
enum Streamed {
    Line(Json),
    End(Json),
}

/// How a streamed reader sends its progress lines; false: nobody waits any more. A line is handed over only when
/// the connection's thread takes it (a rendezvous), so once the client left every later line says so.
#[derive(Clone)]
pub struct Say(mpsc::SyncSender<Streamed>);

impl Say {
    pub fn line(&self, j: Json) -> bool {
        self.0.send(Streamed::Line(j)).is_ok()
    }
}

/// A reader whose work grows with its input (a package file's plan reads the whole file): a thread of its own
/// and a reader slot as `read`, but it sends `progress` lines and ends on silence, `READ_DEADLINE` without a
/// line, not on a total. A client that left ends the wait; the reader then hears nobody waits.
fn read_streamed(cx: &Arc<Ctx>, what: &str, f: impl FnOnce(&Ctx, Say) -> Json + Send + 'static, out: &mut dyn FnMut(&Json) -> bool) -> Json {
    let Some(slot) = cx.reader() else {
        crate::event("pkg.op.busy", &[("op", what), ("readers", &cx.reader_limit().to_string())]);
        return err("busy", format!("{what}: gerade laufen {} Leseanfragen; bitte gleich erneut versuchen", cx.reader_limit()));
    };
    let (tx, rx) = mpsc::sync_channel(0);
    let c = cx.clone();
    if let Err(e) = std::thread::Builder::new().name("pkg-read".into()).spawn(move || {
        let _slot = slot;
        let j = f(&c, Say(tx.clone()));
        // Nobody waiting any more (the receiver is gone): the answer is not needed.
        match tx.send(Streamed::End(j)) {
            Ok(()) | Err(_) => {}
        }
    }) {
        return err("failed", format!("kein Thread: {e}"));
    }
    loop {
        match rx.recv_timeout(READ_DEADLINE) {
            Ok(Streamed::Line(j)) => {
                if !out(&j) {
                    crate::event("pkg.op.client_left", &[("op", what)]);
                    return err("gone", format!("{what}: die Gegenseite ist gegangen"));
                }
            }
            Ok(Streamed::End(j)) => return j,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                crate::event("pkg.op.reader_died", &[("op", what)]);
                return err("timeout", format!("{what}: keine Antwort"));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                crate::event("pkg.op.timeout", &[("op", what), ("idle_s", &READ_DEADLINE.as_secs().to_string())]);
                return err("timeout", format!("{what}: {} s ohne Fortschritt", READ_DEADLINE.as_secs()));
            }
        }
    }
}

/// A changing run with its progress lines through `out`.
fn change(cx: &Arc<Ctx>, what: &str, deadline: Duration, total: u64, job: impl FnOnce(&Ctx) -> Json + Send + 'static, out: &mut dyn FnMut(&Json) -> bool) -> Json {
    let mut b = progress::Bytes { done: 0, total };
    let mut gone = false;
    let r = work::run(cx, what, deadline, work::BUSY_WAIT, job, &mut |i| {
        if !gone && !out(&progress::line(&i, &mut b)) {
            // The client left: the run goes on, its report stays in the journal and in the library's history.
            gone = true;
        }
    });
    match r {
        Ok(j) => j,
        Err(e) => err(e.code, e.text),
    }
}

/// One request. `peer` judges the asking process now (SO_PEERCRED, its program, the kernel's holder file): it is
/// asked again for every changing op and every plan, so a compositor that lost fb0's grant since it connected
/// changes nothing more. `uid` is the asker's (SO_PEERCRED at connect): a package file is read with its rights.
pub fn handle(cx: &Arc<Ctx>, peer: &dyn Fn() -> Right, uid: Option<u32>, line: &str, out: &mut dyn FnMut(&Json) -> bool) {
    let j = match json::parse(line) {
        Ok(j @ Json::Obj(_)) => j,
        Ok(_) => {
            out(&err("bad_request", "eine Anfrage ist ein JSON-Objekt"));
            return;
        }
        Err(e) => {
            out(&err("bad_request", format!("kein JSON: {e}")));
            return;
        }
    };
    let op = j.str("op").unwrap_or("").to_string();
    let changing = matches!(op.as_str(), "do" | "switch" | "rollback" | "refresh" | "clean") || crate::update::changing(&op);
    let right = if changing || op == "plan" { peer() } else { Right::Read(String::from("Leseanfrage")) };
    if changing && !right.may_change() {
        crate::event("pkg.daemon.read_only", &[("op", &op), ("peer", right.who())]);
        out(&err("read_only", format!("{op}: {}", right.who())).with("peer", right.who()));
        return;
    }
    let reply = match dispatch(cx, &right, uid, &op, &j, out) {
        Ok(r) | Err(r) => r,
    };
    out(&reply);
}

fn dispatch(cx: &Arc<Ctx>, right: &Right, uid: Option<u32>, op: &str, j: &Json, out: &mut dyn FnMut(&Json) -> bool) -> Result<Json, Json> {
    Ok(match op {
        "search" => {
            let q = need(j, "query")?.to_string();
            let limit = match j.get("limit") {
                None | Some(Json::Null) => 50,
                Some(v) => v.as_i64().filter(|n| *n > 0).ok_or_else(|| err("bad_request", "limit: eine Zahl über 0"))? as usize,
            };
            read(cx, "search", move |cx| search_op(cx, &q, limit))
        }
        "info" => {
            let n = need(j, "name")?.to_string();
            read(cx, "info", move |cx| crate::info::info_op(cx, &n))
        }
        "plan" if j.get("file").is_some() => {
            if j.str("action") != Some("install") {
                return Err(err("bad_request", "file gilt nur beim Installieren"));
            }
            let f = need(j, "file")?.to_string();
            let keep = right.may_change();
            read_streamed(cx, "plan", move |cx, say| file_plan(cx, uid, &f, keep, say), out)
        }
        "plan" => {
            let a = Action::parse(need(j, "action")?).ok_or_else(|| err("bad_request", "action: install, remove oder update"))?;
            let n = need(j, "name")?.to_string();
            // `shown`: the installer's dialog asks (bitsinstall, root); what it shows Georg is what Claude's
            // confirmed call must still find (D6).
            let shown = j.get("shown").and_then(Json::as_bool) == Some(true);
            // CR-PK-7a-1: "Meine Daten behalten"; only a removal has a data folder to keep.
            let keep_data = match j.get("keep_data") {
                None | Some(Json::Null) => false,
                Some(v) => v.as_bool().ok_or_else(|| err("bad_request", "keep_data: true oder false"))?,
            };
            if keep_data && a != Action::Remove {
                return Err(err("bad_request", "keep_data gilt nur beim Entfernen"));
            }
            let with = with_of(j, a)?;
            let keep = right.may_change();
            read(cx, "plan", move |cx| match planning::make_with(cx, a, &n, keep_data, &with) {
                Ok(m) => match m.planned {
                    Some(p) if keep => {
                        if shown {
                            cx.plans().show(a, &n, p.parts.clone(), Instant::now());
                        }
                        let id = cx.plans().add(p);
                        m.reply.with("plan_id", id)
                    }
                    Some(_) => m.reply.with("plan_id", Json::Null).with("note", "nur lesen: dieser Plan bekommt keine Nummer (ausführen dürfen root und der Compositor)"),
                    None => m.reply,
                },
                Err(e) => refused(e),
            })
        }
        "do" => {
            let id = need(j, "plan_id")?.to_string();
            let unknown = |id: &str| err("unknown_plan", format!("Plan {id} unbekannt, schon ausgeführt oder älter als 30 min: bitte neu planen"));
            let p = cx.plans().peek(&id, Instant::now()).ok_or_else(|| unknown(&id))?;
            crate::event("pkg.daemon.do", &[("action", p.action.name()), ("name", &p.name), ("peer", right.who())]);
            let what = format!("{} {}", p.action.name(), p.name);
            // Taken only once the run holds the service: a busy refusal or a second `do` waiting meanwhile leaves
            // or finds it as it should (a plan runs once).
            change(cx, &what, DO_DEADLINE, p.download, move |cx| match cx.plans().take(&id, Instant::now()) {
                Some(p) => planning::run(cx, &p),
                None => unknown(&id),
            }, out)
        }
        "switch" => {
            let (n, v) = (need(j, "name")?.to_string(), need(j, "version")?.to_string());
            change(cx, &format!("switch {n}"), SHORT_DEADLINE, 0, move |cx| match bitspkg::install::switch(&cx.store(), &n, &v) {
                Ok((old, failed)) => Json::obj().with("ok", true).with("current", v.as_str()).with("previous", old).with("hooks_failed", failed),
                Err(e) => refused(e),
            }, out)
        }
        "rollback" => {
            let n = need(j, "name")?.to_string();
            change(cx, &format!("rollback {n}"), SHORT_DEADLINE, 0, move |cx| {
                let st = cx.store();
                match bitspkg::install::rollback(&st, &n) {
                    Ok((from, to, failed)) => {
                        let lines = update::rollback_lines(&st, &n, &from, &to);
                        Json::obj().with("ok", true).with("from", from).with("to", to).with("hooks_failed", failed).with("report", Json::Arr(lines.iter().map(|l| s(l)).collect()))
                    }
                    Err(e) => refused(e),
                }
            }, out)
        }
        "refresh" => change(cx, "refresh", REFRESH_DEADLINE, 0, refresh_op, out),
        "clean" => {
            let n = match j.get("name") {
                None | Some(Json::Null) => None,
                Some(Json::Str(n)) if !n.is_empty() => Some(n.clone()),
                Some(_) => return Err(err("bad_request", "name: ein Programmname oder weglassen")),
            };
            change(cx, &format!("clean {}", n.as_deref().unwrap_or("alle")), SHORT_DEADLINE, 0, move |cx| clean_op(cx, n.as_deref()), out)
        }
        "space" => {
            let n = j.str("name").map(String::from);
            read(cx, "space", move |cx| space_op(cx, n.as_deref()))
        }
        "list" => read(cx, "list", list_op),
        "sources" => read(cx, "sources", sources_op),
        "status" => read(cx, "status", status_op),
        // UPDATE: the update page (crate::update); network and kernel waits have their own bounds (fetch's).
        op if crate::update::OPS.contains(&op) => crate::update::handle(op, j, out),
        "" => return Err(err("bad_request", "op fehlt")),
        other => return Err(err("bad_request", format!("unbekannte op {other:?}"))),
    })
}

/// PK-F: a package file planned; a plan id only for a peer that may run it (as every plan), and only such a plan
/// has a copy of the file. Its plan is kept only while somebody still waits for it.
fn file_plan(cx: &Ctx, uid: Option<u32>, src: &str, keep: bool, say: Say) -> Json {
    let tell = say.clone();
    let (f, facts) = match crate::fileplan::take(cx, uid, src, keep, Box::new(move |j| tell.line(j))) {
        Ok(t) => t,
        Err(e) => return refused(e),
    };
    let copy = f.as_ref().map(|f| f.copy.clone());
    let drop_copy = || {
        if let Some(c) = &copy {
            bitspkg::repo::localpkg::drop_copy(c);
        }
    };
    if !say.line(Json::obj().with("progress", "plan")) {
        drop_copy();
        return err("gone", "niemand wartet mehr auf den Plan");
    }
    match planning::make_file(cx, f, &facts) {
        Ok(m) => match m.planned {
            Some(p) if keep => {
                let id = cx.plans().add(p);
                m.reply.with("plan_id", id)
            }
            planned => {
                drop_copy();
                if planned.is_some() { m.reply.with("plan_id", Json::Null).with("note", "nur lesen: dieser Plan bekommt keine Nummer (ausführen dürfen root und der Compositor)") } else { m.reply }
            }
        },
        Err(e) => {
            drop_copy();
            refused(e)
        }
    }
}

pub fn search_op(cx: &Ctx, q: &str, limit: usize) -> Json {
    let st = cx.store();
    let cfg = match cx.config(&st) {
        Ok(c) => c,
        Err(e) => return err("failed", e),
    };
    let (idx, missing) = search::indexes(&st.root, &cfg);
    if idx.is_empty() {
        return refused(Refusal::new(Kind::NotLoaded, "keine Quelle geladen: zuerst Aktualisieren (refresh)"));
    }
    let all = search::search(&idx, q);
    let hits: Vec<Json> = all
        .iter()
        .take(limit)
        .map(|h| Json::obj().with("repo", h.repo.as_str()).with("name", h.pkg.name.as_str()).with("version", h.pkg.version.as_str()).with("desc", h.pkg.desc.as_str()).with("rust", h.pkg.rust()).with("csize", h.pkg.csize).with("isize", h.pkg.isize).with("hidden_by", h.shadowed_by.clone()))
        .collect();
    Json::obj().with("ok", true).with("hits", Json::Arr(hits)).with("more", all.len().saturating_sub(limit)).with("notes", Json::Arr(missing.iter().map(|m| s(m)).collect()))
}

/// One refresh of every source (the socket's `refresh`, the page's "Jetzt prüfen", Claude's `programs_refresh`).
pub fn refresh_op(cx: &Ctx) -> Json {
    let st = cx.store();
    let cfg = match cx.config(&st) {
        Ok(c) => c,
        Err(e) => return err("failed", e),
    };
    match bitspkg::repo::cli::refresh_all(&st, &cfg, &bitspkg::repo::download::Fetcher::standard()) {
        Ok(rs) => {
            // The kind of each refused source, in source order (CR-PK-7a-8).
            let kinds: Vec<Json> = rs.iter().filter_map(|r| if let refresh::Outcome::Refused(why) = &r.outcome { Some(s(why.kind.word())) } else { None }).collect();
            let bad = kinds.len();
            let text = refresh::render(&rs, crate::now());
            Json::obj().with("ok", true).with("done", true).with("loaded", rs.len() - bad).with("refused", bad).with("kinds", Json::Arr(kinds)).with("report", Json::Arr(text.lines().map(s).collect()))
        }
        Err(e) => refused(e),
    }
}

/// CR-PK-7a-4: what nothing needs any more (bitspkg::leftovers); `name` adds that program's cache folders.
fn clean_op(cx: &Ctx, name: Option<&str>) -> Json {
    match bitspkg::leftovers::clean(&cx.store(), name) {
        Ok(c) => Json::obj().with("ok", true).with("done", true).with("freed", c.freed).with("report", Json::Arr(c.lines.iter().map(|l| s(l)).collect())),
        Err(e) => refused(e),
    }
}

fn space_op(cx: &Ctx, only: Option<&str>) -> Json {
    let st = cx.store();
    match bitspkg::space::report(&st, only) {
        Ok((progs, store)) => {
            let ps: Vec<Json> = progs
                .iter()
                .map(|p| Json::obj().with("name", p.name.as_str()).with("package", p.package.bytes).with("own", p.own.bytes).with("shared", p.shared.bytes).with("data", p.data.as_ref().map(|d| d.size.bytes)).with("versions", p.versions.len()))
                .collect();
            Json::obj().with("ok", true).with("programs", Json::Arr(ps)).with("store", store.size.bytes).with("unused", store.unused.bytes)
        }
        Err(e) => refused(e),
    }
}

/// Every installed program; one from a package file says so (`from_file`; null when its manifest cannot be read,
/// said as an event) and, when a loaded list knows its name now, the clash (PK-F: installed while no list was
/// loaded).
fn list_op(cx: &Ctx) -> Json {
    let st = cx.store();
    let l = match bitspkg::verify::list(&st) {
        Ok(l) => l,
        Err(e) => return err("failed", e),
    };
    // Per program: Ok(None) without a current version, Err(()) when its manifest cannot be read (said).
    let manifests: Vec<Result<Option<bitspkg::manifest::Manifest>, ()>> = l
        .iter()
        .map(|i| match &i.current {
            None => Ok(None),
            Some(v) => st.manifest(&i.name, v).map(Some).map_err(|e| crate::event("pkg.op.list_unreadable", &[("program", &i.name), ("version", v), ("reason", &e)])),
        })
        .collect();
    let any_file = manifests.iter().flatten().flatten().any(bitspkg::repo::localpkg::from_file);
    let idx = match (any_file, cx.config(&st)) {
        (true, Ok(cfg)) => {
            let (idx, missing) = search::package_lists(&st.root, &cfg);
            for m in missing {
                crate::event("pkg.op.clash_unchecked", &[("reason", &m)]);
            }
            idx
        }
        (true, Err(e)) => {
            crate::event("pkg.op.clash_unchecked", &[("reason", &e)]);
            Vec::new()
        }
        (false, _) => Vec::new(),
    };
    let progs = l
        .iter()
        .zip(&manifests)
        .map(|(i, m)| {
            let m = m.as_ref().map(Option::as_ref);
            let clash = m.ok().flatten().and_then(|m| bitspkg::repo::localpkg::clash_of(m, &idx)).map(|(r, n)| bitspkg::repo::localpkg::clash_line(&i.name, &r, &n));
            Json::obj()
                .with("name", i.name.as_str())
                .with("current", i.current.clone())
                .with("previous", i.previous.clone())
                .with("versions", Json::Arr(i.versions.iter().map(|v| s(v)).collect()))
                .with("id", i.program_id)
                .with("from_file", m.ok().map(|m| m.is_some_and(bitspkg::repo::localpkg::from_file)))
                .with("clash", clash)
        })
        .collect();
    Json::obj().with("programs", Json::Arr(progs)).with("ok", true)
}

fn sources_op(cx: &Ctx) -> Json {
    let st = cx.store();
    let cfg = match cx.config(&st) {
        Ok(c) => c,
        Err(e) => return err("failed", e),
    };
    let sync = refresh::sync_dir(&st.root);
    let list: Vec<Json> = cfg
        .sources
        .iter()
        .map(|src| {
            let (pkgs, age) = match refresh::load(&sync, &src.name) {
                Ok(i) => (Json::from(i.pkgs.len()), Json::from(refresh::age_days(i.newest, crate::now()))),
                // Not loaded yet is shown as nothing; why it cannot be loaded is said.
                Err(e) => {
                    crate::event("pkg.op.sync_unreadable", &[("source", &src.name), ("reason", &e)]);
                    (Json::Null, Json::Null)
                }
            };
            Json::obj()
                .with("name", src.name.as_str())
                .with("servers", Json::Arr(src.servers.iter().map(|x| s(x)).collect()))
                .with("sig_db", src.sig_db.name())
                .with("sig_pkg", src.sig_pkg.name())
                .with("keyring", src.keyring.as_str())
                .with("packages", pkgs)
                .with("age_days", age)
                .with("cpu_ok", sources::cpu_can(sources::Level::of_repo(&src.name)))
        })
        .collect();
    Json::obj().with("ok", true).with("origin", cfg.origin.as_str()).with("cpu_level", cfg.level.name()).with("sources", Json::Arr(list))
}

fn status_op(cx: &Ctx) -> Json {
    let last = update::last_check(&cx.root);
    Json::obj()
        .with("ok", true)
        .with("busy", cx.work.busy())
        .with("plans", cx.plans().len())
        .with("last_check", last.map(|l| l.0))
        .with("updates_found", last.map(|l| l.1))
        .with("up_s", cx.started.elapsed().as_secs())
        // CR-PK-7a-8: what the page may offer.
        .with("features", Json::Arr(FEATURES.iter().map(|f| s(f)).collect()))
}
