//! `bitspkg refresh` (plan 1.3): every source's database from the first mirror that gives a good one
//! (pacman/lib/libalpm/dload.c:438 curl_retry_next_server: the next server on any failure), checked, parsed,
//! indexed, then renamed into place: `<sync>/<repo>.db.part`, fsync, rename (be_sync.c:139 sync_db_update with
//! dload.c's `.part` files). A mirror's database is refused when it is older than the newest one accepted before
//! for that repository (its largest %BUILDDATE%, and the mirror's `lastupdate` where it has one): a replay or a
//! stale mirror, which pacman would take. With the database come its file lists from the same mirror (pacman's
//! `<repo>.files`, files.rs), checked as pacman checks them and required as the database is: the plan reads from
//! them which packages are system packages before anything is downloaded. Nothing outside `<sync>` is written (B2).

use super::dbsig::DbVerifier;
use super::download::{Fetcher, Got};
use super::files;
use super::index;
use super::sources::{self, Config, Level, Sig, Source};
use super::syncdb::{self, DB_MAX};
use crate::fsx;
use crate::kind::{Kind, KindOf, Refusal};
use crate::toml::{self, Value};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const SIG_MAX: u64 = 64 << 10;
/// A database older than this is "veraltet" on the page (plan 1.3).
pub const STALE_DAYS: i64 = 14;
const LOCK_WAIT: Duration = Duration::from_secs(60);
/// How far the newest %BUILDDATE% may fall below the last accepted one when the mirror synced later (a dropped
/// or reverted newest package); a larger fall, or one without a later `lastupdate`, is refused as a replay.
pub const NEWEST_DROP_MAX: i64 = 3 * 86400;

pub fn sync_dir(root: &Path) -> PathBuf {
    root.join("data/bitspkg/sync")
}

/// The mirror lists (`include:`): those bitspkg installed from `cachyos-mirrorlist` and `pacman-mirrorlist`
/// (PK-6e, ownpart.rs: the folder is always complete), else the image's copy.
pub fn mirror_dir(root: &Path) -> PathBuf {
    let updated = root.join(MIRROR_DATA);
    if updated.is_dir() { updated } else { root.join("etc/pacman.d") }
}

/// Where PK-6e keeps the mirror lists of the installed mirror list packages.
pub const MIRROR_DATA: &str = "data/bitspkg/mirrorlist";

pub fn event(name: &str, kv: &[(&str, &str)]) {
    crate::progress::event(name, kv);
    eprintln!("{}", event_line("bitspkg", name, kv));
}

