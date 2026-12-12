//! The packages of a closure: downloaded in parallel from the source's mirrors in order (pacman 7.1
//! lib/libalpm/dload.c:839 curl_download_internal: several transfers at once, ParallelDownloads; :438
//! curl_retry_next_server: on any failure the next server), each as the download user into its own folder and
//! handed over (download.rs, dload.c:76 finalize_download_file), then checked: sha256 against the database's
//! %SHA256SUM% (sync.c check_validity) and the detached signature, the mirror's `.sig` or else %PGPSIG%, through
//! PK-6b's verifier with pacman's TrustedOnly (signing.c:890 _alpm_process_siglist).
//!
//! Resume: a package already complete in the cache (`/data/bitspkg/cache/<filename>`, its size and sha256 as the
//! database says) is not fetched again, so a cut after the download or the check loses nothing. Byte-range resume
//! of a half file (dload.c's `.part` with CURLOPT_RESUME_FROM) needs a `--resume` in fetch: change request to UL;
//! until then a half file is fetched again from its start.
//!
//! The cache is shared by runs that may overlap (the command line next to bitspkgd): a file is only ever replaced
//! by a rename of a checked one, and files are removed only by a run that holds the cache alone (CacheUse).

use super::download::{Fetcher, Got as Fetched};
use super::refresh::{SIG_MAX, event};
use super::syncdb::Pkg;
use crate::fsx::{self, err};
use crate::pgp::Keyring;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Transfers at once (pacman's ParallelDownloads default in pacman.conf is 5; the stick's USB link and a Mini-PC's
/// WLAN gain little beyond 4).
pub const PARALLEL: usize = 4;

pub fn cache_dir(root: &Path) -> PathBuf {
    root.join("data/bitspkg/cache")
}

const INUSE: &str = ".inuse";
/// As the store lock: a clean-up holds the cache alone for milliseconds only.
const CACHE_WAIT: Duration = Duration::from_secs(60);

/// A run's share of the cache: a shared lock (flock) on `cache/.inuse` from before the cache is looked at until
/// the run ends (a killed run never keeps it). At the end the run tries to hold the cache alone: then no other run
/// is between its download and its unpack, and the run removes its own files (plan 1.9), the names other runs
/// left in `.later-<pid>`, stale `.slot-*` folders and, when nothing is left, the folder itself (B2). A run that
/// cannot hold it alone leaves its names in `.later-<pid>` for the one that can.
pub struct CacheUse {
    dir: PathBuf,
    file: Option<fs::File>,
    names: Vec<String>,
}

impl CacheUse {
    pub fn take(dir: &Path) -> Result<CacheUse, String> {
        let start = Instant::now();
        loop {
            fs::create_dir_all(dir).map_err(|e| err(dir, e))?;
            let p = dir.join(INUSE);
            let f = fs::File::options().create(true).truncate(false).write(true).open(&p).map_err(|e| err(&p, e))?;
            match f.try_lock_shared() {
                Ok(()) => {}
                Err(fs::TryLockError::WouldBlock) if start.elapsed() < CACHE_WAIT => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(fs::TryLockError::WouldBlock) => return Err(format!("{}: ein anderes bitspkg räumt den Zwischenspeicher nicht fertig auf", p.display())),
                Err(fs::TryLockError::Error(e)) => return Err(err(&p, e)),
            }
            // A clean-up may have removed the file (and the folder) between the open and the lock: then again.
            if let (Ok(a), Ok(b)) = (fs::symlink_metadata(&p), f.metadata())
                && a.ino() == b.ino()
                && a.dev() == b.dev()
            {
                return Ok(CacheUse { dir: dir.to_path_buf(), file: Some(f), names: Vec::new() });
            }
        }
    }

    /// The run is done with these package files (installed); they go when the run ends.
    pub fn done(&mut self, names: impl IntoIterator<Item = String>) {
        self.names.extend(names);
    }
}

impl Drop for CacheUse {
    fn drop(&mut self) {
        drop(self.file.take());
        let p = self.dir.join(INUSE);
        let Ok(f) = fs::File::options().write(true).open(&p) else { return };
        if f.try_lock().is_err() {
            if !self.names.is_empty() {
                let later = self.dir.join(format!(".later-{}", std::process::id()));
                // Lost, the names only stay in the cache (disk, not a wrong file): said.
                if let Err(e) = fsx::write_atomic(&later, self.names.join("\n").as_bytes(), 0o644) {
                    fsx::io_event("pkg.cache.later_failed", &later, &e);
                }
                event("pkg.cache.later", &[("files", &self.names.len().to_string())]);
            }
            return;
        }
        let mut names = std::mem::take(&mut self.names);
        if let Ok(rd) = fs::read_dir(&self.dir) {
            for e in fsx::entries(rd, &self.dir, "pkg.cache.left") {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with(".later-") {
                    if let Ok(t) = fs::read_to_string(e.path()) {
                        names.extend(t.lines().map(str::to_string));
                    }
                    fsx::drop_file(&e.path(), "pkg.cache.left");
                } else if n.starts_with(".slot-") {
                    fsx::drop_tree(&e.path(), "pkg.cache.left");
                }
            }
        }
        for n in names.iter().filter(|n| !n.is_empty() && !n.contains('/') && !n.starts_with('.')) {
            fsx::drop_file(&self.dir.join(n), "pkg.cache.left");
            fsx::drop_file(&self.dir.join(format!("{n}.sig")), "pkg.cache.left");
        }
        fsx::drop_file(&p, "pkg.cache.left");
        // Another holder's file keeps the folder (ENOTEMPTY): that is the usual case, not an error.
        if let Err(e) = fs::remove_dir(&self.dir)
            && !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty)
        {
            fsx::io_event("pkg.cache.left", &self.dir, &e);
        }
        drop(f);
    }
}

