//! `bitspkg clean [NAME]` and bitspkgd's `clean` (CR-PK-7a-4, wave 53): what nothing needs any more, of the
//! programs BitsOS installed from the repositories only (a format 2 manifest with `[[origin]]`). The judgement
//! is pacman -Rns's (remove.c:203 _alpm_remove_prepare, deps.c:579 _alpm_recursedeps: a part goes when no
//! installed package needs it). In BitsOS every program is its own closure (D8), so no program needs another's
//! parts, and what nothing needs is: versions that are neither current nor previous, `.pkgs` entries and store
//! files no version uses (store.rs gc), and downloads left in the cache. With a NAME also that program's cache
//! folders in its data folder (the page's "Cache leeren"): the folders space.rs names caches, emptied; the
//! folders themselves stay for the program, and only while no process holds anything of the program (inuse.rs,
//! read after the entries were set aside, so nothing can start between the look and the move unseen).
//! Everything is read first, under the store lock: anything that cannot be read stops before the first removal
//! (wave 51).

use crate::fsx::{self, Below};
use crate::install::gc_versions;
use crate::kind::{Kind, KindOf, Refusal};
use crate::repo::fetchpkg::{self, Leftover};
use crate::space::{self, human};
use crate::store::Store;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

pub struct OldVersion {
    pub prog: String,
    pub version: String,
    /// What only this version uses (space.rs `alone`): freed once the store's gc ran.
    pub bytes: u64,
}

pub struct Caches {
    pub prog: String,
    /// Below the data folder; only folders that hold something.
    pub dirs: Vec<String>,
    /// The file bytes inside them.
    pub bytes: u64,
}

/// What a clean would take.
#[derive(Default)]
pub struct Found {
    pub versions: Vec<OldVersion>,
    pub caches: Vec<Caches>,
    pub downloads: Vec<Leftover>,
    /// Programs left alone, one line each with the reason.
    pub skipped: Vec<String>,
    scope: Scope,
}

/// What a clean looks at.
#[derive(Default)]
enum Scope {
    /// Every program from the repositories, every download left in the cache.
    #[default]
    All,
    /// One program: its versions, its cache folders and the downloads of its versions' packages (these names).
    One(HashSet<String>),
}

impl Scope {
    /// A cache entry `n` the clean takes: any, or a package of the program and its signature.
    fn takes(&self, n: &str) -> bool {
        match self {
            Scope::All => true,
            Scope::One(f) => f.contains(n) || n.strip_suffix(".sig").is_some_and(|b| f.contains(b)),
        }
    }
}

impl Found {
    pub fn bytes(&self) -> u64 {
        let v = self.versions.iter().map(|v| v.bytes);
        v.chain(self.caches.iter().map(|c| c.bytes)).chain(self.downloads.iter().map(|d| d.1)).fold(0, u64::saturating_add)
    }

    /// German, one fact per line (`bitspkg clean --dry-run`).
    pub fn lines(&self) -> Vec<String> {
        let mut o = Vec::new();
        for v in &self.versions {
            o.push(format!("{} {}: alte Fassung, weder aktuell noch vorherige ({})", v.prog, v.version, human(v.bytes)));
        }
        for c in &self.caches {
            o.push(format!("{}: Zwischenspeicher {} ({}) werden geleert", c.prog, c.dirs.join(", "), human(c.bytes)));
        }
        for (n, b) in &self.downloads {
            o.push(format!("Download im Zwischenspeicher: {n} ({})", human(*b)));
        }
        o.push("Dazu .pkgs-Einträge und Speicherdateien, die keine Fassung mehr braucht".into());
        o.extend(self.skipped.iter().cloned());
        o
    }
}

fn unreadable(e: String) -> Refusal {
    Refusal::new(Kind::Unreadable, format!("{e}; nichts gelöscht"))
}

