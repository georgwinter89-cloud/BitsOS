//! The sources' file lists (PACKAGES.md 6.5, 6.7 step 1): pacman's `<repo>.files`, the tar repo-add writes
//! beside `<repo>.db` with a `desc` and a `files` (`%FILES%`, one path per line, folders ending in `/`) per
//! package (pacman/scripts/repo-add.sh.in, lib/libalpm/be_sync.c:599 sync_db_read; fetched as `<repo>.files` with
//! its own `<repo>.files.sig` under the database SigLevel, be_sync.c:191). The resolver needs one fact per
//! package before anything is downloaded: whether `policy::system_by_files` calls it a system package. So the
//! refresh reads the `.files` once, streaming (only one package's list is in memory at a time: unpacked, a big
//! source's lists are hundreds of MB), and keeps that fact per package in `<repo>.fidx`, bound to the database it
//! was matched against. An entry counts only when its name, version and `%SHA256SUM%` equal the database's
//! package: a `.files` of another sync of the mirror never speaks for a package it does not describe.

use super::index::Index;
use super::refresh::event;
use super::resolve::policy::{self, System};
use super::syncdb::{self, FIELD_MAX, Pkg};
use super::tar::{self, Kind, Tar};
use super::unpack;
use crate::fsx;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

/// pacman's hard upper limit for a downloaded database, `.files` included (be_sync.c:211).
pub const FILES_MAX: u64 = 128 << 20;
// 2: the verdict `empty` (an older index calls those packages `normal`, so it is rebuilt from the `.files`).
const MAGIC: &str = "bitspkg-fidx 2";

/// What a source's file list says about one package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listed {
    /// No file list for exactly this package (the source has none loaded, or not this build): the check after
    /// the download decides, as before the file lists.
    Unknown,
    Normal,
    /// No files at all (an empty meta package): below the top level it stays out when only left-out packages
    /// satisfy what it needs (left_out.rs).
    Empty,
    System(System),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileLists {
    /// The database the lists were matched against (the index's `db_sha256`).
    pub db_sha256: String,
    pub files_sha256: String,
    by_name: HashMap<String, (String, Listed)>,
}

/// What a package's paths make it: a system package, an empty one, or a normal one.
fn verdict(paths: &[&str]) -> Listed {
    match policy::system_by_files(paths.iter().copied()) {
        Some(sys) => Listed::System(sys),
        None if policy::no_files(paths.iter().copied()) => Listed::Empty,
        None => Listed::Normal,
    }
}

impl FileLists {
    /// The list of one package whose files are known already (PK-F: a package file, read before the plan), judged
    /// as a source's list is.
    pub fn one(p: &Pkg, paths: &[&str]) -> FileLists {
        let by_name = HashMap::from([(p.name.clone(), (p.version.clone(), verdict(paths)))]);
        FileLists { db_sha256: p.sha256.clone(), files_sha256: p.sha256.clone(), by_name }
    }
    pub fn of(&self, p: &Pkg) -> Listed {
        match self.by_name.get(&p.name) {
            Some((v, s)) if *v == p.version => *s,
            _ => Listed::Unknown,
        }
    }
    /// How many of the database's packages have a list.
    pub fn count(&self) -> usize {
        self.by_name.len()
    }
}

#[derive(Default)]
struct Seen {
    sha256: Option<String>,
    listed: Option<Listed>,
}

/// Reads a `.files` (any compression) against the database's packages `pkgs` (by name). Returns the lists and
/// the warnings (entries that match no package of the database).
pub fn read(r: impl Read + 'static, repo: &str, pkgs: &BTreeMap<String, Pkg>, db_sha256: &str, files_sha256: &str) -> Result<(FileLists, Vec<String>), String> {
    // As syncdb::parse: a decoder panic on a stranger's bytes ends as a refusal, never as a crash.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || read_inner(r, repo, pkgs))) {
        Ok(Ok((by_name, warnings))) => Ok((FileLists { db_sha256: db_sha256.to_string(), files_sha256: files_sha256.to_string(), by_name }, warnings)),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(format!("Dateilisten {repo}: der Entpacker brach ab (beschädigte Daten)")),
    }
}

type ByName = HashMap<String, (String, Listed)>;

