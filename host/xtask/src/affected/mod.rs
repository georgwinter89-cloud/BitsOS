//! `cargo xtask affected <base>`: the tests a change since `<base>` can affect, one per line in the register's own
//! form (testreg::TestId, as `cargo xtask tests list` prints it): `ktest:<name>`, `scenario:<folder>/<script>`, and
//! `host:<package>::` for every host test of a package (the prefix of their identities; its doc tests carry the
//! library's name instead). `unknown: <file>, run the area's tests` for a file the map cannot place, `none: <file>
//! (no test reads it)` for a document. It adds to what a lane runs; the gate still runs everything.
//!
//! The map is static: Cargo's graph, the ktest registrations, what the scenario scripts spell out and the repo paths
//! sources and scripts name. It is a floor, not a ceiling: a change in one crate can still break another crate's
//! test at run time without any edge between them, and every QEMU boot runs the whole kernel and every user
//! program, which is counted only where a script or test names them.
mod graph;
mod ktests;
mod literals;
mod scenarios;

use crate::testreg::id::TestId;
use crate::util::{git_z_list, Args};
use graph::{Graph, workspaces};
use ktests::FileRegs;
use scenarios::{Names, ScriptInfo};
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

/// What every ktest and every scenario runs: the kernel package, the loader, the root workspace's toolchain and
/// target flags (beside its manifest and lock, which also reach every root host package).
const EVERYTHING: &[&str] = &["kernel/", "boot/", ".cargo/", "rust-toolchain.toml", "Cargo.toml", "Cargo.lock"];

/// The files of a workspace with no package of its own that reach all its members: its manifest, lock, toolchain
/// file and cargo config.
const WORKSPACE_FILES: &[&str] = &["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/"];

/// The sources of the image builder: a repo path they name goes into every image (user/packaging, user/ports,
/// user/c, ...), so it reaches every ktest and every scenario.
const IMAGE_SOURCES: &[&str] = &[
    "host/xtask/src/image.rs",
    "host/xtask/src/image_atspid.rs",
    "host/xtask/src/image_cache.rs",
    "host/xtask/src/image_stamp.rs",
    "host/xtask/src/package.rs",
    "host/xtask/src/package/",
];

/// Where ktests are registered (as `stable::source_names` reads them): a `ktest!(` elsewhere is text (xtask's tests).
const KTEST_ROOTS: &[&str] = &["crates/", "kernel/"];

/// Documents no test reads unless a path in a source says so (that is checked first).
const DOCUMENTS: &[&str] = &["plan/", "docs/", "ref/", "private/", "README.md", "AGENTS.md", "CLAUDE.md", "NOTICE.md", "LICENSE-", ".gitignore"];

/// What a repo path named in a file stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reader {
    /// `include_str!`/`include_bytes!`: a build input of the package, as its own sources are.
    Built(usize),
    /// A path a package's code opens at run time (its host tests read it).
    Reads(usize),
    /// The image builder takes it into every image.
    Image,
    /// A scenario script (index into `Map::scripts`) reads it.
    Script(usize),
}

pub struct Map {
    graph: Graph,
    /// Registering files: (file, owning package, what it registers).
    regs: Vec<(String, Option<usize>, FileRegs)>,
    scripts: Vec<ScriptInfo>,
    readers: Vec<(String, Reader)>,
}