/// A download left in the cache: its name and bytes (a `.slot-*` folder counts its files).
pub type Leftover = (String, u64);

/// The cache's entries `which` takes (`bitspkg clean`, CR-PK-7a-4), each with its bytes; `.inuse` never. A
/// listing or an entry that cannot be read stops before anything is removed (wave 51).
pub fn leftovers(dir: &Path, which: &dyn Fn(&str) -> bool) -> Result<Vec<Leftover>, String> {
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(err(dir, e)),
    };
    let mut out = Vec::new();
    for e in rd {
        let e = e.map_err(|x| err(dir, x))?;
        let n = e.file_name().to_string_lossy().into_owned();
        if n == INUSE || !which(&n) {
            continue;
        }
        out.push((n, fsx::tree_bytes(&e.path()).map_err(|b| b.to_string())?));
    }
    out.sort();
    Ok(out)
}


/// Removes `which`'s leftovers while no run uses the cache (its `.inuse` held alone, as `CacheUse` ends a
/// run); None when another bitspkg holds it (a download is running: nothing is removed). The empty folder goes
/// too (B2).
pub fn clear(dir: &Path, which: &dyn Fn(&str) -> bool) -> Result<Option<Vec<Leftover>>, String> {
    if !fsx::try_look(dir).map_err(|e| err(dir, e))?.is_some_and(|m| m.is_dir()) {
        return Ok(Some(Vec::new()));
    }
    let p = dir.join(INUSE);
    let f = fs::File::options().create(true).truncate(false).write(true).open(&p).map_err(|e| err(&p, e))?;
    match f.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(None),
        Err(fs::TryLockError::Error(e)) => return Err(err(&p, e)),
    }
    let found = leftovers(dir, which)?;
    for (n, _) in &found {
        fsx::remove_tree(&dir.join(n))?;
    }
    fsx::remove_stale(&p)?;
    if let Err(e) = fs::remove_dir(dir)
        && !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty)
    {
        return Err(err(dir, e));
    }
    drop(f);
    Ok(Some(found))
}

