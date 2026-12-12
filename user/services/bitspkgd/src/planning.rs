//! `plan` and what `do` runs (plan 1.10). A plan is what pacman shows before its question (src/pacman/sync.c:704
//! sync_trans: the targets, sizes, download; lib/libalpm/sync.c:367 _alpm_sync_prepare for the closure,
//! remove.c:203 _alpm_remove_prepare for a removal, diskspace.c:433 for the space), here from bitspkg's own
//! resolver (PK-6c) over the loaded databases: nothing is downloaded. `run` does it with bitspkg's library and
//! checks first that the plan still holds (another refresh may have changed the closure meanwhile).

use crate::Ctx;
use crate::plans::{Action, Planned};
use bitspkg::kind::{Kind, KindOf, Refusal};
use bitspkg::names::{check_name, program_of};
use bitspkg::repo::download::Fetcher;
use bitspkg::repo::resolve::{Closure, Universe, policy::Prefs};
use bitspkg::repo::update::Part;
use bitspkg::repo::localpkg::{FILE_REPO, Facts};
use bitspkg::repo::{apply, search, sources, update};
use bitspkg::space::human;
use bitspkg::store::Store;
use settingsd::json::Json;
use std::time::Instant;

fn s(v: &str) -> Json {
    Json::Str(v.to_string())
}

/// `pkg.optional.ask` (default yes): whether a plan lists the Zusätze.
fn optional_ask(st: &Store) -> bool {
    let Some(settings) = st.hooks.settings() else { return true };
    let req = Json::obj().with("op", "get").with("key", sources::OPTIONAL_KEY);
    // A key without a value is the default; settingsd that cannot answer is said, and the default holds.
    match settings.request(&req) {
        Ok(Ok(j)) => j.get("value").and_then(Json::as_bool).unwrap_or(true),
        // Not registered yet (bitspkgd registers its keys while settingsd comes up).
        Ok(Err((code, _))) if code == "unknown_key" => true,
        Ok(Err((code, msg))) => {
            crate::event("pkg.plan.optional_unknown", &[("reason", &format!("{code}: {msg}")), ("taken", "yes")]);
            true
        }
        Err(e) => {
            crate::event("pkg.plan.optional_unknown", &[("reason", &e), ("taken", "yes")]);
            true
        }
    }
}

/// The BitsOS program `name` stands for: an installed folder, else the program a pacman name maps to.
fn program(st: &Store, name: &str) -> Result<String, String> {
    let guess = name.rsplit('/').next().unwrap_or(name);
    if check_name(guess).is_ok() && st.versions(guess).is_ok_and(|v| !v.is_empty()) {
        return Ok(guess.to_string());
    }
    program_of(guess)
}

/// An installed program as update.rs reads it: the pacman name of its top package, its closure (name, version,
/// sha256) and the Zusätze it was installed with.
struct Installed {
    top: String,
    parts: Vec<Part>,
    with: Vec<String>,
}

fn installed_closure(st: &Store, prog: &str) -> Result<Installed, Refusal> {
    let v = st.current(prog).ok_or_else(|| Refusal::new(Kind::NotFound, format!("{prog} ist nicht installiert")))?;
    let m = st.manifest(prog, &v).kind(Kind::Unreadable)?;
    let Some(top) = m.top_origin().map(|o| o.name.clone()) else {
        return Err(Refusal::new(Kind::Policy, format!("{prog} kommt nicht aus den Quellen (ein BitsOS-Paket)")));
    };
    Ok(Installed { top, parts: update::parts_of(&m.origins), with: m.with })
}

/// Whether a plan made again (`now`) still is the one shown (`was`): the same parts, in the same versions from
/// the same sources. `do` and Claude's confirmed tools refuse a plan that no longer holds ("Plan veraltet").
pub fn holds(was: &[String], now: Option<&Planned>) -> bool {
    now.is_some_and(|n| n.parts == was)
}

pub struct Made {
    pub reply: Json,
    /// Some when the plan can run (`do`).
    pub planned: Option<Planned>,
}

