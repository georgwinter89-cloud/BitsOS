//! `bitspkg install NAME` (PK-6d): a program from the repositories becomes a BitsOS package (plan 1.6, 1.7, 1.9
//! "Space"). The order is what makes a cut harmless (PK-1's rule): resolve (PK-6c), the space check (D4), the
//! downloads and their checks happen before the store lock and touch only `/data/bitspkg/cache`; then, under the
//! lock, the packages go into `/apps/.pkgs` (each entry whole or not at all), the program's root tree is built in
//! a staging folder, the hooks are emulated there, and only then does `current` move. A cut at any of the named
//! points (`after download`, `after verify`, `after unpack`, `after triggers`, `before switch`, `after switch`)
//! leaves the previous state running; the next run takes what is complete (cache, `.pkgs` entries) and finishes.
//! Every choice and refusal goes into the install report (German, one fact per line).

use super::download::Fetcher;
use super::fetchpkg::{self, Have, Job};
use super::meta;
use super::pkgs::{self, Dropped, Linker, List, OriginFacts};
use super::refresh::{self, event};
use super::index::Index;
use super::localpkg::{self, FILE_REPO, Facts};
use super::resolve::{Closure, Plan, Planned, Universe, policy};
use super::search;
use super::sources::{self, Config};
use super::syncdb::Pkg;
use super::tree::{self, Part};
use super::apply_report::{Installed, hooks_failed, report_installed};
use crate::cut::step;
use crate::fsx;
use crate::kind::{Kind, KindOf, Refusal};
use crate::manifest::{Manifest, Origin};
use crate::names::{folder_of, pacman_of, program_of, program_version};
use crate::space::human;
use crate::store::Store;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

pub const GB: u64 = 1 << 30;

#[derive(Debug, Default)]
pub struct Report {
    pub lines: Vec<String>,
    pub program: String,
    pub version: String,
    /// The same closure was installed already: it is current now.
    pub already: bool,
    pub refused: Option<Refusal>,
}

impl Report {
    pub(super) fn line(&mut self, s: impl Into<String>) {
        let s = s.into();
        crate::progress::line(&s);
        self.lines.push(s);
    }
    pub fn text(&self) -> String {
        let mut o: String = self.lines.iter().map(|l| format!("{l}\n")).collect();
        if let Some(r) = &self.refused {
            o.push_str(&format!("abgelehnt: {r}\n"));
        }
        o
    }
}

/// (total, available) bytes of the file system holding `p`: statfs's f_blocks and f_bavail in its unit
/// (f_frsize, else f_bsize), what `df -P` shows.
pub fn free_space(p: &Path) -> Result<(u64, u64), String> {
    let path = fsx::s(p)?;
    match usys::statfs_blocks(path) {
        Ok((unit, blocks, _, avail)) => Ok((blocks.saturating_mul(unit), avail.saturating_mul(unit))),
        Err(e) => Err(format!("freier Platz von {path} nicht messbar (statfs: Fehler {e})")),
    }
}

/// Bytes of the content store (every program file is one of its files; a hard-linked inode once).
/// D4's verdict (diskspace.c:433 _alpm_check_diskspace's role): `unpacked` new bytes and `download` must fit in
/// `avail`, and the programs (`used`) may grow to `limit` (`how` names where it comes from). bitspkgd's plan asks
/// the same before anything runs.
pub fn space_fits(unpacked: u64, download: u64, avail: u64, used: u64, limit: u64, how: &str) -> Result<(), String> {
    let needed = unpacked.saturating_add(download);
    if needed > avail {
        return Err(format!("zu wenig Platz auf /data: gebraucht {} ({} entpackt + {} Download), frei {}; nichts wurde heruntergeladen", human(needed), human(unpacked), human(download), human(avail)));
    }
    if used.saturating_add(unpacked) > limit {
        return Err(format!(
            "Programme dürfen höchstens {} belegen ({how}); belegt sind {}, dazu kämen {}; nichts wurde heruntergeladen",
            human(limit),
            human(used),
            human(unpacked)
        ));
    }
    Ok(())
}

/// A file of an unpacked package's META_DIR; not there is `None` (that package has none), a read that fails
/// otherwise is an event and counts as none.
fn meta_bytes(entry: &Path, name: &str) -> Option<Vec<u8>> {
    let p = entry.join(pkgs::META_DIR).join(name);
    match fs::read(&p) {
        Ok(b) => Some(b),
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                fsx::io_event("pkg.meta.unreadable", &p, &e);
            }
            None
        }
    }
}

/// The store files a failed install added have no link left: gc takes them; what it cannot take is an event
/// (`bitspkg gc` tries again), the failure stays the answer.
fn gc_after_failure(st: &Store) {
    if let Err(e) = st.gc_content() {
        fsx::io_event("pkg.install.gc_failed", &st.content(), &e);
    }
}