/// What `clean` would take now (read only).
pub fn survey(st: &Store, name: Option<&str>) -> Result<Found, Refusal> {
    let names = match name {
        Some(n) => {
            crate::names::check_name(n).kind(Kind::NotFound)?;
            let dir = st.pkg(n);
            if !fsx::try_look(&dir).map_err(|e| unreadable(fsx::err(&dir, e)))?.is_some_and(|m| m.is_dir()) {
                return Err(Refusal::new(Kind::NotFound, format!("{n} ist nicht installiert")));
            }
            vec![n.to_string()]
        }
        None => st.packages().map_err(unreadable)?,
    };
    let (space, _) = space::report(st, name).map_err(unreadable)?;
    let mut f = Found { scope: if name.is_some() { Scope::One(HashSet::new()) } else { Scope::All }, ..Found::default() };
    for prog in &names {
        let Some(cur) = st.current_read(prog).map_err(unreadable)? else {
            let why = format!("{prog}: keine aktuelle Fassung (unfertig): bleibt; bitspkg gc räumt es");
            if name.is_some() {
                return Err(Refusal::new(Kind::NotFound, why));
            }
            f.skipped.push(why);
            continue;
        };
        if st.manifest(prog, &cur).map_err(unreadable)?.origins.is_empty() {
            let why = format!("{prog}: kein Programm aus den Quellen: bleibt (aufgeräumt wird nur, was BitsOS aus den Quellen installiert hat)");
            if name.is_some() {
                return Err(Refusal::new(Kind::Policy, why));
            }
            f.skipped.push(why);
            continue;
        }
        let prev = st.previous_read(prog).map_err(unreadable)?;
        let ps = space.iter().find(|p| p.name == *prog);
        for v in st.versions(prog).map_err(unreadable)? {
            if let Scope::One(files) = &mut f.scope
                && let Some(m) = st.manifest_if_there(prog, &v).map_err(unreadable)?
            {
                files.extend(m.origins.into_iter().map(|o| o.filename));
            }
            if v == cur || prev.as_deref() == Some(v.as_str()) {
                continue;
            }
            let bytes = ps.and_then(|p| p.versions.iter().find(|x| x.version == v)).map_or(0, |x| x.alone.bytes);
            f.versions.push(OldVersion { prog: prog.clone(), version: v, bytes });
        }
        if name.is_some()
            && let Some(d) = ps.and_then(|p| p.data.as_ref())
        {
            if d.unreadable > 0 {
                return Err(unreadable(format!("{}: {} Einträge des Datenordners nicht lesbar", st.data_dir(prog).display(), d.unreadable)));
            }
            let data = st.data_dir(prog);
            let (mut dirs, mut bytes) = (Vec::new(), 0u64);
            for rel in &d.cache_dirs {
                if let Some(n) = cache_bytes(&data.join(rel))? {
                    dirs.push(rel.clone());
                    bytes = bytes.saturating_add(n);
                }
            }
            if !dirs.is_empty() {
                f.caches.push(Caches { prog: prog.clone(), dirs, bytes });
            }
        }
    }
    f.downloads = fetchpkg::leftovers(&fetchpkg::cache_dir(&st.root), &|n| f.scope.takes(n)).map_err(unreadable)?;
    Ok(f)
}

/// The file bytes inside a cache folder; None when it holds nothing (an emptied one is not cleaned again). A
/// folder mounted anywhere below stops the clean: emptying would reach into the other file system.
fn cache_bytes(dir: &Path) -> Result<Option<u64>, Refusal> {
    let sum = fsx::tree_bytes(dir).map_err(below)?;
    let any = std::fs::read_dir(dir).map_err(|e| unreadable(fsx::err(dir, e)))?.next().is_some();
    Ok(any.then_some(sum))
}

fn below(b: Below) -> Refusal {
    match b {
        Below::Mount(p) => Refusal::new(Kind::Policy, format!("{}: ein anderes Dateisystem im Zwischenspeicher eingehängt; nichts gelöscht", p.display())),
        Below::Unreadable(e) => unreadable(e),
    }
}

#[derive(Debug, Default)]
pub struct Cleaned {
    pub lines: Vec<String>,
    pub freed: u64,
}

/// Takes what `survey` finds, read once under the store lock. The cache folders' entries go into the data trash
/// first, and only then is it read whether a process holds anything of the program (its folders and what was just
/// set aside): a program started after the survey is seen too, its files under their new names, and everything
/// goes back. Then the downloads, while no run uses the cache (only tried: an install that holds the cache waits
/// for the store lock, so the downloads stay then), and the old versions; a failure in either puts the set-aside
/// entries back too. Then what was set aside goes, and the store's gc runs.
pub fn clean(st: &Store, name: Option<&str>) -> Result<Cleaned, Refusal> {
    let mut out = Cleaned::default();
    let _lock = st.lock()?;
    let f = survey(st, name)?;
    let aside = Aside::take(st, &f.caches)?;
    if let Err(e) = aside.unused(st, &f.caches).and_then(|()| downloads_and_versions(st, &f, &mut out)) {
        return Err(aside.put_back(e));
    }
    for (c, t) in f.caches.iter().zip(&aside.folders) {
        fsx::remove_tree(t)?;
        out.lines.push(format!("{}: Zwischenspeicher geleert: {} ({})", c.prog, c.dirs.join(", "), human(c.bytes)));
        out.freed = out.freed.saturating_add(c.bytes);
    }
    let pkgs = st.gc_pkgs()?;
    let store = st.gc_content()?;
    if pkgs > 0 || store > 0 {
        out.lines.push(format!("Speicher: {pkgs} .pkgs-Einträge und {} Speicherdateien, die keine Fassung mehr braucht", human(store)));
    }
    out.freed = out.freed.saturating_add(store);
    out.lines.extend(f.skipped);
    out.lines.push(format!("Frei: {}", human(out.freed)));
    Ok(out)
}