/// An install or update plan: the closure over the loaded databases. Steps: the target (an update of a program
/// no source has any more stays), the closure, its packages, the update's changes, then space and the answer.
fn closure_plan(cx: &Ctx, st: &Store, action: Action, name: &str, with: &[String], file: Option<&Facts>) -> Result<Made, Refusal> {
    let cfg = cx.config(st)?;
    let (mut idx, mut missing) = search::indexes(&st.root, &cfg);
    // PK-F: the file is an index of its own, searched first, once no loaded list knows its name.
    match file {
        None if idx.is_empty() => return Err(Refusal::new(Kind::NotLoaded, "keine Quelle geladen: zuerst Aktualisieren (refresh)")),
        None => {}
        Some(f) => {
            missing.extend(apply::add_file(&mut idx, f)?);
            apply::file_rules(st, &program_of(&f.info.name).kind(Kind::Policy)?, Some(f))?;
        }
    }
    let w = match target_of(st, &idx, action, name, with)? {
        Aim::Plan(w) => w,
        Aim::Stays(m) => return Ok(m),
    };
    let u = Universe::new(&idx, cfg.level);
    let plan = Closure::resolve_with(&w.target, &w.with, &u, &Prefs::builtin(), &w.previous);
    let refused: Vec<Json> = plan.refused.iter().map(|(n, r)| refused_entry(n, r)).collect();
    let mut reply = Json::obj().with("ok", true).with("action", action.name()).with("name", name).with("text", plan.render());
    // PACKAGES.md 6.7 step 1: what stays out of the closure, before anything is downloaded.
    if !plan.left_out.is_empty() {
        let left: Vec<Json> = plan
            .left_out
            .iter()
            .map(|l| Json::obj().with("repo", l.repo.as_str()).with("name", l.name.as_str()).with("version", l.version.as_str()).with("why", l.why.as_str()).with("needed_by", Json::Arr(l.needed_by.iter().map(|n| s(n)).collect())))
            .collect();
        reply = reply.with("left_out", Json::Arr(left));
    }
    let notes: Vec<Json> = missing.iter().cloned().chain(w.gone.iter().map(|g| format!("Zusatz {g}: {} bietet ihn nicht mehr an, er kommt nicht mehr mit", w.target))).map(Json::Str).collect();
    if !notes.is_empty() {
        reply = reply.with("notes", Json::Arr(notes));
    }
    if !plan.ok() {
        let why: Vec<String> = plan.refused.iter().map(|(n, r)| format!("{n}: {r}")).collect();
        let summary = format!("{name}: nicht installierbar ({})", if why.is_empty() { "keine Pakete".to_string() } else { why.join("; ") });
        return Ok(Made { reply: reply.with("installable", false).with("refused", Json::Arr(refused)).with("summary", summary), planned: None });
    }
    let top = plan.packages.iter().find(|p| p.why == "Programm").ok_or("kein Programm im Plan")?;
    let prog = program_of(&top.name).kind(Kind::Policy)?;
    let parts: Vec<String> = plan.packages.iter().map(|p| format!("{}/{} {}", p.repo, p.name, p.version)).collect();
    let pkgs: Vec<Json> = plan
        .packages
        .iter()
        .map(|p| Json::obj().with("repo", p.repo.as_str()).with("name", p.name.as_str()).with("version", p.version.as_str()).with("csize", p.csize).with("isize", p.isize).with("why", p.why.as_str()).with("rust", p.rust))
        .collect();
    let ch = if action == Action::Update { update_changes(&idx, &plan, &w.before) } else { Changes::default() };
    let optional: Vec<Json> = if optional_ask(st) {
        plan.optional.iter().filter(|o| !o.present).map(|o| Json::obj().with("dep", o.dep.as_str()).with("reason", o.reason.as_str())).collect()
    } else {
        Vec::new()
    };
    // Plan 1.6: the user folders always, devices and the web by the program's categories (known after the
    // download, from its .desktop files): both are asked (PM-3) and named in the install report.
    let mut perms: Vec<Json> = bitspkg::repo::tree::wanted(&[]).iter().map(|p| s(&p.describe())).collect();
    perms.push(s("Ton, Grafik und Netz (Port 80/443) dazu, falls es ein Netz-, Browser-, Medien- oder Spielprogramm ist (steht nach dem Herunterladen fest)"));
    let (space, space_refused) = space_verdict(st, &cfg, &plan);
    let choices: Vec<Json> = plan
        .choices
        .iter()
        .map(|c| Json::obj().with("dep", c.dep.as_str()).with("needed_by", c.needed_by.as_str()).with("chosen", format!("{}/{}", c.repo, c.chosen)).with("others", Json::Arr(c.others.iter().map(|o| s(o)).collect())))
        .collect();
    let summary = match action {
        _ if space_refused.is_some() => format!("{} {}: nicht installierbar ({})", top.name, top.version, space_refused.as_ref().map_or("", |r| r.text.as_str())),
        Action::Update if !ch.blocked.is_empty() && !ch.changed.is_empty() => format!("{prog} {}: Aktualisierung blockiert ({} Teile in den Quellen älter als installiert); bleibt", top.version, ch.blocked.len()),
        Action::Update if !ch.is_update => format!("{prog} {}: aktuell, nichts zu tun", top.version),
        Action::Update => format!("{prog} {}, {} Teile geändert, Download {}", top.version, ch.changed.len(), human(plan.download)),
        _ => format!("{} {}, {} Teile, {} (Download {})", top.name, top.version, plan.packages.len(), human(plan.installed), human(plan.download)),
    };
    let mut refused = refused;
    if let Some(r) = &space_refused {
        refused.push(refused_entry("Platz", r));
    }
    let runnable = space_refused.is_none() && (action != Action::Update || ch.is_update);
    reply = reply
        .with("installable", space_refused.is_none())
        .with("choices", Json::Arr(choices))
        .with("program", prog.as_str())
        .with("version", top.version.as_str())
        .with("packages", Json::Arr(pkgs))
        .with("download", plan.download)
        .with("installed", plan.installed)
        .with("optional", Json::Arr(optional))
        .with("with", Json::Arr(plan.with.iter().map(|w| s(w)).collect()))
        .with("refused", Json::Arr(refused))
        .with("permissions", Json::Arr(perms))
        .with("space", space)
        .with("summary", summary);
    if action == Action::Update {
        reply = reply.with("changed", Json::Arr(ch.changed)).with("blocked", Json::Arr(ch.blocked));
    }
    let planned = runnable.then(|| Planned { action, name: name.to_string(), program: prog, parts, download: plan.download, keep_data: false, with: plan.with.clone(), file: None, made: Instant::now() });
    Ok(Made { reply, planned })
}

