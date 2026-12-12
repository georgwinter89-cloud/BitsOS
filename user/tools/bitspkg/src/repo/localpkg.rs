//! PK-F (Georg 08.12.2026: "Datei öffnen, BitsOS installiert"): a program from a package file Georg opens. The
//! file is a pacman package, the format every program from the mirrors comes in, so it goes through the same
//! install (apply.rs): its own `.pkgs` entry, the root tree, the manifest, the kept old version, removal. What is
//! its own: it is no source's, so no signature vouches for it (Georg's click does, `bitspkgd` and the page say it
//! does not come from the Arch sources), it may not take a name the loaded package lists know (no shadowing of an
//! Arch package), and only a newer file updates it, never the mirrors' check.
//!
//! The file is read once before anything is planned (`take`, into root's own copy that is then installed):
//! `.PKGINFO` (name, version, what it needs), `.MTREE` there, every path inside the package (the tar reader refuses
//! `..` and absolute names; a symlink that could lead out of the package is refused here, `link_inside`), its
//! commands and `.desktop` entries for the page. Its dependencies resolve from the loaded lists as any package's: the file is an index of one package
//! (`index`), searched before the sources.

use super::files::FileLists;
use super::index::Index;
use super::meta::{self, PkgInfo};
use super::resolve::policy;
use super::syncdb::{self, Pkg};
use super::tar::{Kind as TarKind, Tar};
use super::unpack;
use crate::fsx;
use crate::kind::{Kind, Refusal};
use crate::manifest::Manifest;
use crate::names::program_of;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

mod read;
pub use read::{copies_dir, drop_copy, new_copy, take, take_copy};

/// The origin's repository of a program from a file: a name no source can have (`check_repo_name` takes no
/// brackets), so a loaded list never answers for it and the mirrors' update check never touches it.
pub const FILE_REPO: &str = "(datei)";
/// What a package file is called (the page and the file view offer "Installieren" for it).
pub const SUFFIX: &str = ".pkg.tar.zst";

/// A `.desktop` entry of the file as the page shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Launcher {
    /// Its path in the package (`usr/share/applications/x.desktop`).
    pub file: String,
    pub name: String,
    /// The command line it starts.
    pub exec: String,
    /// `X-BitsOS-Window` (empty: none).
    pub window: String,
    /// `X-BitsOS-Serve` (empty: none).
    pub serve: Vec<String>,
}

/// What a package file is, read before anything is planned.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    pub info: PkgInfo,
    /// The file's name as Georg sees it.
    pub filename: String,
    pub bytes: u64,
    pub sha256: String,
    /// Every file and link of the package (no folders), relative to its root.
    pub paths: Vec<String>,
    /// The programs it brings: the names in usr/bin.
    pub commands: Vec<String>,
    pub launchers: Vec<Launcher>,
    /// `.desktop` files that are not shown, or could not be read, with why.
    pub notes: Vec<String>,
}

/// Whether a file name is one of a package file.
pub fn is_package_file(name: &str) -> bool {
    name.len() > SUFFIX.len() && name.ends_with(SUFFIX)
}

/// A symlink of a package from a file stays inside the package: no absolute target (that is the system's tree, not
/// the package's), no `..` that climbs above the package's root, and no `..` after a name. A name may be another
/// link of the package (`l -> ..`), so `l/..` could climb out through it; taking `..` only before every name keeps
/// each target inside, because the folders it climbs through are the link's own real folders (the unpack refuses
/// an entry beneath a link).
pub fn link_inside(link: &str, target: &str) -> Result<(), String> {
    if target.starts_with('/') {
        return Err(format!("{link}: der Verweis zeigt auf {target}, außerhalb des Pakets (absolutes Ziel)"));
    }
    let mut named = false;
    for c in target.split('/').filter(|c| !c.is_empty() && *c != ".") {
        match c {
            ".." if named => return Err(format!("{link}: der Verweis {target} geht nach einem Namen wieder zurück (..); über einen anderen Verweis könnte er aus dem Paket führen")),
            ".." => {}
            _ => named = true,
        }
    }
    let dir = link.rsplit_once('/').map_or("", |(d, _)| d);
    crate::foreign::normal(dir, target).map(|_| ()).ok_or_else(|| format!("{link}: der Verweis zeigt auf {target}, außerhalb des Pakets"))
}