/// The package tools' event line `<prog>: event=<name> k=v ...` (bitspkg, bitspkgd, bitsrun): a value that is empty
/// or holds a space, `"` or `=` is quoted, its `"` turned into `'`.
pub fn event_line(prog: &str, name: &str, kv: &[(&str, &str)]) -> String {
    let mut l = format!("{prog}: event={name}");
    for (k, v) in kv {
        if v.is_empty() || v.contains([' ', '"', '=']) {
            l.push_str(&format!(" {k}=\"{}\"", v.replace('"', "'")));
        } else {
            l.push_str(&format!(" {k}={v}"));
        }
    }
    l
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Fresh {
    pub builddate: i64,
    pub lastupdate: i64,
    pub mirror: String,
    pub accepted: i64,
    /// The database this freshness belongs to; another hash beside `<repo>.db` means a cut refresh.
    pub db_sha256: String,
    /// Who signed it (the verifier's answer), empty for an unsigned database.
    pub signer: String,
    /// The `.files` accepted with that database (files.rs): its lists are fetched again only when another hash
    /// stands here or the `.fidx` belongs to another one.
    pub files_sha256: String,
}

pub fn fresh_path(sync: &Path, repo: &str) -> PathBuf {
    sync.join(format!("{repo}.fresh"))
}

pub fn read_fresh(sync: &Path, repo: &str) -> Fresh {
    let Ok(t) = fs::read_to_string(fresh_path(sync, repo)) else { return Fresh::default() };
    let Ok(d) = toml::parse(&t) else { return Fresh::default() };
    let int = |k: &str| if let Some(Value::Int(n)) = d.root.get(k) { *n } else { 0 };
    let text = |k: &str| if let Some(Value::Str(s)) = d.root.get(k) { s.clone() } else { String::new() };
    Fresh {
        builddate: int("builddate"),
        lastupdate: int("lastupdate"),
        mirror: text("mirror"),
        accepted: int("accepted"),
        db_sha256: text("db_sha256"),
        signer: text("signer"),
        files_sha256: text("files_sha256"),
    }
}

fn write_fresh(sync: &Path, repo: &str, f: &Fresh) -> Result<(), String> {
    let t = format!(
        "# bitspkg: the newest database accepted for {repo} (freshness, plan 1.3)\nbuilddate = {}\nlastupdate = {}\nmirror = {}\naccepted = {}\ndb_sha256 = {}\nsigner = {}\nfiles_sha256 = {}\n",
        f.builddate,
        f.lastupdate,
        toml::quote(&f.mirror),
        f.accepted,
        toml::quote(&f.db_sha256),
        toml::quote(&f.signer),
        toml::quote(&f.files_sha256)
    );
    fsx::write_atomic(&fresh_path(sync, repo), t.as_bytes(), 0o644)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Updated { pkgs: usize, newest: i64, mirror: String },
    Unchanged { pkgs: usize, newest: i64, mirror: String },
    /// Not taken, with the reasons per mirror (the kind of the last one); the database from before (if any)
    /// stays.
    Refused(Refusal),
}

#[derive(Debug, Clone)]
pub struct RepoReport {
    pub repo: String,
    pub outcome: Outcome,
    /// Every refusal and choice on the way (mirror fallbacks, missing lists, warnings of the database).
    pub notes: Vec<String>,
}

pub struct Refresh<'a> {
    pub root: PathBuf,
    pub fetcher: &'a Fetcher,
    pub verifier: &'a dyn DbVerifier,
    pub now: i64,
}

/// One mirror of a source being tried: the sync folder, the source, the mirror's URL, what was accepted last and
/// the index of the database in place.
#[derive(Clone, Copy)]
struct Mirror<'a> {
    sync: &'a Path,
    src: &'a Source,
    url: &'a str,
    known: &'a Fresh,
    cur: Option<&'a index::Index>,
}

/// The sources' lock: held while its open file lives.
struct SyncLock {
    _held: File,
}

fn lock(sync: &Path) -> Result<SyncLock, String> {
    let p = sync.join(".lock");
    let f = File::options().create(true).truncate(false).write(true).open(&p).map_err(|e| fsx::err(&p, e))?;
    let start = Instant::now();
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(SyncLock { _held: f }),
            Err(fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_WAIT => std::thread::sleep(Duration::from_millis(100)),
            Err(fs::TryLockError::WouldBlock) => return Err("ein anderes bitspkg aktualisiert die Quellen gerade".into()),
            Err(fs::TryLockError::Error(e)) => return Err(fsx::err(&p, e)),
        }
    }
}

/// Makes `data/bitspkg/sync` (root 0755, each new name synced) and removes what a cut left (`*.part`, old
/// download folders).
pub fn ensure_sync(root: &Path) -> Result<PathBuf, String> {
    let sync = sync_dir(root);
    if !root.is_dir() {
        fs::create_dir_all(root).map_err(|e| fsx::err(root, e))?;
    }
    let mut p = root.to_path_buf();
    for part in ["data", "bitspkg", "sync"] {
        p = p.join(part);
        fsx::mkdir(&p, 0o755)?;
    }
    Ok(sync)
}

fn sweep(sync: &Path) {
    let rd = match fs::read_dir(sync) {
        Ok(rd) => rd,
        Err(e) => return fsx::io_event("pkg.refresh.sweep_failed", sync, &e),
    };
    for e in fsx::entries(rd, sync, "pkg.refresh.sweep_failed") {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.ends_with(".part") || n.ends_with(".new") || n.starts_with("download-") {
            fsx::drop_tree(&e.path(), "pkg.refresh.left");
        }
    }
}