/// The bytes the store's content files take (what D4's limit counts): 0 before the first install (no store
/// yet). A store or an entry that cannot be looked at is the error, so the limit never passes on a guess; an
/// entry gone meanwhile (a gc) counts nothing.
pub fn store_bytes(st: &Store) -> Result<u64, String> {
    let dir = st.content();
    let no_list = |e: std::io::Error| format!("{}: der Programmspeicher lässt sich nicht auflisten ({e}); nichts installiert", dir.display());
    let rd = match fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(no_list(e)),
    };
    let mut sum = 0u64;
    for e in rd {
        let e = e.map_err(no_list)?;
        match e.metadata() {
            Ok(m) if m.is_file() => sum = sum.saturating_add(m.len()),
            Ok(_) => {}
            Err(x) if x.kind() == std::io::ErrorKind::NotFound => {}
            Err(x) => return Err(format!("{}: im Programmspeicher nicht lesbar ({x}); nichts installiert", e.path().display())),
        }
    }
    Ok(sum)
}

/// The `.pkgs` folder for `pkg`: its version's folder name, or with the package's hash appended when another
/// build of the same version (another repository) holds that name. (folder, already unpacked)
fn folder_for(st: &Store, pkg: &Pkg) -> Result<(String, bool), String> {
    let base = folder_of(&pkg.version)?;
    for cand in [base.clone(), format!("{base}~{}", &pkg.sha256[..8])] {
        let e = st.pkgs_entry(&pkg.name, &cand);
        if !e.is_dir() {
            return Ok((cand, false));
        }
        if pkgs::read_origin_sha(st, &pkg.name, &cand).as_deref() == Some(pkg.sha256.as_str()) && pkgs::read_list(st, &pkg.name, &cand).is_ok() {
            return Ok((cand, true));
        }
    }
    Err(format!("{}: zwei andere Fassungen von {} liegen schon in .pkgs", pkg.name, pkg.version))
}

struct Item {
    repo: String,
    pkg: Pkg,
    folder: String,
    present: bool,
    top: bool,
    /// The plan knew its file list (the check after the download must agree with it).
    listed: bool,
    /// PK-F: the package file it is (never downloaded, never signed, never deleted here).
    file: Option<std::path::PathBuf>,
}

/// An installed version of `prog` whose closure is exactly `uses` with the same Zusätze `with`, and the largest
/// closure count of `base`. A version list or a manifest that cannot be read stops the install: the next "+n"
/// could name a version that is there, and a version that cannot be read could be the one to reuse.
fn same_closure(st: &Store, prog: &str, base: &str, uses: &[(String, String)], with: &[String]) -> Result<(Option<String>, u32), Refusal> {
    let (mut same, mut max) = (None, 0);
    let unreadable = |e: String| Refusal::new(Kind::Unreadable, format!("{prog}: die Liste der installierten Fassungen ist nicht lesbar ({e}); nichts installiert"));
    for v in st.versions(prog).map_err(unreadable)? {
        let Some(n) = v.strip_prefix(&format!("{base}+")).and_then(|n| n.parse::<u32>().ok()) else { continue };
        max = max.max(n);
        if let Some(m) = st.manifest_if_there(prog, &v).map_err(unreadable)?
            && m.uses.iter().map(|u| (u.pkg.clone(), u.version.clone())).collect::<Vec<_>>() == uses
            && m.with == with
        {
            same = Some(v);
        }
    }
    Ok((same, max))
}

/// What an install is of: a name in the sources, or a package file (PK-F) read by `localpkg::inspect`.
#[derive(Clone, Copy)]
pub enum Target<'a> {
    Repo(&'a str),
    File(&'a Path, &'a Facts),
}

impl Target<'_> {
    /// What the resolver is asked for: the file is the one package of its own index.
    fn what(&self) -> String {
        match self {
            Target::Repo(w) => w.to_string(),
            Target::File(_, f) => format!("{FILE_REPO}/{}", f.info.name),
        }
    }
    fn facts(&self) -> Option<&Facts> {
        match self {
            Target::Repo(_) => None,
            Target::File(_, f) => Some(f),
        }
    }
}

/// `what` with the Zusätze `with` (CR-PK-7a-2: %OPTDEPENDS% texts of the program, none for a plain install).
pub fn install(st: &Store, cfg: &Config, what: &str, with: &[String], fetcher: &Fetcher) -> Report {
    install_target(st, cfg, Target::Repo(what), with, fetcher)
}

/// The install of `target`; its refusal is in the report.
pub fn install_target(st: &Store, cfg: &Config, target: Target, with: &[String], fetcher: &Fetcher) -> Report {
    let mut rep = Report::default();
    if let Err(e) = run(st, cfg, target, with, fetcher, &mut rep) {
        event("pkg.install.refused", &[("target", &target.what()), ("kind", e.kind.word()), ("reason", &e.text)]);
        rep.refused = Some(e);
    }
    rep
}