impl Map {
    /// The map of the tree at `root` with these files (repo-relative, sorted) and the workspaces' metadata.
    pub fn build(root: &Path, files: &[String], metas: &[(&'static str, String)]) -> Result<Map, String> {
        let graph = Graph::build(root, metas)?;
        let mut regs = Vec::new();
        let mut readers = Vec::new();
        for f in files.iter().filter(|f| f.ends_with(".rs")) {
            // A tracked file deleted in the worktree registers nothing and names nothing.
            let Some(text) = crate::util::read_or_absent(&root.join(f))? else { continue };
            let owner = graph.owner(f);
            let r = if KTEST_ROOTS.iter().any(|k| f.starts_with(k)) { ktests::scan(f, &text) } else { FileRegs::default() };
            if !r.regs.is_empty() || r.unread {
                regs.push((f.clone(), owner, r));
            }
            readers.extend(rs_readers(f, &text, owner, files));
        }
        let all: BTreeSet<String> = regs.iter().flat_map(|(_, _, r)| r.regs.iter().map(|g| g.name.clone())).collect();
        let names = Names::new(&all);
        let mut scripts = Vec::new();
        for (_, list) in crate::suite::find_scripts(root, false)? {
            for s in list {
                let info = scenarios::read(root, &s, &names, files)?;
                readers.extend(info.paths.iter().map(|p| (p.clone(), Reader::Script(scripts.len()))));
                scripts.push(info);
            }
        }
        Ok(Map { graph, regs, scripts, readers })
    }

    /// The map of the working tree: git's file list and every workspace's metadata.
    pub fn load(root: &Path) -> Result<Map, String> {
        let mut files = git_z_list(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"])?;
        files.sort();
        files.dedup();
        let metas = workspaces().iter().map(|&(ws, _)| graph::metadata(root, ws).map(|m| (ws, m))).collect::<Result<Vec<_>, _>>()?;
        Map::build(root, &files, &metas)
    }
}

/// The repo paths a Rust source names: in an `include_*!` line a build input, elsewhere (in a file that opens paths)
/// a run-time read; in the image builder's sources an image input.
fn rs_readers(file: &str, text: &str, owner: Option<usize>, files: &[String]) -> Vec<(String, Reader)> {
    let image = IMAGE_SOURCES.iter().any(|s| file.starts_with(s));
    let opens = ["CARGO_MANIFEST_DIR", ".join(\"", "Path::new(\""].iter().any(|m| text.contains(m));
    let mut v = Vec::new();
    for line in text.lines() {
        let built = line.contains("include_str!") || line.contains("include_bytes!");
        for p in literals::rs_literals(line).filter_map(|l| literals::repo_path(l, files)) {
            match (owner, built) {
                (Some(o), true) => v.push((p.clone(), Reader::Built(o))),
                (Some(o), false) if opens => v.push((p.clone(), Reader::Reads(o))),
                _ => {}
            }
            if image {
                v.push((p, Reader::Image));
            }
        }
    }
    v
}

/// One line of `affected`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Line {
    /// A ktest or a scenario.
    Test(TestId),
    /// Every host test of this package.
    Host(String),
    /// A file the map cannot place.
    Unknown(String),
    /// A document no test reads.
    Nothing(String),
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Line::Test(id) => write!(f, "{id}"),
            Line::Host(p) => write!(f, "host:{p}::"),
            Line::Unknown(file) => write!(f, "unknown: {file}, run the area's tests"),
            Line::Nothing(file) => write!(f, "none: {file} (no test reads it)"),
        }
    }
}

/// The lines for one change set (repo-relative paths), each once, sorted as they print.
pub fn affected(m: &Map, changed: &[String]) -> Result<Vec<Line>, String> {
    let mut c = Change::default();
    for f in changed {
        c.place(m, f);
    }
    let mut v: Vec<Line> = c.lines(m)?.into_iter().collect();
    v.sort_by_cached_key(Line::to_string);
    Ok(v)
}

/// What a change set reaches, gathered file by file before it becomes lines.
#[derive(Default)]
struct Change {
    /// The `unknown:` and `none:` lines.
    out: BTreeSet<Line>,
    /// Changed packages: what depends on them is reached through the graph.
    start: BTreeSet<usize>,
    /// Packages whose host tests read a changed file at run time (nothing that depends on them is rebuilt).
    tested_only: BTreeSet<usize>,
    /// Scripts (index into `Map::scripts`) that read a changed file.
    hit: BTreeSet<usize>,
    /// Every ktest and every scenario sees the change.
    every: bool,
    /// Every scenario sees the change (the user workspace's own files: every image carries its programs).
    all_scenarios: bool,
}