/// `https://m/archlinux/$repo/os/$arch` → `https://m/archlinux/lastupdate`: the mirror root is what precedes
/// `$repo`. Only when the server template has `$repo` and is a URL (an include's entries are handled one by one).
fn lastupdate_url(template: &str, repo: &str) -> Option<String> {
    let i = template.find("$repo")?;
    let base = sources::fill(&template[..i], repo);
    let base = base.trim_end_matches('/');
    base.contains("://").then(|| format!("{base}/lastupdate"))
}

/// The server templates of `src` as (filled URL, lastupdate URL) pairs.
fn mirrors(src: &Source, mirror_dir: &Path) -> (Vec<(String, Option<String>)>, Vec<String>) {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    let mut problems = Vec::new();
    for s in &src.servers {
        let one = Source { servers: vec![s.clone()], ..src.clone() };
        let (urls, p) = sources::servers(&one, mirror_dir);
        problems.extend(p);
        let templates: Vec<String> = match s.strip_prefix("include:") {
            // An include that cannot be read is named in `problems` by sources::servers above; here it only
            // means no lastupdate address for its mirrors.
            Some(f) => fs::read_to_string(mirror_dir.join(f)).map(|t| sources::mirrorlist(&t)).unwrap_or_default(),
            None => vec![s.clone()],
        };
        for u in urls {
            let lu = templates.iter().find(|t| sources::fill(t, &src.name) == u).and_then(|t| lastupdate_url(t, &src.name));
            if !out.iter().any(|(x, _)| *x == u) {
                out.push((u, lu));
            }
        }
    }
    (out, problems)
}