// Install's steps, one after the other: resolve, the packages, the short-cut for a closure that is installed and
// current, the space, download and verify, then under the store lock the `.pkgs` entries, the tree and the switch.
fn run(st: &Store, cfg: &Config, target: Target, with: &[String], fetcher: &Fetcher, rep: &mut Report) -> Result<(), Refusal> {
    let (idx, plan) = resolve(st, cfg, &target.what(), with, target.facts(), rep)?;
    let with = plan.with.as_slice();
    let (top, prog) = program_for(st, &plan, target.facts(), rep)?;
    rep.program = prog.clone();
    let file = match target {
        Target::File(p, _) => Some(p),
        Target::Repo(_) => None,
    };
    let mut items = items_of(st, &idx, &plan, top, file)?;
    let uses: Vec<(String, String)> = items.iter().map(|i| (i.pkg.name.clone(), i.folder.clone())).collect();
    let base = folder_of(&top.version)?;
    let cache = fetchpkg::cache_dir(&st.root);
    let mut cu = fetchpkg::CacheUse::take(&cache)?;
    if let (Some(v), _) = same_closure(st, &prog, &base, &uses, with)?
        && st.current(&prog).as_deref() == Some(v.as_str())
    {
        return register_again(st, &prog, &v, &items, &mut cu, rep);
    }
    check_space(st, cfg, &items, &cache, rep)?;

    // ---- download and verify (no store lock: a second bitspkg is never kept waiting by the network) ----
    let net = Net { st, cfg, fetcher, cache: &cache, skips: fetchpkg::Skips::default() };
    let first: Vec<usize> = (0..items.len()).filter(|&n| !items[n].present && items[n].file.is_none()).collect();
    let mut got = fetch_verify(&net, &items, &first, rep, true)?;
    // The package file is there already; nothing signs it (Georg chose it, the plan said so).
    got.extend(items.iter().enumerate().filter_map(|(n, i)| i.file.clone().map(|file| (n, (Have { file, sig: None, from: String::new(), bytes: 0, fallbacks: Vec::new() }, String::new())))));

    // ---- under the store lock: .pkgs entries, the tree, the switch ----
    let lock = lock_with_entries(st, &net, &mut items, &mut got, rep)?;
    let uses: Vec<(String, String)> = items.iter().map(|i| (i.pkg.name.clone(), i.folder.clone())).collect();
    let (same, max) = same_closure(st, &prog, &base, &uses, with)?;
    if let Some(v) = same {
        let (old, failed) = crate::install::switch_locked(st, &lock, &prog, &v)?;
        rep.version = v.clone();
        rep.already = true;
        rep.line(format!("{prog} {v} war mit genau diesen Paketen schon installiert: jetzt aktuell (vorher {})", old.as_deref().unwrap_or("-")));
        hooks_failed(rep, failed);
        cu.done(file_names(&items));
        return Ok(());
    }
    let version = program_version(&top.version, max + 1)?;
    // The id, the version list and the manifests commit reads, before the first change (the `.pkgs` entries).
    crate::install::can_commit(st, &prog, &version)?;
    rep.version = version.clone();
    let mut lk = Linker::new(st);
    let un = match unpack_all(st, &mut lk, &items, &got) {
        Ok(u) => u,
        Err(e) => {
            gc_after_failure(st);
            return Err(e);
        }
    };
    step("after unpack");
    rep.line(format!("Pakete: {} ({} neu entpackt, {} schon in /apps/.pkgs)", un.parts.len(), un.fresh, un.parts.len() - un.fresh));
    let top_pkg = &items.iter().find(|i| i.top).ok_or("kein Programm")?.pkg;
    let names = tree::Names { prog: &prog, version: &version, with, de: "", en: &top_pkg.desc };
    let built = build_tree(st, &mut lk, &names, &un.parts)?;
    let (id, previous, failed) = crate::install::commit(st, &built.manifest)?;
    report_installed(rep, &Installed { prog: &prog, version: &version, id, previous: previous.as_deref() }, &built, &lk, &un);
    hooks_failed(rep, failed);
    cu.done(file_names(&items));
    event("pkg.install.done", &[("name", &prog), ("version", &version), ("packages", &un.parts.len().to_string()), ("unpacked", &un.fresh.to_string())]);
    Ok(())
}