impl Change {
    fn place(&mut self, m: &Map, f: &str) {
        let mut placed = false;
        if EVERYTHING.iter().any(|e| top_level_match(f, e)) {
            self.every = true;
            placed = true;
        }
        for &(ws, _) in workspaces() {
            let in_ws = |e: &&str| if ws == "." { top_level_match(f, e) } else { f.strip_prefix(ws).and_then(|r| r.strip_prefix('/')).is_some_and(|r| top_level_match(r, e)) };
            if m.graph.owner(f).is_none() && WORKSPACE_FILES.iter().any(|e| in_ws(&e)) {
                self.start.extend(m.graph.members(ws));
                self.all_scenarios |= ws == "user";
                placed = true;
            }
        }
        if let Some(o) = m.graph.owner(f) {
            self.start.insert(o);
            placed = true;
        }
        for (_, r) in m.readers.iter().filter(|(p, _)| f.starts_with(p.as_str())) {
            match *r {
                Reader::Built(o) => drop(self.start.insert(o)),
                Reader::Reads(o) => drop(self.tested_only.insert(o)),
                Reader::Image => self.every = true,
                Reader::Script(i) => drop(self.hit.insert(i)),
            }
            placed = true;
        }
        placed |= test_folder_file(m, f, &mut self.hit);
        if !placed {
            let doc = DOCUMENTS.iter().any(|d| if d.ends_with('/') { f.starts_with(d) } else { !f.contains('/') && f.starts_with(d) });
            self.out.insert(if doc { Line::Nothing(f.to_string()) } else { Line::Unknown(f.to_string()) });
        }
    }

    fn lines(self, m: &Map) -> Result<BTreeSet<Line>, String> {
        let Change { mut out, start, tested_only, hit, every, all_scenarios } = self;
        let (built, mut tested) = m.graph.reach(&start);
        tested.extend(tested_only);
        out.extend(tested.iter().map(|&i| &m.graph.pkgs[i]).filter(|p| p.host_tested).map(|p| Line::Host(p.name.clone())));
        let names = ktest_lines(m, &built, every, &mut out)?;
        // Programs and packages a script names are what the change builds anew (a run-time read reaches host tests
        // only).
        let named: BTreeSet<&str> = built.iter().flat_map(|&i| std::iter::once(m.graph.pkgs[i].name.as_str()).chain(m.graph.pkgs[i].bins.iter().map(String::as_str))).collect();
        for (i, s) in m.scripts.iter().enumerate() {
            if every || all_scenarios || hit.contains(&i) || s.selects_any(&names) || s.names.iter().any(|n| named.contains(n.as_str())) {
                out.insert(scenario_line(&s.run)?);
            }
        }
        Ok(out)
    }
}

/// The `ktest:` lines (and the `scenario:` lines of their `Run` classes) of the registrations the built packages
/// and programs reach; the reached names, for the scripts' filters.
fn ktest_lines<'m>(m: &'m Map, built: &BTreeSet<usize>, every: bool, out: &mut BTreeSet<Line>) -> Result<BTreeSet<&'m str>, String> {
    let programs: BTreeSet<&str> = built.iter().flat_map(|&i| m.graph.pkgs[i].bins.iter().map(String::as_str)).collect();
    let mut names = BTreeSet::new();
    let mut runs = BTreeSet::new();
    for (file, owner, r) in &m.regs {
        let reached = every || owner.is_some_and(|o| built.contains(&o)) || r.bins.iter().any(|b| programs.contains(b.as_str()));
        if !reached {
            continue;
        }
        if r.unread {
            out.insert(Line::Unknown(file.clone()));
        }
        for g in &r.regs {
            names.insert(g.name.as_str());
            runs.extend(g.run.as_deref());
        }
    }
    // The scan takes only ktest-shaped names (stable::is_ktest_name), the identity's own rule.
    out.extend(names.iter().map(|n| Line::Test(TestId::Ktest(n.to_string()))));
    // `Run("gate/..")` is a boot of the gate's own table; its tests are the ktest lines.
    for r in runs.iter().filter(|r| !r.starts_with(crate::ledger::GATE_PREFIX)) {
        out.insert(scenario_line(r)?);
    }
    Ok(names)
}