#[derive(Clone, Debug)]
pub struct Job {
    pub repo: String,
    pub pkg: Pkg,
    /// The source's server URLs with `$repo`/`$arch` filled in, in order.
    pub servers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Have {
    pub file: PathBuf,
    /// The mirror's `.sig`, when it had one.
    pub sig: Option<PathBuf>,
    /// The server it came from; empty when it was in the cache already.
    pub from: String,
    pub bytes: u64,
    /// Mirrors that failed before (reason each): the report lists them.
    pub fallbacks: Vec<String>,
}

fn sha_ok(p: &Path, pkg: &Pkg) -> bool {
    matches!(fs::symlink_metadata(p), Ok(m) if m.is_file() && m.len() == pkg.csize)
        && fsx::hash_file(p).map(|(h, n)| h == pkg.sha256 && n == pkg.csize).unwrap_or(false)
}

/// One package: from the cache when it is complete there, else from the first mirror that gives the right bytes
/// and that `skips` does not avoid for the package's source.
fn one(fetcher: &Fetcher, cache: &Path, slot: usize, job: &Job, skips: &Skips) -> Result<Have, String> {
    let pkg = &job.pkg;
    let dst = cache.join(&pkg.filename);
    let sig_dst = cache.join(format!("{}.sig", pkg.filename));
    if sha_ok(&dst, pkg) {
        event("pkg.download.cached", &[("pkg", &pkg.name), ("file", &pkg.filename)]);
        let sig = sig_dst.is_file().then_some(sig_dst);
        return Ok(Have { file: dst, sig, from: String::new(), bytes: 0, fallbacks: Vec::new() });
    }
    // A wrong or half file in the cache is not removed here: another run may be renaming a good one into place.
    // The fresh download is renamed over it, so a name in the cache always holds a whole file.
    if job.servers.is_empty() {
        return Err(format!("{}: die Quelle {} hat keinen Server", pkg.name, job.repo));
    }
    let base = cache.join(format!(".slot-{}-{slot}", std::process::id()));
    fsx::remove_tree(&base)?;
    fsx::mkdir(&base, 0o755)?;
    // The whole-transfer deadline follows the size (R1): a large package over a slow WLAN must be able to finish.
    let fetcher = &fetcher.sized(pkg.csize);
    let r = (|| {
        let wd = fetcher.workdir(&base)?;
        let mut fallbacks = Vec::new();
        for s in &job.servers {
            if skips.avoided(&job.repo, s) {
                continue;
            }
            let url = format!("{}/{}", s.trim_end_matches('/'), pkg.filename);
            event("pkg.download.start", &[("pkg", &pkg.name), ("url", &url)]);
            // Copied out of the download user's folder into root's slot folder while hashed (audit B4): the copy is
            // what was checked, whatever the download user does with its own file meanwhile.
            let mine = base.join(&pkg.filename);
            let got = match fetcher.get(&wd, &url, &pkg.filename, pkg.csize) {
                Fetched::File(t) => t.copy_to(&mine, 0o644),
                Fetched::Missing(m) => {
                    // The database lists this file, so a 404 for it is as much a refusal as a 403.
                    if let Some(code @ (403 | 404)) = super::download::http_status(&m) {
                        skips.refused(&job.repo, s, &pkg.name, code);
                    }
                    Err(format!("nicht vorhanden ({m})"))
                }
                Fetched::Failed(m) => Err(m),
            };
            let why = match got {
                Ok((h, n)) if h == pkg.sha256 && n == pkg.csize => {
                    let ms = base.join(format!("{}.sig", pkg.filename));
                    // Without a .sig the database's %PGPSIG% stands in; without one the check refuses the package.
                    let failed = |e: &str| {
                        event("pkg.download.sig_failed", &[("pkg", &pkg.name), ("url", &url), ("reason", e)]);
                        fsx::drop_file(&sig_dst, "pkg.cache.left");
                        None
                    };
                    let sig = match fetcher.get(&wd, &format!("{url}.sig"), &format!("{}.sig", pkg.filename), SIG_MAX) {
                        Fetched::File(st) => match st.copy_to(&ms, 0o644) {
                            Ok(_) => {
                                fsx::rename(&ms, &sig_dst)?;
                                Some(sig_dst.clone())
                            }
                            Err(e) => failed(&e),
                        },
                        Fetched::Missing(_) => {
                            fsx::drop_file(&sig_dst, "pkg.cache.left");
                            None
                        }
                        Fetched::Failed(e) => failed(&e),
                    };
                    fsx::rename(&mine, &dst)?;
                    event("pkg.download.done", &[("pkg", &pkg.name), ("bytes", &pkg.csize.to_string()), ("from", s)]);
                    return Ok(Have { file: dst.clone(), sig, from: s.clone(), bytes: pkg.csize, fallbacks });
                }
                Ok((h, n)) => {
                    fsx::drop_file(&mine, "pkg.cache.left");
                    format!("falscher Inhalt (sha256 {h}, {n} Bytes; die Datenbank sagt sha256 {}, {} Bytes)", pkg.sha256, pkg.csize)
                }
                Err(e) => e,
            };
            event("pkg.download.retry", &[("pkg", &pkg.name), ("url", &url), ("reason", &why)]);
            fallbacks.push(format!("{s}: {why}"));
        }
        if fallbacks.is_empty() {
            return Err(format!("{}: jeder Server der Quelle {} ist in diesem Lauf übersprungen (403 oder 404 für mehrere Pakete)", pkg.filename, job.repo));
        }
        Err(format!("{}: von keinem Server zu bekommen ({})", pkg.filename, fallbacks.join("; ")))
    })();
    fsx::drop_tree(&base, "pkg.cache.left");
    r
}

/// Every job, `PARALLEL` at a time; the results in the jobs' order. The workers only download and hash: steps
/// of the cut test and the report are the caller's (one thread), so their order never depends on the network.
pub fn fetch_all(fetcher: &Fetcher, cache: &Path, jobs: &[Job], skips: &Skips) -> Vec<Result<Have, String>> {
    let next = AtomicUsize::new(0);
    let out: Vec<Mutex<Option<Result<Have, String>>>> = jobs.iter().map(|_| Mutex::new(None)).collect();
    let workers = PARALLEL.min(jobs.len()).max(1);
    std::thread::scope(|s| {
        for slot in 0..workers {
            let (next, out) = (&next, &out);
            // B4: downloads are Background work (SCHED_IDLE is V2's Background class); the fetch children this
            // worker starts inherit the class. A refusal leaves the worker in the caller's class, with an event.
            let spawned = std::thread::Builder::new().name(format!("pkg-dl-{slot}")).spawn_scoped(s, move || {
                if let Err(e) = usys::sched_setscheduler(0, usys::SCHED_IDLE, 0) {
                    event("pkg.download.class", &[("slot", &slot.to_string()), ("errno", &e.to_string())]);
                }
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= jobs.len() {
                        break;
                    }
                    let r = one(fetcher, cache, slot, &jobs[i], skips);
                    if let Ok(mut g) = out[i].lock() {
                        *g = Some(r);
                    }
                }
            });
            if let Err(e) = spawned {
                event("pkg.download.thread", &[("reason", &e.to_string())]);
            }
        }
    });
    // A job no worker reached (no thread could start): fetched here, one after the other.
    out.into_iter()
        .enumerate()
        .map(|(i, m)| {
            // A worker that panicked holding its slot: the job is done here again, as an unreached one.
            let got = m.into_inner().unwrap_or_else(|_| {
                event("pkg.download.worker_died", &[("job", &i.to_string())]);
                None
            });
            got.unwrap_or_else(|| one(fetcher, cache, 0, &jobs[i], skips))
        })
        .collect()
}