impl Refresh<'_> {
    pub fn run(&self, cfg: &Config) -> Result<Vec<RepoReport>, String> {
        let sync = ensure_sync(&self.root)?;
        let _l = lock(&sync)?;
        sweep(&sync);
        let mut out = Vec::new();
        for src in &cfg.sources {
            event("pkg.refresh.start", &[("repo", &src.name)]);
            let r = self.repo(&sync, src);
            match &r.outcome {
                Outcome::Updated { pkgs, newest, mirror } => {
                    event("pkg.refresh.done", &[("repo", &src.name), ("pkgs", &pkgs.to_string()), ("newest", &newest.to_string()), ("mirror", mirror)])
                }
                Outcome::Unchanged { mirror, .. } => event("pkg.refresh.unchanged", &[("repo", &src.name), ("mirror", mirror)]),
                Outcome::Refused(why) => event("pkg.refresh.failed", &[("repo", &src.name), ("kind", why.kind.word()), ("reason", &why.text)]),
            }
            out.push(r);
        }
        // The page's "last refresh" text; the refresh itself is done, a text that cannot be written is said.
        let last = sync.join("last-refresh.txt");
        if let Err(e) = fsx::write_atomic(&last, render(&out, self.now).as_bytes(), 0o644) {
            fsx::io_event("pkg.refresh.text_failed", &last, &e);
        }
        Ok(out)
    }

    fn repo(&self, sync: &Path, src: &Source) -> RepoReport {
        let mut notes = Vec::new();
        let refused = |why: Refusal, notes: Vec<String>| RepoReport { repo: src.name.clone(), outcome: Outcome::Refused(why), notes };
        let level = Level::of_repo(&src.name);
        if !sources::cpu_can(level) {
            event("pkg.cpu.refused", &[("repo", &src.name), ("level", level.name())]);
            return refused(Refusal::new(Kind::Policy, format!("{} ist für {} gebaut; dieser Prozessor kann diese Programme nicht ausführen", src.name, level.name())), notes);
        }
        let (list, problems) = mirrors(src, &mirror_dir(&self.root));
        for p in problems {
            event("pkg.mirror.list", &[("repo", &src.name), ("problem", &p)]);
            notes.push(p);
        }
        if list.is_empty() {
            return refused(Refusal::new(Kind::Policy, "keine Server eingetragen oder keine Spiegelliste da"), notes);
        }
        let wd = match self.fetcher.workdir(sync) {
            Ok(w) => w,
            Err(e) => return refused(e.into(), notes),
        };
        let mut known = read_fresh(sync, &src.name);
        // No database yet, or one that cannot be loaded: the refresh fetches one as a first one (the page names
        // the second case, pkg.op.sync_unreadable).
        let cur = load(sync, &src.name).ok();
        if let Some(i) = &cur {
            known.builddate = known.builddate.max(i.newest);
        }
        let mut reasons = Vec::new();
        for (url, lu) in &list {
            let m = Mirror { sync, src, url, known: &known, cur: cur.as_ref() };
            match self.try_mirror(&m, &wd, lu.as_deref(), &mut notes) {
                Ok(o) => return RepoReport { repo: src.name.clone(), outcome: o, notes },
                Err(why) => {
                    event("pkg.mirror.next", &[("repo", &src.name), ("mirror", url), ("kind", why.kind.word()), ("reason", &why.text)]);
                    notes.push(format!("{url}: {why}"));
                    reasons.push(why);
                }
            }
        }
        // `list` is not empty (checked above), so every mirror left a reason.
        let last = reasons.pop().unwrap_or_else(|| Refusal::new(Kind::Mirror, "kein Spiegel versucht"));
        let why = if list.len() == 1 { last } else { Refusal::new(last.kind, format!("kein Spiegel gab eine gute Datenbank ({} versucht; zuletzt: {last})", list.len())) };
        refused(why, notes)
    }

    fn try_mirror(&self, m: &Mirror, wd: &super::download::WorkDir, lu: Option<&str>, notes: &mut Vec<String>) -> Result<Outcome, Refusal> {
        let Mirror { sync, src, url, .. } = *m;
        let base = url.trim_end_matches('/');
        let dbname = format!("{}.db", src.name);
        // Every download first (database, .sig, lastupdate, then the file lists): no fetch runs once a file was
        // checked, so the download user never touches what root verified (pacman 7's DownloadUser model,
        // dload.c:917).
        let db = match self.fetcher.get(wd, &format!("{base}/{dbname}"), &dbname, DB_MAX) {
            Got::File(t) => t,
            Got::Missing(m) => return Err(Refusal::new(Kind::Mirror, format!("Datenbank fehlt ({m})"))),
            Got::Failed(m) => return Err(Refusal::new(Kind::Mirror, format!("Download: {m}"))),
        };
        let sig = match self.fetcher.get(wd, &format!("{base}/{dbname}.sig"), &format!("{dbname}.sig"), SIG_MAX) {
            Got::File(t) => Some(t.read_all().kind(Kind::Signature)?),
            Got::Missing(m) if src.sig_db == Sig::Required => return Err(Refusal::new(Kind::Signature, format!("Signatur der Datenbank fehlt ({m}), sie ist Pflicht"))),
            Got::Missing(_) => None,
            Got::Failed(m) => return Err(Refusal::new(Kind::Mirror, format!("Signatur: {m}"))),
        };
        let lastupdate: Option<i64> = lu.and_then(|lu| match self.fetcher.get(wd, lu, "lastupdate", 64) {
            Got::File(t) => match t.read_all() {
                Ok(b) => String::from_utf8_lossy(&b).trim().parse().ok(),
                // Only the mirror's age is unknown then, as when it has no such file.
                Err(e) => {
                    event("pkg.mirror.lastupdate_unreadable", &[("mirror", url), ("reason", &e)]);
                    None
                }
            },
            _ => None,
        });
        // Out of the download user's folder into a copy root made in root's own folder, through the descriptor root
        // opened: a process of the download user that is still alive (or holds the file open) cannot change what is
        // checked below.
        let part = sync.join(format!("{dbname}.part"));
        fsx::drop_file(&part, "pkg.refresh.left");
        let (sha, _) = db.copy_to(&part, 0o644)?;
        // The file lists from the same mirror, unless this very database's lists are in place already.
        let files = if lists_in_place(m, &sha) {
            None
        } else {
            match self.fetch_files(m, wd, base) {
                Ok(f) => Some(f),
                Err(e) => {
                    fsx::drop_file(&part, "pkg.refresh.left");
                    return Err(e);
                }
            }
        };
        let r = self.check_and_install(m, &part, &sha, sig.as_deref(), lastupdate, files.as_ref(), notes);
        fsx::drop_file(&part, "pkg.refresh.left");
        if let Some(f) = &files {
            fsx::drop_file(&f.part, "pkg.refresh.left");
        }
        r
    }

    /// `<repo>.files` and its `.sig` (pacman's own signature of the file lists, under the database's SigLevel),
    /// downloaded and copied into root's `<repo>.files.part` like the database.
    fn fetch_files(&self, m: &Mirror, wd: &super::download::WorkDir, base: &str) -> Result<FilesDl, Refusal> {
        let src = m.src;
        let name = format!("{}.files", src.name);
        let got = match self.fetcher.sized(files::FILES_MAX).get(wd, &format!("{base}/{name}"), &name, files::FILES_MAX) {
            Got::File(t) => t,
            Got::Missing(m) => return Err(Refusal::new(Kind::Mirror, format!("Dateilisten fehlen ({m})"))),
            Got::Failed(m) => return Err(Refusal::new(Kind::Mirror, format!("Dateilisten: {m}"))),
        };
        let sig = match self.fetcher.get(wd, &format!("{base}/{name}.sig"), &format!("{name}.sig"), SIG_MAX) {
            Got::File(t) => Some(t.read_all().kind(Kind::Signature)?),
            Got::Missing(m) if src.sig_db == Sig::Required => return Err(Refusal::new(Kind::Signature, format!("Signatur der Dateilisten fehlt ({m}), sie ist Pflicht"))),
            Got::Missing(_) => None,
            Got::Failed(m) => return Err(Refusal::new(Kind::Mirror, format!("Signatur der Dateilisten: {m}"))),
        };
        let part = m.sync.join(format!("{name}.part"));
        fsx::drop_file(&part, "pkg.refresh.left");
        let (sha, bytes) = got.copy_to(&part, 0o644)?;
        Ok(FilesDl { part, sha, bytes, sig })
    }

    /// The downloaded database checked (its signature, its age against what was accepted before) and put into
    /// place.
    fn check_and_install(&self, m: &Mirror, part: &Path, sha: &str, sig: Option<&[u8]>, lastupdate: Option<i64>, files: Option<&FilesDl>, notes: &mut Vec<String>) -> Result<Outcome, Refusal> {
        let Mirror { src, url, known, cur, .. } = *m;
        let signer = self.signer_of(m, part, sig, notes).kind(Kind::Signature)?;
        if let Some(f) = files {
            self.files_signed(m, f, notes).kind(Kind::Signature)?;
        }
        if let Some(n) = lastupdate
            && n < known.lastupdate
        {
            event("pkg.db.older", &[("repo", &src.name), ("mirror", url), ("lastupdate", &n.to_string()), ("known", &known.lastupdate.to_string())]);
            return Err(Refusal::new(Kind::Mirror, format!("Spiegel ist älter als der zuletzt benutzte (lastupdate {n} < {})", known.lastupdate)));
        }
        let (pkgs, newest, parsed) = parse_or_reuse(m, part, sha, lastupdate, notes)?;
        let lists = match (files, parsed.as_ref().map(|d| &d.pkgs).or(cur.map(|i| &i.pkgs))) {
            (Some(f), Some(by_name)) => Some((f, read_lists(m, f, by_name, sha, pkgs, notes)?)),
            _ => None,
        };
        let fresh = Fresh {
            builddate: newest.max(known.builddate),
            lastupdate: lastupdate.unwrap_or(0).max(known.lastupdate),
            mirror: url.to_string(),
            accepted: self.now,
            db_sha256: sha.to_string(),
            signer,
            files_sha256: files.map_or_else(|| known.files_sha256.clone(), |f| f.sha.clone()),
        };
        place_database(m, part, sha, sig, parsed.as_ref(), notes)?;
        if let Some((f, l)) = &lists {
            place_files(m, f, l, notes);
        }
        if let Err(e) = write_fresh(m.sync, &src.name, &fresh) {
            incomplete(&src.name, "Frische", &e, notes);
        }
        Ok(match parsed {
            Some(_) => Outcome::Updated { pkgs, newest, mirror: url.to_string() },
            None => Outcome::Unchanged { pkgs, newest, mirror: url.to_string() },
        })
    }

    /// Who signed the database (empty without a signature, where that is allowed).
    fn signer_of(&self, m: &Mirror, part: &Path, sig: Option<&[u8]>, notes: &mut Vec<String>) -> Result<String, String> {
        let Mirror { src, url, known, .. } = *m;
        match sig {
            Some(s) => match self.verifier.verify(&src.keyring, part, s) {
                Ok(who) => {
                    notes.push(format!("{url}: Signatur gut ({who})"));
                    Ok(who)
                }
                Err(why) => {
                    event("pkg.db.bad", &[("repo", &src.name), ("mirror", url), ("reason", &why)]);
                    Err(format!("Signatur der Datenbank abgelehnt: {why}"))
                }
            },
            // Stricter than pacman (DatabaseOptional takes it): once a signed database was accepted for this
            // repository, a mirror that strips the .sig could replay an older, once valid one. `reset` forgets it.
            None if !known.signer.is_empty() => {
                event("pkg.db.unsigned_after_signed", &[("repo", &src.name), ("mirror", url), ("signer", &known.signer)]);
                Err(format!("Datenbank ohne Signatur, die zuletzt angenommene war signiert ({}): abgelehnt", known.signer))
            }
            None => {
                notes.push(format!("{url}: Datenbank ohne Signatur (für {} erlaubt)", src.name));
                Ok(String::new())
            }
        }
    }

    /// The file lists' own signature, as pacman checks `<repo>.files.sig` (a missing one where it is Pflicht
    /// was refused at the download).
    fn files_signed(&self, m: &Mirror, f: &FilesDl, notes: &mut Vec<String>) -> Result<(), String> {
        let Mirror { src, url, .. } = *m;
        let Some(s) = &f.sig else { return Ok(()) };
        match self.verifier.verify(&src.keyring, &f.part, s) {
            Ok(who) => {
                notes.push(format!("{url}: Signatur der Dateilisten gut ({who})"));
                Ok(())
            }
            Err(why) => {
                event("pkg.files.bad", &[("repo", &src.name), ("mirror", url), ("reason", &why)]);
                Err(format!("Signatur der Dateilisten abgelehnt: {why}"))
            }
        }
    }
}