/// One refusal of a plan as the page reads it: the name, the German reason and its kind (CR-PK-7a-8).
fn refused_entry(name: &str, r: &Refusal) -> Json {
    Json::obj().with("name", name).with("reason", r.text.as_str()).with("kind", r.kind.word())
}

/// What a plan is made for: the target, the Zusätze, and the packages it had (`previous` names, `before` with
/// versions).
struct Wanted {
    target: String,
    with: Vec<String>,
    /// Recorded Zusätze the top package no longer offers (an update drops them, said).
    gone: Vec<String>,
    previous: Vec<String>,
    before: Vec<Part>,
}

enum Aim {
    Plan(Wanted),
    /// An update of a program no source has any more: it stays, the answer says why.
    Stays(Made),
}

/// The target of `action` on `name`: an update starts from the installed closure and its Zusätze (those the top
/// package still offers, as `bitspkg update` takes them); an install from the closure when there is one (a
/// first install from nothing), with the Zusätze asked for.
fn target_of(st: &Store, idx: &[(String, bitspkg::repo::index::Index)], action: Action, name: &str, with: &[String]) -> Result<Aim, Refusal> {
    let prog_guess = program(st, name).kind(Kind::NotFound)?;
    Ok(Aim::Plan(match action {
        Action::Update => {
            let Installed { top, parts, with: had } = installed_closure(st, &prog_guess)?;
            // sync.c:124 check_replacers, as `bitspkg update` says it: a renamed or replaced program is named, never
            // swapped for another name by itself (Georg installs the new one, then removes the old).
            let Some((_, top_pkg)) = search::find(idx, &top) else {
                let tv = parts.iter().find(|p| p.0 == top).map(|p| p.1.as_str()).unwrap_or("");
                let by = update::replacer(idx, &top, tv);
                let summary = match &by {
                    Some(r) => format!("{prog_guess}: {top} ist in keiner Quelle mehr; ersetzt durch {r} (installieren: {r}, dann {prog_guess} entfernen); bleibt"),
                    None => format!("{prog_guess}: {top} ist in keiner Quelle mehr; bleibt, wie es ist"),
                };
                let reply = Json::obj().with("ok", true).with("action", action.name()).with("name", name).with("installable", false).with("replaced_by", by).with("summary", summary);
                return Ok(Aim::Stays(Made { reply, planned: None }));
            };
            let (with, gone) = update::extras_now(top_pkg, &had);
            Wanted { target: top, with, gone, previous: parts.iter().map(|p| p.0.clone()).collect(), before: parts }
        }
        _ => match installed_closure(st, &prog_guess) {
            Ok(i) => Wanted { target: name.to_string(), with: with.to_vec(), gone: Vec::new(), previous: i.parts.iter().map(|p| p.0.clone()).collect(), before: i.parts },
            // Not installed (or not readable, said): planned from nothing, as a first install.
            Err(e) => {
                crate::event("pkg.plan.no_closure", &[("name", name), ("kind", e.kind.word()), ("reason", &e.text)]);
                Wanted { target: name.to_string(), with: with.to_vec(), gone: Vec::new(), previous: Vec::new(), before: Vec::new() }
            }
        },
    }))
}