/// The mirrors one run (one install) avoids: a server that answered 403, or 404 for a package file the database
/// lists, for two packages of the same source is not asked again for that source in this run (mirror.krfoss.org
/// answered 403 68 times for cachyos-*-znver4 in one install, 27.11.2026). Shared by the download workers; the
/// sha256 and signature checks stay as they are.
#[derive(Default)]
pub struct Skips {
    /// Per (source, server): the answers that count, and once it is avoided the report's line.
    state: Mutex<BTreeMap<(String, String), Refusals>>,
}

#[derive(Default)]
struct Refusals {
    /// (package, HTTP status), one per package.
    seen: Vec<(String, u16)>,
    /// Set when the server is avoided for the source: the report's line.
    line: Option<String>,
    /// The line is in the report already.
    said: bool,
}

impl Skips {
    fn state(&self) -> MutexGuard<'_, BTreeMap<(String, String), Refusals>> {
        // Only plain memory is changed under the lock, so a worker's panic cannot leave it half done.
        self.state.lock().unwrap_or_else(|p| {
            event("pkg.mirror.skips_poisoned", &[]);
            p.into_inner()
        })
    }

    fn avoided(&self, repo: &str, server: &str) -> bool {
        self.state().get(&(repo.to_string(), server.to_string())).is_some_and(|r| r.line.is_some())
    }

    fn refused(&self, repo: &str, server: &str, pkg: &str, status: u16) {
        let mut st = self.state();
        let r = st.entry((repo.to_string(), server.to_string())).or_default();
        if !r.seen.iter().any(|(p, _)| p == pkg) {
            r.seen.push((pkg.to_string(), status));
        }
        if r.seen.len() < 2 || r.line.is_some() {
            return;
        }
        let statuses: Vec<String> = r.seen.iter().map(|(_, c)| c.to_string()).collect::<BTreeSet<_>>().into_iter().collect();
        let names: Vec<&str> = r.seen.iter().map(|(p, _)| p.as_str()).collect();
        event("pkg.mirror.skipped", &[("repo", repo), ("mirror", server), ("status", &statuses.join(",")), ("pkgs", &names.join(","))]);
        let pkgs: Vec<String> = r.seen.iter().map(|(p, c)| format!("{p} (HTTP {c})")).collect();
        r.line = Some(format!("Übersprungen: {server} für {repo}: verweigerte {} (für den Rest dieser Installation nicht mehr gefragt)", pkgs.join(", ")));
    }

    /// The report lines of servers avoided since the last call.
    pub fn new_lines(&self) -> Vec<String> {
        let mut st = self.state();
        let mut lines = Vec::new();
        for r in st.values_mut().filter(|r| !r.said) {
            if let Some(l) = &r.line {
                lines.push(l.clone());
                r.said = true;
            }
        }
        lines
    }
}