/// A `.sig` beside its file: written, or an old one removed when this file came without one.
fn put_sig(dst: &Path, sig: Option<&[u8]>) -> Result<(), String> {
    match sig {
        Some(s) => fsx::write_atomic(dst, s, 0o644),
        None if fs::symlink_metadata(dst).is_ok() => fs::remove_file(dst).map_err(|e| fsx::err(dst, e)),
        None => Ok(()),
    }
}

/// A step after the database's rename that failed: a note, not a refusal (the next refresh or load repairs it).
fn incomplete(repo: &str, what: &str, e: &str, notes: &mut Vec<String>) {
    event("pkg.refresh.incomplete", &[("repo", repo), ("step", what), ("reason", e)]);
    notes.push(format!("{what}: {e} (die nächste Aktualisierung holt es nach)"));
}

/// A downloaded `.files` in root's copy.
struct FilesDl {
    part: PathBuf,
    sha: String,
    bytes: u64,
    sig: Option<Vec<u8>>,
}

/// This database's file lists were accepted before and their `.fidx` is the one loaded: nothing to fetch.
fn lists_in_place(m: &Mirror, sha: &str) -> bool {
    let k = m.known;
    k.db_sha256 == sha && !k.files_sha256.is_empty() && m.cur.is_some_and(|i| i.db_sha256 == sha && i.files.as_ref().is_ok_and(|f| f.files_sha256 == k.files_sha256))
}