/// The closure of `what` with the Zusätze `with` from the loaded indexes (PK-6c); its lines go into the report.
/// A refused plan answers with the kind of its first refusal. A package `file` is an index of its own, searched
/// first, after the check that no loaded list knows its name.
fn resolve(st: &Store, cfg: &Config, what: &str, with: &[String], file: Option<&Facts>, rep: &mut Report) -> Result<(Vec<(String, Index)>, Plan), Refusal> {
    let (mut idx, missing) = search::indexes(&st.root, cfg);
    for m in missing {
        rep.line(format!("Hinweis: {m}"));
    }
    match file {
        None if idx.is_empty() => return Err(Refusal::new(Kind::NotLoaded, "keine Quelle geladen: zuerst bitspkg refresh")),
        None => {}
        Some(f) => {
            for l in add_file(&mut idx, f)? {
                rep.line(format!("Hinweis: {l}"));
            }
        }
    }
    let u = Universe::new(&idx, cfg.level);
    let guess = what.rsplit('/').next().unwrap_or(what);
    let previous = match program_of(guess) {
        Ok(g) => installed_parts(st, &g)?,
        Err(_) => Vec::new(),
    };
    let plan = Closure::resolve_with(what, with, &u, &policy::Prefs::builtin(), &previous);
    for l in plan.render().lines() {
        rep.line(l);
    }
    if !plan.ok() {
        let kind = plan.refused.first().map_or(Kind::Package, |(_, r)| r.kind);
        return Err(Refusal::new(kind, format!("{what} kann nicht installiert werden (Gründe oben)")));
    }
    Ok((idx, plan))
}

/// PK-F: the package file as an index of its own, first in `idx`, once no loaded list knows its name (no shadowing
/// of a package of the sources). Its notes for the plan and the report: where it comes from, and what is not
/// checked while no list is loaded.
pub fn add_file(idx: &mut Vec<(String, Index)>, f: &Facts) -> Result<Vec<String>, Refusal> {
    if let Some((r, n)) = localpkg::shadowed(idx, &f.info.name) {
        return Err(Refusal::new(Kind::Conflict, format!("{}: {} heißt wie {r}/{n} der Paketquellen; ein Programm aus einer Datei darf kein Paket der Quellen verdecken", f.filename, f.info.name)));
    }
    let mut v = vec![format!("Aus einer Datei: {} ({} Bytes, sha256 {}); nicht aus den Arch-Quellen, keine Signatur prüft sie", f.filename, f.bytes, f.sha256)];
    if idx.is_empty() {
        v.push("keine Paketquelle geladen: Abhängigkeiten lassen sich nicht auflösen; ob eine Quelle denselben Namen kennt, prüft das nächste Laden".into());
    }
    idx.insert(0, (FILE_REPO.to_string(), f.index()));
    Ok(v)
}

/// The manifest of `prog`'s current version; none when it has no current version or its manifest is not there. A
/// link or manifest that cannot be read stops the install: planned as a first one, it could drop parts the
/// program uses now.
fn current_manifest(st: &Store, prog: &str) -> Result<Option<Manifest>, Refusal> {
    let unreadable = |e: String| Refusal::new(Kind::Unreadable, format!("{prog}: die Liste der installierten Teile ist nicht lesbar ({e}); nichts installiert"));
    let Some(v) = st.current_read(prog).map_err(unreadable)? else { return Ok(None) };
    st.manifest_if_there(prog, &v).map_err(unreadable)
}

/// The pacman packages the current version of `prog` is made of (what the plan keeps).
fn installed_parts(st: &Store, prog: &str) -> Result<Vec<String>, Refusal> {
    Ok(current_manifest(st, prog)?.map(|m| m.origins.into_iter().map(|o| o.name).collect()).unwrap_or_default())
}

/// PK-F: a program from a file and one from the sources never take each other's folder, and a file updates only
/// with a higher version than the installed one.
pub fn file_rules(st: &Store, prog: &str, file: Option<&Facts>) -> Result<(), Refusal> {
    let Some(m) = current_manifest(st, prog)? else { return Ok(()) };
    let Some(had) = m.top_origin() else { return Ok(()) };
    match file {
        None if had.repo == FILE_REPO => Err(Refusal::new(Kind::Conflict, format!("{prog} ist aus einer Datei installiert; ein Paket der Quellen nimmt seinen Platz nicht ein (zuerst {prog} entfernen)"))),
        None => Ok(()),
        Some(_) if had.repo != FILE_REPO => Err(Refusal::new(Kind::Conflict, format!("{prog} ist aus den Paketquellen ({}) installiert; eine Datei nimmt seinen Platz nicht ein", had.repo))),
        Some(f) if super::vercmp::vercmp(&f.info.version, &had.version) <= 0 => {
            let how = if super::vercmp::vercmp(&f.info.version, &had.version) == 0 { "dieselbe Fassung" } else { "älter" };
            Err(Refusal::new(Kind::Policy, format!("{prog} ist schon in Fassung {} installiert; {} ist {how}: nur eine neuere Datei aktualisiert", had.version, f.info.version)))
        }
        Some(_) => Ok(()),
    }
}

/// The plan's program package and its name in BitsOS, refused when that folder belongs to another program.
fn program_for<'p>(st: &Store, plan: &'p Plan, file: Option<&Facts>, rep: &mut Report) -> Result<(&'p Planned, String), Refusal> {
    let top = plan.packages.iter().find(|p| p.why == "Programm").ok_or("kein Programm im Plan")?;
    let prog = program_of(&top.name)?;
    if prog != top.name {
        rep.line(format!("Programmname in BitsOS: {prog} (pacman: {})", top.name));
    }
    // A mapped name can meet another package's (`a.b` and `a_b`): a folder from the repositories whose closure
    // does not hold this pacman name belongs to another program. Whose it is must be read, never guessed.
    let parts = installed_parts(st, &prog)?;
    if let Some(first) = parts.first()
        && !parts.contains(&top.name)
    {
        return Err(Refusal::new(Kind::Conflict, format!("{prog}: der Ordner gehört schon zu einem anderen Programm ({first}), nicht zu {}", top.name)));
    }
    file_rules(st, &prog, file)?;
    Ok((top, prog))
}