/// The detached signature of `have`: the mirror's `.sig`, else the database's %PGPSIG% (plan 1.4 item 2, the
/// brief's order). pacman takes %PGPSIG% first when the database has one (signing.c:559/:590), so a rejected
/// mirror `.sig` is followed by %PGPSIG%: where pacman would accept a package on its database signature, bitspkg
/// does too, and the report names both verdicts. Ok: the signing key's fingerprint; Err: the German reasons.
pub fn check_sig(kr: &Keyring, pkg: &Pkg, have: &Have) -> Result<String, String> {
    let mut tries: Vec<(Result<Vec<u8>, String>, &str)> = Vec::new();
    if let Some(p) = &have.sig {
        tries.push((super::download::read_small(p, SIG_MAX), "Signatur vom Spiegel"));
    }
    if !pkg.pgpsig.is_empty() {
        tries.push((crate::pgp::packet::base64(&pkg.pgpsig).map_err(|e| format!("%PGPSIG% unlesbar: {e}")), "Signatur aus der Datenbank"));
    }
    if tries.is_empty() {
        return Err("keine Signatur (weder .sig beim Spiegel noch %PGPSIG% in der Datenbank); Paket-Signaturen sind Pflicht".into());
    }
    let mut why = Vec::new();
    for (sig, from) in tries {
        let sig = match sig {
            Ok(s) => s,
            Err(e) => {
                why.push(format!("{from} unlesbar: {e}"));
                continue;
            }
        };
        let f = fs::File::open(&have.file).map_err(|e| err(&have.file, e))?;
        let v = kr.verify_detached(f, &sig);
        if v.good {
            if !why.is_empty() {
                event("pkg.verify.fallback", &[("pkg", &pkg.name), ("from", from), ("reason", &why.join("; "))]);
            }
            event("pkg.verify.good", &[("pkg", &pkg.name), ("key", &v.key_fpr), ("from", from)]);
            return Ok(v.key_fpr);
        }
        why.push(format!("{from} abgelehnt: {}", v.reason));
    }
    Err(why.join("; "))
}

/// A refused or used download goes from the cache (a bad file must never be taken by the next run).
pub fn drop_cached(have: &Have) {
    fsx::drop_file(&have.file, "pkg.cache.left");
    if let Some(s) = &have.sig {
        fsx::drop_file(s, "pkg.cache.left");
    }
}