/// The downloaded `.files` read against the database's packages; a list that cannot be read refuses this mirror.
fn read_lists(m: &Mirror, f: &FilesDl, by_name: &std::collections::BTreeMap<String, syncdb::Pkg>, sha: &str, pkgs: usize, notes: &mut Vec<String>) -> Result<files::FileLists, Refusal> {
    let Mirror { src, url, .. } = *m;
    let r = File::open(&f.part).map_err(|e| fsx::err(&f.part, e)).and_then(|h| files::read(h, &src.name, by_name, sha, &f.sha));
    let (lists, warnings) = match r {
        Ok(x) => x,
        Err(e) => {
            event("pkg.files.bad", &[("repo", &src.name), ("mirror", url), ("reason", &e)]);
            return Err(Refusal::new(Kind::Package, e));
        }
    };
    notes.push(format!("{url}: Dateilisten für {} von {pkgs} Paketen ({})", lists.count(), crate::space::human(f.bytes)));
    notes.extend(warnings.into_iter().map(|w| format!("{url}: {w}")));
    Ok(lists)
}

/// The file lists into place after the database (`.files.part` → `.files`, its `.sig`, the `.fidx`); as for the
/// database's own files, a failure here is a note: the next load rebuilds the `.fidx`, the next refresh fetches
/// what is missing.
fn place_files(m: &Mirror, f: &FilesDl, lists: &files::FileLists, notes: &mut Vec<String>) {
    let Mirror { sync, src, .. } = *m;
    let name = format!("{}.files", src.name);
    let steps = [
        ("Dateilisten", fsx::rename(&f.part, &sync.join(&name))),
        ("Signatur der Dateilisten", put_sig(&sync.join(format!("{name}.sig")), f.sig.as_deref())),
        ("Dateilisten-Index", fsx::write_atomic(&files::fidx_path(sync, &src.name), files::render(lists).as_bytes(), 0o644)),
    ];
    for (what, r) in steps {
        if let Err(e) = r {
            incomplete(&src.name, what, &e, notes);
        }
    }
}