/// An update's parts that change and those it is blocked by.
#[derive(Default)]
struct Changes {
    changed: Vec<Json>,
    blocked: Vec<Json>,
    is_update: bool,
}

/// The same predicate as `bitspkg update` (update.rs diff, pacman's vercmp, epoch first): an update is something
/// newer, added or gone with nothing older; an older part in the sources blocks it (sync.c:85 check_literal:
/// "local is newer"), never a downgrade.
fn update_changes(idx: &[(String, bitspkg::repo::index::Index)], plan: &bitspkg::repo::resolve::Plan, before: &[Part]) -> Changes {
    let mut ch = Changes::default();
    let now_parts: Vec<Part> = plan
        .packages
        .iter()
        .map(|p| {
            let sha = match search::pkg(idx, &p.repo, &p.name) {
                Some(k) => k.sha256.clone(),
                // The resolver takes every package from `idx`; one not found there is said and compared with an
                // empty sum (a changed part), as before.
                None => {
                    crate::event("pkg.plan.no_index_entry", &[("name", &p.name), ("repo", &p.repo)]);
                    String::new()
                }
            };
            (p.name.clone(), p.version.clone(), sha)
        })
        .collect();
    let d = update::diff(before, &now_parts);
    ch.is_update = d.is_update();
    for (n, a, b) in &d.newer {
        ch.changed.push(Json::obj().with("name", n.as_str()).with("from", a.as_str()).with("to", b.as_str()));
    }
    for (n, v) in &d.added {
        ch.changed.push(Json::obj().with("name", n.as_str()).with("from", Json::Null).with("to", v.as_str()));
    }
    for (n, v) in &d.removed {
        ch.changed.push(Json::obj().with("name", n.as_str()).with("from", v.as_str()).with("to", Json::Null));
    }
    for (n, a, b) in &d.older {
        ch.blocked.push(Json::obj().with("name", n.as_str()).with("installed", a.as_str()).with("sources", b.as_str()).with("reason", "in den Quellen älter als installiert (pacman: local is newer): kein Downgrade, wird übersprungen"));
    }
    ch
}

/// D4 as apply.rs's "space (D4)" step judges it, before anything is fetched (diskspace.c:433's place in pacman):
/// a plan that would not fit is no plan. The answer's space part and the refusal, if any.
fn space_verdict(st: &Store, cfg: &bitspkg::repo::sources::Config, plan: &bitspkg::repo::resolve::Plan) -> (Json, Option<Refusal>) {
    let on = st.apps.ancestors().find(|a| a.is_dir()).unwrap_or(&st.root).to_path_buf();
    match apply::free_space(&on) {
        Ok((total, avail)) => {
            let limit = cfg.space_max_gb.map(|g| g.saturating_mul(apply::GB)).unwrap_or(total / 2);
            let how = if cfg.space_max_gb.is_some() { "pkg.space.max_gb" } else { "die Hälfte von /data" };
            // A store that cannot be counted is no room to plan with: the install would refuse it the same way.
            let used = match apply::store_bytes(st) {
                Ok(u) => u,
                Err(e) => return (Json::obj().with("error", e.as_str()).with("fits", false), Some(Refusal::new(Kind::Unreadable, e))),
            };
            let verdict = apply::space_fits(plan.installed, plan.download, avail, used, limit, how);
            let j = Json::obj().with("free", avail).with("total", total).with("limit", limit).with("used", used).with("fits", verdict.is_ok());
            (j, verdict.err().map(|e| Refusal::new(Kind::Space, e)))
        }
        Err(e) => (Json::obj().with("error", e), None),
    }
}