/// A scenario's line from its `<folder>/<script>`: one that is no identity is an error with its name (the map read
/// it from a script's place or a `Run` class).
fn scenario_line(run: &str) -> Result<Line, String> {
    TestId::parse(&format!("scenario:{run}")).map(Line::Test)
}

/// `f` is the top-level file `e`, or lies below the top-level folder `e` (ending in `/`).
fn top_level_match(f: &str, e: &str) -> bool {
    if e.ends_with('/') { f.starts_with(e) } else { f == e }
}

/// A file below `host/tests/<folder>/`: the scripts that are it or source it; for another file (a helper, `ref/`,
/// a `.py`), the scripts of its folder that name it, or all of the folder's scripts when none does. A folder with
/// no scripts (host/tests/minipc) places nothing.
fn test_folder_file(m: &Map, f: &str, hit: &mut BTreeSet<usize>) -> bool {
    let Some((folder, inner)) = f.strip_prefix("host/tests/").and_then(|r| r.split_once('/')) else { return false };
    let users: Vec<usize> = m.scripts.iter().enumerate().filter(|(_, s)| s.files.iter().any(|x| x == f)).map(|(i, _)| i).collect();
    if !users.is_empty() {
        hit.extend(users);
        return true;
    }
    let mine: Vec<usize> = m.scripts.iter().enumerate().filter(|(_, s)| s.folder == folder).map(|(i, _)| i).collect();
    let word = inner.split('/').next().unwrap_or(inner);
    let stem = word.rsplit_once('.').map_or(word, |(a, _)| a);
    let naming: Vec<usize> = mine.iter().copied().filter(|&i| m.scripts[i].text.contains(stem)).collect();
    let chosen = if naming.is_empty() { mine } else { naming };
    let placed = !chosen.is_empty();
    hit.extend(chosen);
    placed
}

/// The files changed since `base`: the working tree against it (uncommitted edits count, a rename is its two names,
/// a deleted file counts), and the new files git does not ignore.
fn changed_since(root: &Path, base: &str) -> Result<Vec<String>, String> {
    verify_commit(root, base)?;
    let mut v = git_z_list(root, &["diff", "--name-only", "--no-renames", "-z", base, "--"])?;
    v.extend(untracked(root)?);
    v.sort();
    v.dedup();
    Ok(v)
}

/// `base` names a commit git knows.
pub(crate) fn verify_commit(root: &Path, base: &str) -> Result<(), String> {
    let commit = format!("{base}^{{commit}}");
    git_z_list(root, &["rev-parse", "--verify", "-q", &commit]).map(drop).map_err(|_| format!("git cannot resolve {base}"))
}

/// The files of the working tree git neither tracks nor ignores.
pub(crate) fn untracked(root: &Path) -> Result<Vec<String>, String> {
    git_z_list(root, &["ls-files", "-z", "--others", "--exclude-standard"])
}

pub fn cmd_affected(root: &Path, a: Args) -> Result<(), String> {
    let pos = a.positionals()?;
    let [base] = pos.as_slice() else { return Err("usage: cargo xtask affected <base>".into()) };
    let t = std::time::Instant::now();
    let changed = changed_since(root, base)?;
    let m = Map::load(root)?;
    let lines = affected(&m, &changed)?;
    for l in &lines {
        println!("{l}");
    }
    eprintln!(
        "affected: {} line(s) for {} changed file(s) since {base} in {} ms; a floor, not a ceiling: the gate still runs every test",
        lines.len(),
        changed.len(),
        t.elapsed().as_millis()
    );
    Ok(())
}

#[cfg(test)]
mod tests;