/// What a `.files` may hold, from the database it is read against (audit B3; the file list has no size of its
/// own, and pacman bounds only its download, be_sync.c:211): the database's package folders and at most as many of
/// another sync of the mirror (versions changed meanwhile), each a folder entry, `desc` and `files`, each entry at
/// most `syncdb::ENTRY_MAX` with its tar headers (a pax header and a GNU long name of at most `tar::META_MAX`, the
/// header blocks and padding).
fn bounds(pkgs: usize) -> (usize, u64) {
    let entries = pkgs.saturating_mul(2).saturating_mul(3);
    (entries, (entries as u64).saturating_mul(syncdb::ENTRY_MAX + 2 * tar::META_MAX + 3 * 512))
}

fn read_inner(r: impl Read + 'static, repo: &str, pkgs: &BTreeMap<String, Pkg>) -> Result<(ByName, Vec<String>), String> {
    let fail = |e: String| format!("Dateilisten {repo}: {e}");
    let (entries_max, bytes_max) = bounds(pkgs.len());
    let mut tar = Tar::new(unpack::open(r, bytes_max, &format!("Dateilisten {repo}")).map_err(|e| fail(e.to_string()))?);
    let mut seen: HashMap<String, Seen> = HashMap::new();
    // Package folders of the list that are not the database's (another sync of the mirror): only counted.
    let mut foreign: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut entries = 0usize;
    while let Some(e) = tar.next_entry().map_err(fail)? {
        entries += 1;
        if entries > entries_max {
            return Err(fail(format!("mehr als {entries_max} Einträge für {} Pakete der Datenbank: keine Dateiliste dieser Datenbank", pkgs.len())));
        }
        // Also an entry that is skipped: the decoder would unpack it all on the way past.
        if e.size > syncdb::ENTRY_MAX {
            return Err(fail(format!("{}: {} Bytes, mehr als {} MiB für einen Eintrag", e.path, e.size, syncdb::ENTRY_MAX >> 20)));
        }
        match e.kind {
            Kind::Dir => continue,
            Kind::File => {}
            _ => return Err(fail(format!("{}: Verweis in einer Datenbank abgelehnt", e.path))),
        }
        let Some((dir, file)) = e.path.split_once('/') else { continue };
        let (name, version) = syncdb::split_name(dir).ok_or_else(|| fail(format!("ungültiger Eintrag {dir:?}")))?;
        syncdb::check_name(name).map_err(fail)?;
        syncdb::check_version(version).map_err(fail)?;
        // Only the database's packages are kept: a hostile list cannot grow the index beyond the database.
        if !pkgs.get(name).is_some_and(|p| p.version == version) || !matches!(file, "desc" | "files") {
            foreign.insert(dir.to_string());
            if foreign.len() > pkgs.len() {
                return Err(fail(format!("mehr fremde Pakete als die Datenbank hat ({}): keine Dateiliste dieser Datenbank", pkgs.len())));
            }
            continue;
        }
        let text = syncdb::read_entry(&mut tar, &e.path, e.size).map_err(fail)?;
        let s = seen.entry(name.to_string()).or_default();
        if file == "desc" {
            let mut p = Pkg { name: name.into(), version: version.into(), ..Pkg::default() };
            let mut warn = Vec::new();
            syncdb::blocks(&text, &mut p, &mut warn).map_err(|m| fail(format!("{}: {m}", e.path)))?;
            s.sha256 = Some(p.sha256);
        } else {
            let paths = paths(&text).map_err(|m| fail(format!("{}: {m}", e.path)))?;
            s.listed = Some(verdict(&paths));
        }
    }
    let mut by_name = HashMap::new();
    let mut other = 0usize;
    for (n, s) in seen {
        match (s.sha256, s.listed) {
            (Some(sha), Some(sys)) if sha == pkgs[&n].sha256 => {
                by_name.insert(n.clone(), (pkgs[&n].version.clone(), sys));
            }
            _ => other += 1,
        }
    }
    let mut warnings = Vec::new();
    if foreign.len() + other > 0 {
        warnings.push(format!("{} Pakete der Dateilisten passen zu keinem Paket der Datenbank (andere Fassung)", foreign.len() + other));
    }
    Ok((by_name, warnings))
}