/// (packages, newest build date, the parsed database): the database accepted before is taken as it is (no replay
/// question, nothing to parse again); a new one is parsed and must not be older than the one accepted before.
fn parse_or_reuse(m: &Mirror, part: &Path, sha: &str, lastupdate: Option<i64>, notes: &mut Vec<String>) -> Result<(usize, i64, Option<syncdb::Db>), Refusal> {
    let Mirror { src, url, known, cur, .. } = *m;
    if let Some(i) = cur.filter(|i| i.db_sha256 == sha) {
        return Ok((i.pkgs.len(), i.newest, None));
    }
    let parsed = match File::open(part).map_err(|e| fsx::err(part, e)).and_then(|f| syncdb::parse(f, &src.name)) {
        Ok(p) => p,
        Err(e) => {
            event("pkg.db.bad", &[("repo", &src.name), ("mirror", url), ("reason", &e)]);
            return Err(Refusal::new(Kind::Package, e));
        }
    };
    for w in parsed.warnings.iter().take(20) {
        notes.push(format!("{url}: {w}"));
    }
    let newest = parsed.newest();
    if newest < known.builddate {
        // A mirror that synced later than the last one used may have dropped the newest package (a
        // revert): taken when the drop is small. Otherwise a replay or a stale mirror: refused.
        let later = lastupdate.is_some_and(|n| n > known.lastupdate);
        let drop = known.builddate - newest;
        if later && drop <= NEWEST_DROP_MAX {
            event("pkg.db.newest_dropped", &[("repo", &src.name), ("mirror", url), ("newest", &newest.to_string()), ("known", &known.builddate.to_string())]);
            notes.push(format!("{url}: das neueste Paket von vorher fehlt (Spiegel jünger, {} Stunden Abstand): angenommen", drop / 3600));
        } else {
            event("pkg.db.older", &[("repo", &src.name), ("mirror", url), ("newest", &newest.to_string()), ("known", &known.builddate.to_string())]);
            return Err(Refusal::new(
                Kind::Mirror,
                format!("Datenbank älter als die zuletzt angenommene (neuestes Paket {newest} < {}): abgelehnt (bitspkg refresh --reset {} setzt die Quelle zurück)", known.builddate, src.name),
            ));
        }
    }
    Ok((parsed.pkgs.len(), newest, Some(parsed)))
}

/// Into place: the database (`<repo>.db.part` → `<repo>.db`), then its .sig and the index; the caller then places
/// the file lists and last the freshness naming the database's hash (a cut between them shows as a `.fresh` for
/// another database: refresh again). Once the
/// database is in place nothing below is a refusal: the mirror loop must not go on against a database it already
/// replaced; a failure is a note, and the next load rebuilds the index.
fn place_database(m: &Mirror, part: &Path, sha: &str, sig: Option<&[u8]>, parsed: Option<&syncdb::Db>, notes: &mut Vec<String>) -> Result<(), String> {
    let Mirror { sync, src, .. } = *m;
    let dbname = format!("{}.db", src.name);
    if parsed.is_some() {
        fsx::rename(part, &sync.join(&dbname))?;
    }
    let repo = src.name.as_str();
    if let Err(e) = put_sig(&sync.join(format!("{dbname}.sig")), sig) {
        incomplete(repo, "Signatur", &e, notes);
    }
    if let Some(p) = parsed
        && let Err(e) = index::write(&sync.join(format!("{}.idx", src.name)), p, sha)
    {
        event("pkg.idx.unsaved", &[("repo", &src.name), ("reason", &e)]);
        notes.push(format!("Index: {e} (wird beim nächsten Lesen neu gebaut)"));
    }
    Ok(())
}