/// Each planned package with its index entry (checked) and its `.pkgs` folder.
fn items_of(st: &Store, idx: &[(String, Index)], plan: &Plan, top: &Planned, file: Option<&Path>) -> Result<Vec<Item>, Refusal> {
    let mut items = Vec::new();
    for p in &plan.packages {
        let pkg = search::pkg(idx, &p.repo, &p.name).cloned().ok_or_else(|| format!("{}/{} fehlt im Index", p.repo, p.name)).kind(Kind::Package)?;
        crate::names::check_sha256(&pkg.sha256).map_err(|e| format!("{}: %SHA256SUM% {e}", pkg.name)).kind(Kind::Package)?;
        if pkg.filename.is_empty() || pkg.filename.contains('/') || pkg.filename.starts_with('.') {
            return Err(Refusal::new(Kind::Package, format!("{}: %FILENAME% {:?} ist kein Dateiname", pkg.name, pkg.filename)));
        }
        let (folder, present) = folder_for(st, &pkg)?;
        let file = file.filter(|_| p.repo == FILE_REPO).map(Path::to_path_buf);
        items.push(Item { repo: p.repo.clone(), top: p.name == top.name, pkg, folder, present, listed: p.listed, file });
    }
    Ok(items)
}

/// The closure is installed and current: a run cut after its switch did not register the version with the
/// services (settings, rules, actions), so that is done again here (the hooks are idempotent), under the lock as
/// every registration; that run's downloads go now (plan 1.9).
fn register_again(st: &Store, prog: &str, v: &str, items: &[Item], cu: &mut fetchpkg::CacheUse, rep: &mut Report) -> Result<(), Refusal> {
    rep.version = v.to_string();
    rep.already = true;
    rep.line(format!("{prog} {v} ist mit genau diesen Paketen schon installiert und aktuell"));
    let lock = st.lock()?;
    let (_, failed) = crate::install::switch_locked(st, &lock, prog, v)?;
    hooks_failed(rep, failed);
    cu.done(file_names(items));
    Ok(())
}

/// D4's space check, before any download: what is unpacked and downloaded anew against the volume and the limit.
fn check_space(st: &Store, cfg: &Config, items: &[Item], cache: &Path, rep: &mut Report) -> Result<(), Refusal> {
    let need: Vec<&Item> = items.iter().filter(|i| !i.present).collect();
    let unpacked: u64 = need.iter().map(|i| i.pkg.isize).fold(0, u64::saturating_add);
    let download: u64 = need
        .iter()
        .filter(|i| i.file.is_none() && !fs::symlink_metadata(cache.join(&i.pkg.filename)).is_ok_and(|m| m.len() == i.pkg.csize))
        .map(|i| i.pkg.csize)
        .fold(0, u64::saturating_add);
    // The volume `/apps` lives on (PK-0: /data); before the first install `/apps` may not exist yet. Nothing is
    // made here: the store lock (and init's word on /apps, PK-0) comes after the downloads.
    let on = st.apps.ancestors().find(|a| a.is_dir()).unwrap_or(&st.root).to_path_buf();
    let (total, avail) = free_space(&on).kind(Kind::Unreadable)?;
    let limit = cfg.space_max_gb.map(|g| g.saturating_mul(GB)).unwrap_or(total / 2);
    let used = store_bytes(st).kind(Kind::Unreadable)?;
    let how = if cfg.space_max_gb.is_some() { "pkg.space.max_gb" } else { "die Hälfte von /data" };
    rep.line(format!(
        "Platz: entpackt {} neu, Download {}; frei {} von {}; Programme dürfen {} belegen ({how}), belegt {}",
        human(unpacked),
        human(download),
        human(avail),
        human(total),
        human(limit),
        human(used)
    ));
    space_fits(unpacked, download, avail, used, limit, how).kind(Kind::Space)
}