fn remove_plan(st: &Store, name: &str, keep_data: bool) -> Result<Made, Refusal> {
    let prog = program(st, name).kind(Kind::NotFound)?;
    // A folder that cannot be listed plans like no versions ("nicht installiert", nothing removed); it is said.
    let versions = st.versions(&prog).unwrap_or_else(|e| {
        crate::event("pkg.plan.versions_unreadable", &[("program", &prog), ("reason", &e)]);
        Vec::new()
    });
    if versions.is_empty() {
        let not = Refusal::new(Kind::NotFound, format!("{prog} ist nicht installiert"));
        let reply = Json::obj().with("ok", true).with("action", "remove").with("name", name).with("installable", false).with("refused", Json::Arr(vec![refused_entry(&prog, &not)])).with("summary", format!("{prog}: nicht installiert"));
        return Ok(Made { reply, planned: None });
    }
    let (progs, _) = bitspkg::space::report(st, Some(&prog)).kind(Kind::Unreadable)?;
    let p = progs.iter().find(|p| p.name == prog);
    let own = p.map(|p| p.own.bytes).unwrap_or(0);
    let data = p.and_then(|p| p.data.as_ref()).map(|d| d.size.bytes).unwrap_or(0);
    let current = st.current(&prog).unwrap_or_else(|| "-".into());
    // remove(.., keep_data = false) takes the data folder with it (pacman -R has no such folder; its .pacsave
    // files are the nearest), `keep_data` leaves it (CR-PK-7a-1, "Meine Daten behalten"): the plan says which.
    // D8: every program has its own parts, so no other program needs this one's (pacman -R's "required by",
    // remove.c:203, cannot happen); Georg's page names that.
    let has_data = st.data_dir(&prog).exists();
    let data_removed = has_data && !keep_data;
    let data_text = match (has_data, keep_data) {
        (false, _) => "kein Datenordner".to_string(),
        (true, true) => format!("Datenordner ({}) bleibt", human(data)),
        (true, false) => format!("Datenordner ({}) wird gelöscht", human(data)),
    };
    let freed = if data_removed { own.saturating_add(data) } else { own };
    let summary = format!("{prog} {current}, {} Fassungen, {} frei; {data_text}; andere Programme bleiben unberührt", versions.len(), human(freed));
    let reply = Json::obj()
        .with("ok", true)
        .with("action", "remove")
        .with("name", name)
        .with("installable", true)
        .with("program", prog.as_str())
        .with("version", current.as_str())
        .with("versions", Json::Arr(versions.iter().map(|v| s(v)).collect()))
        .with("frees", own)
        .with("data", data)
        .with("data_removed", data_removed)
        .with("keep_data", keep_data)
        .with("used_by", Json::Arr(Vec::new()))
        .with("summary", summary);
    Ok(Made { reply, planned: Some(Planned { action: Action::Remove, name: name.to_string(), program: prog, parts: versions, download: 0, keep_data, with: Vec::new(), file: None, made: Instant::now() }) })
}

pub fn make(cx: &Ctx, action: Action, name: &str) -> Result<Made, Refusal> {
    make_with(cx, action, name, false, &[])
}

/// `make` with the removal's `keep_data` (only a removal reads it) and an install's Zusätze `with`.
pub fn make_with(cx: &Ctx, action: Action, name: &str, keep_data: bool, with: &[String]) -> Result<Made, Refusal> {
    if name.is_empty() || name.len() > 256 || name.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Refusal::new(Kind::NotFound, format!("{name:?} ist kein Programmname")));
    }
    let st = cx.store();
    match action {
        Action::Remove => remove_plan(&st, name, keep_data),
        _ => closure_plan(cx, &st, action, name, with, None),
    }
}

/// PK-F: the install plan of a package file (`fileplan::take` read it): the file's facts and the closure with its
/// dependencies from the loaded lists. The plan that installs the service's copy `f`; a reader's plan has none.
pub fn make_file(cx: &Ctx, f: Option<crate::fileplan::FilePlan>, facts: &Facts) -> Result<Made, Refusal> {
    let st = cx.store();
    let target = format!("{FILE_REPO}/{}", facts.info.name);
    let m = closure_plan(cx, &st, Action::Install, &target, &[], Some(facts))?;
    let reply = m.reply.with("from_file", true).with("file", crate::fileplan::facts_json(facts));
    Ok(Made { reply, planned: m.planned.map(|p| Planned { file: f, ..p }) })
}