/// `bitspkg refresh --reset REPO` ("Quelle zurücksetzen"): forgets REPO's database, signature, index, file lists
/// and freshness, so the next refresh takes any good database again (after a mirror legitimately went back).
pub fn reset(root: &Path, repo: &str) -> Result<(), String> {
    sources::check_repo_name(repo)?;
    let sync = ensure_sync(root)?;
    let _l = lock(&sync)?;
    for ext in ["db", "db.sig", "idx", "fresh", "files", "files.sig", "fidx"] {
        let p = sync.join(format!("{repo}.{ext}"));
        if fs::symlink_metadata(&p).is_ok() {
            fs::remove_file(&p).map_err(|e| fsx::err(&p, e))?;
        }
    }
    fsx::sync_dir(&sync)?;
    event("pkg.source.reset", &[("repo", repo)]);
    Ok(())
}

/// The index of `repo`, rebuilt from its database when missing or made for another database (a cut, or a
/// database changed by hand); when the sync folder is not ours to write (a user's search), the rebuilt index is
/// used without being saved.
pub fn load(sync: &Path, repo: &str) -> Result<index::Index, String> {
    load_bare(sync, repo).map(|i| with_lists(sync, repo, i))
}

/// `load` without the source's file lists (what only needs the package names and versions).
pub fn load_bare(sync: &Path, repo: &str) -> Result<index::Index, String> {
    let dbp = sync.join(format!("{repo}.db"));
    if !dbp.is_file() {
        return Err(format!("{repo}: noch nicht geladen (bitspkg refresh)"));
    }
    let (sha, _) = fsx::hash_file(&dbp)?;
    let ip = sync.join(format!("{repo}.idx"));
    if let Ok(t) = fs::read_to_string(&ip)
        && let Ok(i) = index::parse(&t)
        && i.db_sha256 == sha
    {
        return Ok(i);
    }
    event("pkg.idx.rebuilt", &[("repo", repo)]);
    let db = syncdb::parse(File::open(&dbp).map_err(|e| fsx::err(&dbp, e))?, repo)?;
    let text = index::render(&db, &sha);
    if let Err(e) = fsx::write_atomic(&ip, text.as_bytes(), 0o644) {
        event("pkg.idx.unsaved", &[("repo", repo), ("reason", &e)]);
    }
    index::parse(&text)
}

/// The index with its source's file lists (or why there are none: the plan names it).
fn with_lists(sync: &Path, repo: &str, mut i: index::Index) -> index::Index {
    i.files = files::load(sync, repo, &i);
    i
}

pub fn age_days(newest: i64, now: i64) -> i64 {
    (now - newest).max(0) / 86400
}

pub fn render(rs: &[RepoReport], now: i64) -> String {
    let mut o = String::new();
    for r in rs {
        match &r.outcome {
            Outcome::Updated { pkgs, newest, mirror } | Outcome::Unchanged { pkgs, newest, mirror } => {
                let how = if matches!(r.outcome, Outcome::Updated { .. }) { "aktualisiert" } else { "unverändert" };
                let days = age_days(*newest, now);
                let stale = if days > STALE_DAYS { format!(", veraltet ({days} Tage)") } else { String::new() };
                o.push_str(&format!("{}: {how}, {pkgs} Pakete, von {mirror}{stale}\n", r.repo));
            }
            Outcome::Refused(why) => o.push_str(&format!("{}: abgelehnt: {why}\n", r.repo)),
        }
        for n in &r.notes {
            o.push_str(&format!("  {n}\n"));
        }
    }
    o
}