/// The store lock with every item's `.pkgs` entry decided again under it. Entries are made and removed only under
/// this lock, so what was decided before it may have changed meanwhile (another install made an entry this run
/// also loaded, a gc removed one this run meant to reuse). An entry that went and whose package this run has not
/// loaded is loaded now, once, without the lock; if it goes again, the install stops with "bitte erneut versuchen".
fn lock_with_entries(st: &Store, net: &Net, items: &mut [Item], got: &mut HashMap<usize, (Have, String)>, rep: &mut Report) -> Result<crate::store::Lock, Refusal> {
    let mut retried = false;
    loop {
        let lock = st.lock()?;
        let mut lost = Vec::new();
        for (n, it) in items.iter_mut().enumerate() {
            let (folder, present) = folder_for(st, &it.pkg)?;
            if present != it.present {
                event("pkg.install.changed", &[("pkg", &it.pkg.name), ("folder", &folder), ("present", if present { "yes" } else { "no" })]);
            }
            (it.folder, it.present) = (folder, present);
            if !present && !got.contains_key(&n) {
                lost.push(n);
            }
        }
        if lost.is_empty() {
            return Ok(lock);
        }
        let names = lost.iter().map(|&n| items[n].pkg.name.as_str()).collect::<Vec<_>>().join(", ");
        if retried {
            return Err(format!("{names}: während der Installation von einem anderen bitspkg aus /apps/.pkgs entfernt; bitte erneut versuchen").into());
        }
        retried = true;
        drop(lock);
        rep.line(format!("Hinweis: {names} inzwischen aus /apps/.pkgs entfernt (ein anderes bitspkg): wird geladen"));
        got.extend(fetch_verify(net, items, &lost, rep, false)?);
    }
}

/// What the unpack step gives the tree: the parts in order, what was left out, the scriptlets, how many were new.
pub(super) struct ClosureUnpack {
    pub parts: Vec<Part>,
    pub dropped: Dropped,
    pub scripts: Vec<(String, meta::Scriptlet)>,
    pub fresh: usize,
}

/// Every item as a part of the tree: a present `.pkgs` entry read, a loaded package unpacked into a new one.
fn unpack_all(st: &Store, lk: &mut Linker, items: &[Item], got: &HashMap<usize, (Have, String)>) -> Result<ClosureUnpack, Refusal> {
    let mut un = ClosureUnpack { parts: Vec::new(), dropped: Dropped::default(), scripts: Vec::new(), fresh: 0 };
    for (n, it) in items.iter().enumerate() {
        let entry = st.pkgs_entry(&it.pkg.name, &it.folder);
        let (list, key, scr) = if it.present {
            // A package without a scriptlet has no INSTALL; an origin without a key line has no key.
            let s = meta_bytes(&entry, "INSTALL").map(|b| meta::scriptlet(&String::from_utf8_lossy(&b)));
            let key = meta_bytes(&entry, "origin")
                .and_then(|b| String::from_utf8(b).ok())
                .and_then(|t| t.lines().find_map(|l| l.strip_prefix("key ").map(str::to_string)))
                .unwrap_or_default();
            (pkgs::read_list(st, &it.pkg.name, &it.folder)?, key, s)
        } else {
            let (h, key) = got.get(&n).map(|(h, k)| (h, k.clone())).ok_or_else(|| format!("{}: nicht geladen", it.pkg.name))?;
            let u = unpack_one(st, lk, it, h, &key, &entry)?;
            un.fresh += 1;
            un.dropped.merge(&u.dropped);
            (u.list, key, u.scriptlet)
        };
        if it.present {
            policy_check(&list, it, &entry).kind(Kind::Policy)?;
        }
        if let Some(s) = scr {
            un.scripts.push((it.pkg.name.clone(), s));
        }
        let origin = Origin {
            repo: it.repo.clone(),
            name: it.pkg.name.clone(),
            version: it.pkg.version.clone(),
            filename: it.pkg.filename.clone(),
            sha256: it.pkg.sha256.clone(),
            packager: it.pkg.packager.clone(),
            key,
        };
        un.parts.push(Part { pkg: it.pkg.name.clone(), folder: it.folder.clone(), list, origin });
    }
    Ok(un)
}

/// A loaded package into its new `.pkgs` entry: unpacked into a stage, checked, finished, renamed into place.
fn unpack_one(st: &Store, lk: &mut Linker, it: &Item, h: &Have, key: &str, entry: &Path) -> Result<pkgs::Unpacked, Refusal> {
    fsx::mkdir(&st.pkgs().join(&it.pkg.name), 0o755)?;
    let stage = st.pkgs().join(&it.pkg.name).join(format!(".new-{}", it.folder));
    fsx::remove_tree(&stage)?;
    fsx::mkdir(&stage, 0o755)?;
    let u = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pkgs::unpack(lk, &h.file, &stage, it.pkg.isize)))
        .unwrap_or_else(|_| Err("der Entpacker brach ab (ein Fehler in ihm, nicht im Paket)".into()));
    let u = match u {
        Ok(u) => u,
        Err(e) => {
            fsx::drop_tree(&stage, "pkg.unpack.stage_left");
            // A download goes; Georg's own file stays where it is.
            if it.file.is_none() {
                fetchpkg::drop_cached(h);
            }
            return Err(Refusal::new(Kind::Package, format!("{}: {e}", it.pkg.filename)));
        }
    };
    if let Err(e) = same_package(&u.info, &it.pkg).kind(Kind::Package).and_then(|_| policy_check(&u.list, it, &stage).kind(Kind::Policy)) {
        fsx::drop_tree(&stage, "pkg.unpack.stage_left");
        return Err(e);
    }
    let facts = OriginFacts { repo: &it.repo, filename: &it.pkg.filename, sha256: &it.pkg.sha256, key };
    pkgs::finish(&stage, &u, &facts)?;
    step("unpack package");
    fsx::rename(&stage, entry)?;
    event("pkg.unpack.done", &[("pkg", &it.pkg.name), ("version", &it.folder), ("files", &u.list.files.len().to_string())]);
    Ok(u)
}