/// Runs a plan (in `work`'s thread). The final line of `do`: `{"ok":true,"done":true,...}` or the refusal.
pub fn run(cx: &Ctx, p: &Planned) -> Json {
    let j = run_plan(cx, p);
    // A plan runs once: the copy of its package file is not needed any more, installed or refused.
    if let Some(f) = &p.file {
        bitspkg::repo::localpkg::drop_copy(&f.copy);
    }
    j
}

fn run_plan(cx: &Ctx, p: &Planned) -> Json {
    let fail = |code: &str, kind: &str, msg: String, report: Vec<String>| {
        crate::event("pkg.daemon.do_refused", &[("action", p.action.name()), ("name", &p.name), ("kind", kind), ("reason", &msg)]);
        Json::obj().with("ok", false).with("error", code).with("kind", kind).with("message", msg).with("report", Json::Arr(report.iter().map(|l| s(l)).collect()))
    };
    let stale = |msg: String| fail("stale_plan", "stale_plan", msg, Vec::new());
    // A package file: its copy must still be the one planned.
    let facts = match p.file.as_ref().map(|f| crate::fileplan::again(cx, f)).transpose() {
        Ok(f) => f,
        Err(e) => return stale(format!("Plan gilt nicht mehr: {e}")),
    };
    // The plan must still hold: the same packages (and Zusätze) as when Georg (or Claude) saw it.
    if p.action != Action::Remove {
        let again = match &facts {
            Some(f) => closure_plan(cx, &cx.store(), p.action, &p.name, &[], Some(f)),
            None => make_with(cx, p.action, &p.name, false, &p.with),
        };
        match again {
            Ok(m) if holds(&p.parts, m.planned.as_ref()) => {}
            Ok(Made { planned: None, reply }) => {
                return stale(format!("Plan gilt nicht mehr: {}", reply.str("summary").unwrap_or("nicht mehr ausführbar")));
            }
            Ok(_) => return stale(format!("Plan veraltet: {} bringt jetzt andere Teile als geplant; bitte neu planen", p.name)),
            Err(e) => return stale(format!("Plan gilt nicht mehr: {e}")),
        }
    } else if cx.store().versions(&p.program).unwrap_or_else(|e| {
        // Not listable: the plan counts as stale (refused), as before; the reason is said.
        crate::event("pkg.plan.versions_unreadable", &[("program", &p.program), ("reason", &e)]);
        Vec::new()
    }) != p.parts
    {
        return stale(format!("Plan veraltet: die Fassungen von {} haben sich geändert; bitte neu planen", p.program));
    }
    let st = cx.store();
    let cfg = match cx.config(&st) {
        Ok(c) => c,
        Err(e) => return fail("config", "config", e, Vec::new()),
    };
    let done = |lines: Vec<String>| Json::obj().with("ok", true).with("done", true).with("action", p.action.name()).with("program", p.program.as_str()).with("report", Json::Arr(lines.iter().map(|l| s(l)).collect()));
    match p.action {
        Action::Install => {
            let target = match (&p.file, &facts) {
                (Some(f), Some(facts)) => apply::Target::File(&f.copy, facts),
                _ => apply::Target::Repo(&p.name),
            };
            let r = apply::install_target(&st, &cfg, target, &p.with, &Fetcher::standard());
            match r.refused {
                Some(why) => fail("refused", why.kind.word(), why.text, r.lines),
                None => done(r.lines.clone()).with("version", r.version.as_str()).with("already", r.already),
            }
        }
        Action::Update => {
            let fetcher = Fetcher::standard();
            let ucx = update::Ctx { st: &st, cfg: &cfg, fetcher: &fetcher, now: crate::now() };
            let r = update::run(&ucx, &[], Some(&p.program), false);
            // The report carries each program's own reasons; the run as a whole has no single kind.
            if r.failed > 0 { fail("refused", Kind::Other.word(), format!("{}: Aktualisierung abgelehnt (Gründe im Bericht)", p.program), r.lines) } else { done(r.lines) }
        }
        Action::Remove => match bitspkg::remove::remove(&st, &p.program, p.keep_data) {
            Ok(r) => done(vec![format!("{} entfernt ({}; Datenordner {}; {} frei)", p.program, r.versions.join(" "), if r.data_removed { "entfernt" } else if p.keep_data { "behalten" } else { "keiner" }, human(r.freed))]).with("freed", r.freed),
            Err(e) => fail("refused", Kind::Other.word(), e, Vec::new()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned(parts: &[&str]) -> Planned {
        Planned { action: Action::Install, name: "jq".into(), program: "jq".into(), parts: parts.iter().map(|p| p.to_string()).collect(), download: 0, keep_data: false, with: Vec::new(), file: None, made: Instant::now() }
    }

    /// CR-PK-7a-1: a removal plan with `keep_data` says the data folder stays, carries it, and the removal it
    /// runs leaves the folder; without it the folder goes.
    #[test]
    fn keep_data_rides_from_the_plan_to_the_removal() {
        let d = std::env::temp_dir().join(format!("bitspkgd-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let t = d.join("tree");
        std::fs::create_dir_all(t.join("bin")).unwrap();
        std::fs::write(t.join("package.toml"), "format = 1\nname = \"demo\"\nversion = \"1.0\"\nen = \"A demo\"\nprogram = \"bin/demo\"\n").unwrap();
        std::fs::write(t.join("bin/demo"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(t.join("bin/demo"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let pkg = d.join("pkg");
        bitspkg::build::build(&t, None, Some(&pkg)).unwrap();
        let st = Store::new(&d.join("root"));
        for keep in [true, false] {
            bitspkg::install::install(&st, &pkg).unwrap();
            let data = st.data_dir("demo");
            std::fs::create_dir_all(&data).unwrap();
            std::fs::write(data.join("mine.txt"), "Georgs Datei").unwrap();
            let m = remove_plan(&st, "demo", keep).unwrap();
            assert_eq!(m.reply.get("keep_data").and_then(Json::as_bool), Some(keep), "{}", m.reply.to_text());
            assert_eq!(m.reply.get("data_removed").and_then(Json::as_bool), Some(!keep));
            assert!(m.reply.str("summary").unwrap().contains(if keep { "bleibt" } else { "wird gelöscht" }));
            let p = m.planned.unwrap();
            assert_eq!(p.keep_data, keep);
            let r = bitspkg::remove::remove(&st, &p.program, p.keep_data).unwrap();
            assert_eq!((r.data_removed, data.join("mine.txt").exists()), (!keep, keep));
            let _ = std::fs::remove_dir_all(&data);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 32 in the plan: a store that cannot be counted is no room to plan with (`fits: false`, the reason).
    #[test]
    fn a_store_that_cannot_be_counted_does_not_fit() {
        let d = std::env::temp_dir().join(format!("bitspkgd-space-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let st = Store::new(&d);
        std::fs::create_dir_all(&st.apps).unwrap();
        let cfg = bitspkg::repo::sources::Config { level: bitspkg::repo::sources::Level::Generic, sources: Vec::new(), origin: "test".into(), space_max_gb: None, updates: Default::default() };
        let plan = bitspkg::repo::resolve::Plan::default();
        let (j, why) = space_verdict(&st, &cfg, &plan);
        assert_eq!((j.get("fits").and_then(Json::as_bool), why), (Some(true), None), "no store yet: room");
        std::fs::write(st.content(), b"not a folder").unwrap();
        let (j, why) = space_verdict(&st, &cfg, &plan);
        let why = why.expect("refused");
        assert!(why.text.contains("lässt sich nicht auflisten") && why.kind == Kind::Unreadable, "{why:?}");
        assert_eq!((j.get("fits").and_then(Json::as_bool), j.str("error")), (Some(false), Some(why.text.as_str())));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_plan_holds_only_with_the_same_parts() {
        let was = vec!["fixture/jq 1.8.2-1".to_string(), "fixture/oniguruma 6.9.10-1".to_string()];
        assert!(holds(&was, Some(&planned(&["fixture/jq 1.8.2-1", "fixture/oniguruma 6.9.10-1"]))));
        assert!(!holds(&was, Some(&planned(&["fixture/jq 1.8.3-1", "fixture/oniguruma 6.9.10-1"]))), "a refresh brought another version: stale");
        assert!(!holds(&was, Some(&planned(&["fixture/jq 1.8.2-1"]))), "another closure: stale");
        assert!(!holds(&was, None), "no longer runnable: stale");
    }
}