/// What the scan of the archive gathered.
#[derive(Default)]
struct Scan {
    pkginfo: Option<String>,
    mtree: bool,
    paths: Vec<String>,
    commands: Vec<String>,
    desktops: BTreeMap<String, Vec<u8>>,
    notes: Vec<String>,
}

fn read_all<R: Read>(tar: &mut Tar<R>, max: u64, what: &str) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = tar.read_data(&mut buf)?;
        if n == 0 {
            return Ok(v);
        }
        if (v.len() + n) as u64 > max {
            return Err(format!("{what} größer als {max} Bytes"));
        }
        v.extend_from_slice(&buf[..n]);
    }
}

fn scan(r: impl Read + 'static, max_unpacked: u64) -> Result<Scan, String> {
    let r = unpack::open(r, max_unpacked, "Paketdatei").map_err(|e| e.to_string())?;
    let mut tar = Tar::new(r).keep_specials();
    let mut s = Scan::default();
    while let Some(e) = tar.next_entry()? {
        match e.path.as_str() {
            meta::PKGINFO => {
                s.pkginfo = Some(String::from_utf8_lossy(&read_all(&mut tar, meta::META_MAX, meta::PKGINFO)?).into_owned());
                continue;
            }
            meta::MTREE => {
                s.mtree = true;
                continue;
            }
            p if meta::MEMBERS.contains(&p) => continue,
            _ => {}
        }
        match &e.kind {
            TarKind::Dir | TarKind::Special(_) => continue,
            TarKind::Symlink(t) => link_inside(&e.path, t)?,
            TarKind::File | TarKind::HardLink(_) => {}
        }
        if let Some(b) = e.path.strip_prefix("usr/bin/").filter(|b| !b.contains('/')) {
            s.commands.push(b.to_string());
        }
        if let Some(d) = e.path.strip_prefix("usr/share/applications/").filter(|d| d.ends_with(".desktop") && !d.contains('/'))
            && matches!(e.kind, TarKind::File)
        {
            match read_all(&mut tar, desktopentry::MAX_BYTES as u64, &e.path) {
                Ok(b) => {
                    s.desktops.insert(e.path.clone(), b);
                }
                Err(why) => s.notes.push(format!("{d}: {why}")),
            }
        }
        s.paths.push(e.path);
    }
    Ok(s)
}

/// Reads the package file `path` (named `filename` for Georg), unpacking at most `max_unpacked` bytes on the way.
pub fn inspect(path: &Path, filename: &str, max_unpacked: u64) -> Result<Facts, Refusal> {
    let f = fsx::open_regular(path).map_err(|e| Refusal::new(Kind::Unreadable, e))?;
    let size = f.metadata().map_err(|e| Refusal::new(Kind::Unreadable, fsx::err(path, e)))?.len();
    take(Box::new(f), size, filename, None, max_unpacked, Box::new(|_| true))
}