/// The version's tree; after a failure the store files it added go, and a package folder it left empty.
fn build_tree(st: &Store, lk: &mut Linker, n: &tree::Names, parts: &[Part]) -> Result<tree::Built, Refusal> {
    let prog = n.prog;
    match tree::build(st, lk, n, parts) {
        Ok(b) => Ok(b),
        Err(e) => {
            gc_after_failure(st);
            let empty = st.versions(prog).map(|v| v.is_empty()).unwrap_or_else(|v| {
                fsx::io_event("pkg.install.versions_unreadable", &st.pkg(prog), &v);
                false
            });
            if empty && st.current(prog).is_none() {
                fsx::drop_tree(&st.pkg(prog), "pkg.install.pkg_left");
            }
            Err(e)
        }
    }
}

/// Plan 1.9: downloads go once the program is installed (also those an earlier, cut run left): their names for
/// CacheUse, which removes them (and an empty cache folder, B2) when no other run is using the cache.
fn file_names(items: &[Item]) -> Vec<String> {
    items.iter().filter(|i| i.file.is_none()).map(|i| i.pkg.filename.clone()).collect()
}

/// What the network side needs: download and verify run before the store lock.
struct Net<'a> {
    st: &'a Store,
    cfg: &'a Config,
    fetcher: &'a Fetcher,
    cache: &'a Path,
    /// The mirrors this install avoids (403/404 for several packages), over both download rounds.
    skips: fetchpkg::Skips,
}

/// Downloads `which` of `items` (PARALLEL at a time, mirror fallback) and checks each signature (PK-6b); the
/// %SHA256SUM% is checked as each file comes in. The named cut points only on the run's first round.
fn fetch_verify(net: &Net, items: &[Item], which: &[usize], rep: &mut Report, steps: bool) -> Result<HashMap<usize, (Have, String)>, Refusal> {
    let mirror = refresh::mirror_dir(&net.st.root);
    let mut jobs = Vec::new();
    for &n in which {
        let i = &items[n];
        let src = net.cfg.sources.iter().find(|s| s.name == i.repo).ok_or_else(|| format!("Quelle {} nicht eingestellt", i.repo))?;
        let (servers, problems) = sources::servers(src, &mirror);
        for p in problems {
            rep.line(format!("Hinweis: {}: {p}", src.name));
        }
        jobs.push(Job { repo: i.repo.clone(), pkg: i.pkg.clone(), servers });
    }
    let got = fetchpkg::fetch_all(net.fetcher, net.cache, &jobs, &net.skips);
    let mut haves: Vec<Have> = Vec::new();
    let mut fails = Vec::new();
    for (j, g) in jobs.iter().zip(got) {
        match g {
            Ok(h) => haves.push(h),
            Err(e) => fails.push(format!("{}: {e}", j.pkg.name)),
        }
    }
    let fetched: u64 = haves.iter().map(|h| h.bytes).sum();
    let from: HashSet<&str> = haves.iter().map(|h| h.from.as_str()).filter(|f| !f.is_empty()).collect();
    rep.line(format!(
        "Download: {} Pakete, {} geladen ({} gleichzeitig){}, {} schon im Zwischenspeicher",
        jobs.len(),
        human(fetched),
        fetchpkg::PARALLEL,
        if from.is_empty() { String::new() } else { format!(" von {}", from.into_iter().collect::<Vec<_>>().join(", ")) },
        haves.iter().filter(|h| h.from.is_empty()).count()
    ));
    for h in &haves {
        for f in &h.fallbacks {
            rep.line(format!("Ausweichen: {f}"));
        }
    }
    for l in net.skips.new_lines() {
        rep.line(l);
    }
    if !fails.is_empty() {
        return Err(Refusal::new(Kind::Mirror, format!("Download fehlgeschlagen: {}", fails.join("; "))));
    }
    if steps {
        step("after download");
    }
    let mut out = HashMap::new();
    if !jobs.is_empty() {
        let dir = crate::pgp::default_dir(&net.st.root).kind(Kind::Signature)?;
        let kr = crate::pgp::Keyring::load(&dir).kind(Kind::Signature)?;
        for ((j, h), &n) in jobs.iter().zip(haves).zip(which) {
            match fetchpkg::check_sig(&kr, &j.pkg, &h) {
                Ok(k) => {
                    out.insert(n, (h, k));
                }
                Err(e) => {
                    fetchpkg::drop_cached(&h);
                    return Err(Refusal::new(Kind::Signature, format!("{}: {e}", j.pkg.filename)));
                }
            }
        }
        rep.line(format!("Geprüft: sha256 und Signatur von {} Paketen (Schlüsselbund {})", jobs.len(), dir.display()));
    }
    if steps {
        step("after verify");
    }
    Ok(out)
}