/// The downloads and the old versions. An error here puts the set-aside caches back (clean): a failed clean
/// leaves the caches where they were.
fn downloads_and_versions(st: &Store, f: &Found, out: &mut Cleaned) -> Result<(), Refusal> {
    match fetchpkg::clear(&fetchpkg::cache_dir(&st.root), &|n| f.scope.takes(n)).map_err(unreadable)? {
        Some(gone) => {
            for (n, b) in gone {
                out.lines.push(format!("Download entfernt: {n} ({})", human(b)));
                out.freed = out.freed.saturating_add(b);
            }
        }
        None => out.lines.push("Downloads bleiben: ein anderes bitspkg lädt gerade herunter".into()),
    }
    let progs: BTreeSet<&str> = f.versions.iter().map(|v| v.prog.as_str()).collect();
    for prog in progs {
        for gone in gc_versions(st, prog)? {
            out.lines.push(format!("Alte Fassung entfernt: {prog} {gone}"));
        }
    }
    Ok(())
}

/// The cache folders' entries, moved into the data trash: one folder there per program (in the order of `caches`).
struct Aside {
    /// The data trash, when it was made for them: it goes again when they go back.
    made_trash: Option<PathBuf>,
    folders: Vec<PathBuf>,
    /// (where it was, where it is now), in the order moved.
    moved: Vec<(PathBuf, PathBuf)>,
}

impl Aside {
    /// Every entry of every cache folder into the trash. A folder mounted anywhere below stops it before its first
    /// move (read again here, right before; fsx::remove_tree never enters one either), and what moved goes back.
    fn take(st: &Store, caches: &[Caches]) -> Result<Aside, Refusal> {
        let trash = st.data_trash();
        let made_trash = fsx::try_look(&trash).map_err(|e| unreadable(fsx::err(&trash, e)))?.is_none().then(|| trash.clone());
        let mut a = Aside { made_trash, folders: Vec::new(), moved: Vec::new() };
        for c in caches {
            let t = trash.join(format!("{}{}-cache-{}", std::process::id(), crate::unix_now().as_nanos(), c.prog));
            if let Err(e) = a.fill(&t, &st.data_dir(&c.prog), &c.dirs) {
                return Err(a.put_back(e));
            }
        }
        Ok(a)
    }

    fn fill(&mut self, t: &Path, data: &Path, dirs: &[String]) -> Result<(), Refusal> {
        std::fs::create_dir_all(t).map_err(|e| fsx::err(t, e))?;
        self.folders.push(t.to_path_buf());
        for d in dirs {
            let dir = data.join(d);
            if !fsx::try_look(&dir).map_err(|e| unreadable(fsx::err(&dir, e)))?.is_some_and(|m| m.is_dir()) {
                continue;
            }
            fsx::tree_bytes(&dir).map_err(below)?;
            for e in std::fs::read_dir(&dir).map_err(|e| unreadable(fsx::err(&dir, e)))? {
                let p = e.map_err(|e| unreadable(fsx::err(&dir, e)))?.path();
                let to = t.join(self.moved.len().to_string());
                fsx::rename(&p, &to)?;
                self.moved.push((p, to));
            }
        }
        Ok(())
    }

    /// No process holds anything of a program whose caches were set aside (inuse.rs).
    fn unused(&self, st: &Store, caches: &[Caches]) -> Result<(), Refusal> {
        for (c, t) in caches.iter().zip(&self.folders) {
            let places = [st.pkg(&c.prog), st.data_dir(&c.prog), t.clone()];
            if let Some((pid, at)) = crate::inuse::holder(&places).kind(Kind::Unreadable)? {
                return Err(Refusal::new(Kind::Policy, format!("{} läuft gerade (Prozess {pid} benutzt {at}): Zwischenspeicher bleiben, nichts gelöscht; erst das Programm beenden", c.prog)));
            }
        }
        Ok(())
    }

    /// Everything back where it was, the trash folders gone, and `e` returned; what cannot go back (its name was
    /// made again meanwhile) stays in the trash and is named in `e`.
    fn put_back(self, mut e: Refusal) -> Refusal {
        let mut left = Vec::new();
        for (was, now) in self.moved.iter().rev() {
            if let Err(x) = fsx::rename_noreplace(now, was) {
                left.push(format!("{} (liegt in {}: {x})", was.display(), now.display()));
            }
        }
        for t in self.folders.iter().chain(self.made_trash.as_ref()) {
            if let Err(x) = std::fs::remove_dir(t) {
                left.push(fsx::err(t, x));
            }
        }
        if !left.is_empty() {
            e.text = format!("{}; nicht zurückgelegt: {}", e.text, left.join(", "));
        }
        e
    }
}