/// What the scan found, checked: `.PKGINFO` and `.MTREE` there, a program and no system part, its starters read.
fn facts(s: Scan, filename: &str, bytes: u64, sha256: String) -> Result<Facts, Refusal> {
    let Some(text) = s.pkginfo else {
        return Err(Refusal::new(Kind::Package, format!("{filename}: kein .PKGINFO im Archiv: das ist kein Programmpaket")));
    };
    let info = meta::pkginfo(&text);
    syncdb::check_name(&info.name).and_then(|_| syncdb::check_version(&info.version)).map_err(|e| Refusal::new(Kind::Package, format!("{filename}: .PKGINFO: {e}")))?;
    if !s.mtree {
        return Err(Refusal::new(Kind::Package, format!("{filename}: kein .MTREE im Archiv (die Liste, gegen die jede Datei geprüft wird)")));
    }
    let paths: Vec<&str> = s.paths.iter().map(String::as_str).collect();
    if let Some(why) = policy::system_by_files(paths.iter().copied()) {
        return Err(Refusal::new(Kind::Policy, format!("{filename}: ein Systempaket ({why}), kein Programm")));
    }
    let read = |p: &str| s.desktops.get(p.trim_start_matches("./")).map(|b| String::from_utf8_lossy(b).into_owned());
    if !policy::is_program(paths.iter().copied(), read) {
        return Err(Refusal::new(Kind::Policy, format!("{filename}: kein Programm (nichts in usr/bin, kein Starter in usr/share/applications)")));
    }
    let mut notes = s.notes;
    let mut launchers = Vec::new();
    for (p, b) in &s.desktops {
        match desktopentry::parse(b, &format!("/{p}")) {
            Ok(d) if d.not_shown().is_none() => {
                notes.extend(d.warnings.iter().map(|w| format!("{p}: {w}")));
                launchers.push(Launcher { file: p.clone(), name: d.name.clone(), exec: d.exec_line.clone(), window: d.window.clone(), serve: d.serve.clone() });
            }
            Ok(d) => notes.push(format!("{p}: nicht im Startmenü ({})", d.not_shown().unwrap_or(""))),
            Err(e) => notes.push(format!("{p}: {e}")),
        }
    }
    Ok(Facts { info, filename: filename.to_string(), bytes, sha256, paths: s.paths, commands: s.commands, launchers, notes })
}

impl Facts {
    /// The file as a source's package entry: what the resolver and the install read of a package.
    pub fn entry(&self) -> Pkg {
        let i = &self.info;
        Pkg {
            name: i.name.clone(),
            version: i.version.clone(),
            base: i.name.clone(),
            desc: i.desc.clone(),
            filename: self.filename.clone(),
            csize: self.bytes,
            isize: i.size.unwrap_or(self.bytes),
            sha256: self.sha256.clone(),
            arch: i.arch.clone(),
            packager: i.packager.clone(),
            depends: i.depends.clone(),
            optdepends: i.optdepends.clone(),
            ..Pkg::default()
        }
    }

    /// The file as an index of one package, its file list known.
    pub fn index(&self) -> Index {
        let p = self.entry();
        let paths: Vec<&str> = self.paths.iter().map(String::as_str).collect();
        let files = Ok(FileLists::one(&p, &paths));
        Index { db_sha256: self.sha256.clone(), newest: 0, pkgs: BTreeMap::from([(p.name.clone(), p)]), files }
    }
}

/// The loaded package a file's program would hide: one of the same name, or one that becomes the same program
/// folder (`program_of`). (repo, name)
pub fn shadowed(idx: &[(String, Index)], name: &str) -> Option<(String, String)> {
    let folder = program_of(name).ok();
    idx.iter().filter(|(r, _)| r != FILE_REPO).find_map(|(r, i)| {
        i.pkgs.get(name).or_else(|| folder.as_ref().and_then(|f| i.pkgs.values().find(|p| program_of(&p.name).as_ref() == Ok(f)))).map(|p| (r.clone(), p.name.clone()))
    })
}

/// How many bytes a package file may unpack to while it is read: what the volume holding `/apps` has free (it
/// could never hold more; D4 judges the program's real size later).
pub fn unpack_room(st: &crate::store::Store) -> Result<u64, String> {
    let on = st.apps.ancestors().find(|a| a.is_dir()).unwrap_or(&st.root).to_path_buf();
    Ok(super::apply::free_space(&on)?.1)
}