/// The unpacked `.PKGINFO` names the package the database entry promised (the sha256 and the signature tie the
/// file to the database already; this catches a repository whose database and packages disagree).
fn same_package(info: &meta::PkgInfo, pkg: &Pkg) -> Result<(), String> {
    if info.name.is_empty() {
        return Err(format!("{}: kein .PKGINFO im Paket: abgelehnt", pkg.filename));
    }
    if info.name != pkg.name || info.version != pkg.version {
        return Err(format!("{}: das Paket nennt sich {} {}, die Datenbank {} {}: abgelehnt", pkg.filename, info.name, info.version, pkg.name, pkg.version));
    }
    if !pkg.arch.is_empty() && !info.arch.is_empty() && info.arch != pkg.arch {
        return Err(format!("{}: Architektur {} im Paket, {} in der Datenbank: abgelehnt", pkg.filename, info.arch, pkg.arch));
    }
    Ok(())
}

/// Plan 1.5 on the real file list, the proof of what the plan read from the source's file list: a system package
/// refuses the program (the plan kept it, so its list said otherwise, or was not known); the top level must be a
/// program. Only regular files of the list are read (a package's link, e.g. a `.desktop` pointing at a host file,
/// never is).
fn policy_check(l: &List, it: &Item, dir: &Path) -> Result<(), String> {
    let (top, name) = (it.top, it.pkg.name.as_str());
    let paths: Vec<&str> = l.files.iter().map(|f| f.path.as_str()).chain(l.symlinks.iter().map(|s| s.path.as_str())).collect();
    if let Some(why) = policy::system_by_files(paths.iter().copied()) {
        if it.listed {
            event("pkg.policy.disagree", &[("pkg", name), ("repo", &it.repo), ("files", why.word())]);
            return Err(format!("{name}: ein Systempaket ({why}); die Dateiliste der Quelle {} sagte anders: Paket und Dateiliste passen nicht zusammen", it.repo));
        }
        return Err(format!("{name}: ein Systempaket ({why}); seine Dateiliste kannte der Plan nicht (bitspkg refresh holt die Dateilisten)"));
    }
    let regular: HashSet<&str> = l.files.iter().map(|f| f.path.as_str()).collect();
    let read = |p: &str| {
        let p = p.trim_start_matches("./");
        // A file of the package that cannot be read counts as no program file (refused as "kein Programm").
        if regular.contains(p) { fs::read_to_string(dir.join(p)).map_err(|e| fsx::io_event("pkg.policy.unreadable", &dir.join(p), &e)).ok() } else { None }
    };
    if top && !policy::is_program(paths.iter().copied(), read) {
        return Err(format!("{name}: Das ist kein Programm, nur ein Teil davon (kein Programm in usr/bin, kein Starter in usr/share/applications)"));
    }
    Ok(())
}

/// `bitspkg info --scripts NAME`: the `.INSTALL` texts of an installed program's closure (or of a package in
/// `.pkgs`), with what they would do; never run.
pub fn scripts(st: &Store, name: &str) -> Result<Vec<String>, String> {
    let mut entries: Vec<(String, String)> = Vec::new();
    if let Ok(prog) = program_of(name)
        && let Some(v) = st.current(&prog)
    {
        entries = st.manifest(&prog, &v)?.uses.into_iter().map(|u| (u.pkg, u.version)).collect();
    }
    if entries.is_empty() {
        entries = pkgs::entries(st)?.into_iter().filter(|(p, _)| p == name).collect();
    }
    if entries.is_empty() {
        return Err(format!("{name} ist weder installiert noch in /apps/.pkgs"));
    }
    let mut out = Vec::new();
    for (p, v) in entries {
        let f = st.pkgs_entry(&p, &v).join(pkgs::META_DIR).join("INSTALL");
        // No INSTALL file: no scriptlet. One that cannot be read is an event and shows as none, as before.
        let Some(t) = fsx::state_text(&f, meta::META_MAX as usize, "pkg.scripts.unreadable") else { continue };
        let s = meta::scriptlet(&t);
        out.push(format!("== {p} {} ({}): nie ausgeführt", pacman_of(&v).0, f.display()));
        out.push(format!("Funktionen: {}", s.functions.join(", ")));
        for x in &s.patterns {
            out.push(format!("Muster: {x}"));
        }
        out.extend(t.lines().map(|l| format!("| {l}")));
    }
    if out.is_empty() {
        out.push(format!("{name}: kein Paket bringt ein Installationsskript (.INSTALL)"));
    }
    Ok(out)
}

#[cfg(test)]
#[path = "apply_tests.rs"]
mod tests;