/// The `%FILES%` block's lines of a `files` entry (other blocks, e.g. a local database's `%BACKUP%`, are skipped).
fn paths(text: &str) -> Result<Vec<&str>, String> {
    let mut v = Vec::new();
    let mut inside = false;
    for l in text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)) {
        if l.len() > FIELD_MAX {
            return Err(format!("Zeile mit {} Bytes (höchstens {FIELD_MAX})", l.len()));
        }
        if l.starts_with('%') && l.ends_with('%') {
            inside = l == "%FILES%";
        } else if inside && !l.is_empty() {
            v.push(l);
        }
    }
    Ok(v)
}

pub fn render(f: &FileLists) -> String {
    let mut o = format!("{MAGIC}\ndb_sha256 {}\nfiles_sha256 {}\ncount {}\n", f.db_sha256, f.files_sha256, f.by_name.len());
    let mut names: Vec<&String> = f.by_name.keys().collect();
    names.sort();
    for n in names {
        let (v, s) = &f.by_name[n];
        let w = match s {
            Listed::System(sys) => sys.word(),
            Listed::Empty => "empty",
            Listed::Normal | Listed::Unknown => "normal",
        };
        o.push_str(&format!("{n}\t{v}\t{w}\n"));
    }
    o
}

pub fn parse(text: &str) -> Result<FileLists, String> {
    let mut lines = text.lines();
    if lines.next() != Some(MAGIC) {
        return Err("kein bitspkg-Dateilisten-Index".into());
    }
    let mut head = |k: &str| -> Result<String, String> { lines.next().and_then(|l| l.strip_prefix(k)).and_then(|r| r.strip_prefix(' ')).map(str::to_string).ok_or_else(|| format!("Dateilisten-Index: {k} fehlt")) };
    let db_sha256 = head("db_sha256")?;
    let files_sha256 = head("files_sha256")?;
    let count: usize = head("count")?.parse().map_err(|_| "Dateilisten-Index: count")?;
    let mut by_name = HashMap::new();
    for l in lines {
        let f: Vec<&str> = l.split('\t').collect();
        let [n, v, w] = f[..] else { return Err(format!("Dateilisten-Index: Zeile mit {} Feldern", f.len())) };
        let sys = match w {
            "normal" => Listed::Normal,
            "empty" => Listed::Empty,
            _ => Listed::System(System::from_word(w).ok_or_else(|| format!("Dateilisten-Index: unbekanntes Urteil {w:?}"))?),
        };
        by_name.insert(n.to_string(), (v.to_string(), sys));
    }
    if by_name.len() != count {
        return Err(format!("Dateilisten-Index: {count} Pakete angesagt, {} gelesen", by_name.len()));
    }
    Ok(FileLists { db_sha256, files_sha256, by_name })
}

pub fn fidx_path(sync: &Path, repo: &str) -> std::path::PathBuf {
    sync.join(format!("{repo}.fidx"))
}

/// The file lists of `repo` for the loaded index `idx`: the `.fidx` made for this database, else rebuilt from the
/// `.files` the refresh accepted (a cut between the renames, or an index of an older bitspkg). Not there: the
/// reason, and every package of the source counts as `Unknown`.
pub fn load(sync: &Path, repo: &str, idx: &Index) -> Result<FileLists, String> {
    let fp = fidx_path(sync, repo);
    if let Ok(t) = fs::read_to_string(&fp)
        && let Ok(f) = parse(&t)
        && f.db_sha256 == idx.db_sha256
    {
        return Ok(f);
    }
    let files = sync.join(format!("{repo}.files"));
    if !files.is_file() {
        return Err(format!("{repo}: keine Dateilisten geladen (bitspkg refresh holt sie)"));
    }
    let (sha, _) = fsx::hash_file(&files)?;
    let (f, warnings) = read(File::open(&files).map_err(|e| fsx::err(&files, e))?, repo, &idx.pkgs, &idx.db_sha256, &sha)?;
    // The refresh that took the `.files` reported these already; the rebuild says them again beside its event.
    event("pkg.fidx.rebuilt", &[("repo", repo), ("count", &f.count().to_string()), ("notes", &warnings.join("; "))]);
    // As the index: a sync folder that is not ours to write (a user's search) uses the lists unsaved.
    if let Err(e) = fsx::write_atomic(&fp, render(&f).as_bytes(), 0o644) {
        event("pkg.fidx.unsaved", &[("repo", repo), ("reason", &e)]);
    }
    Ok(f)
}