/// Whether an installed version came from a file.
pub fn from_file(m: &Manifest) -> bool {
    m.top_origin().is_some_and(|o| o.repo == FILE_REPO)
}

/// The installed programs from a file whose name a loaded list knows now (the check of a program installed while
/// no list was loaded, done at the next load): (program, repo, package) each. A program whose current version
/// cannot be read is said as an event and left out.
pub fn clashes(st: &crate::store::Store, idx: &[(String, Index)]) -> Vec<(String, String, String)> {
    let progs = st.packages().unwrap_or_else(|e| {
        super::refresh::event("pkg.file.clash_unchecked", &[("reason", &e)]);
        Vec::new()
    });
    let mut out = Vec::new();
    for prog in progs {
        let Some(v) = st.current(&prog) else { continue };
        let m = match st.manifest(&prog, &v) {
            Ok(m) => m,
            Err(e) => {
                super::refresh::event("pkg.file.clash_unchecked", &[("program", &prog), ("reason", &e)]);
                continue;
            }
        };
        if let Some((repo, name)) = clash_of(&m, idx) {
            out.push((prog, repo, name));
        }
    }
    out
}

/// The loaded package an installed version from a file now hides: (repo, name); None for a version from the
/// sources.
pub fn clash_of(m: &Manifest, idx: &[(String, Index)]) -> Option<(String, String)> {
    m.top_origin().filter(|_| from_file(m)).and_then(|top| shadowed(idx, &top.name))
}

/// Why the mirrors' check leaves a program from a file alone.
pub const NOT_BY_MIRRORS: &str = "aus einer Datei installiert: nur eine neuere Datei aktualisiert es, nicht die Paketquellen";

/// The line for a clash: what it means and what to do.
pub fn clash_line(prog: &str, repo: &str, name: &str) -> String {
    format!("{prog} (aus einer Datei) heißt wie {repo}/{name} der Paketquellen: es bleibt installiert, aber {name} aus den Quellen lässt sich nicht daneben installieren; Abhilfe: {prog} entfernen")
}

/// Every clash as a report line, each also an event (`pkg.file.clash`).
pub fn clash_lines(st: &crate::store::Store, idx: &[(String, Index)]) -> Vec<String> {
    clashes(st, idx)
        .into_iter()
        .map(|(prog, repo, name)| {
            super::refresh::event("pkg.file.clash", &[("program", &prog), ("repo", &repo), ("name", &name)]);
            format!("Achtung: {}", clash_line(&prog, &repo, &name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link's target stays inside the package or is refused: absolute, climbing above the root, or a `..` after a
    /// name that could climb out through another link of the package.
    #[test]
    fn links_stay_inside_the_package() {
        assert!(link_inside("usr/bin/x", "../lib/x/run").is_ok());
        assert!(link_inside("usr/lib/libx.so", "libx.so.1").is_ok());
        assert!(link_inside("usr/bin/x", "../../usr/lib/x").is_ok(), "up to the root and down again stays inside");
        assert!(link_inside("usr/bin/x", "../../../etc/passwd").unwrap_err().contains("außerhalb"));
        assert!(link_inside("usr/bin/x", "/usr/lib/x").unwrap_err().contains("absolut"));
        assert!(link_inside("x", "..").unwrap_err().contains("außerhalb"));
        // A chain: `usr/l -> ..` stays inside, but `usr/bin/x -> ../l/../..` would climb out through it.
        assert!(link_inside("usr/l", "..").is_ok());
        assert!(link_inside("usr/bin/x", "../l/../..").unwrap_err().contains("nach einem Namen"));
        assert!(link_inside("usr/bin/x", "../lib/./x").is_ok() && link_inside("usr/bin/x", "a/../b").is_err());
        assert!(is_package_file("a-1-1-x86_64.pkg.tar.zst") && !is_package_file(".pkg.tar.zst") && !is_package_file("a.tar.zst"));
    }
}
