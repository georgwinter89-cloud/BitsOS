//! The host tests of the tree as the gate's `cargo test` steps list them (`-- --list`, with the nightly's JSON form
//! that names each test's source line), each with its proves line: the first line of the doc comment above the test
//! function (a doc test: of the doc block it stands in). The listing builds every test binary the step builds; its
//! output stays in `<target>/xtask/register/<step>.txt`. And the packages with tests that no step runs.
use super::doc::{doc_first, fn_name};
use super::id::TestId;
use super::libtest::{Seen, Tracker};
use super::scan_ktest::rs_files;
use crate::abi_diff::Json;
use crate::suite::host_steps::{Covers, HOST_STEPS, HostStep};
use crate::util::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct HostTest {
    pub id: TestId,
    pub step: &'static str,
    pub source: Option<(PathBuf, usize)>,
    /// `#[ignore]`, with its message (empty when it gives none).
    pub ignored: Option<String>,
    pub proves: Option<String>,
    pub judges_time: bool,
}

/// The source files read for the doc lines, each once.
#[derive(Default)]
pub struct Sources(BTreeMap<PathBuf, Option<Vec<String>>>);

impl Sources {
    fn lines(&mut self, p: &Path) -> Option<&Vec<String>> {
        self.0
            .entry(p.to_path_buf())
            .or_insert_with(|| report(std::fs::read_to_string(p), || format!("register: cannot read {}", p.display())).map(|t| t.lines().map(String::from).collect()))
            .as_ref()
    }
}

/// The command that lists a step's tests (the step's own command, nothing run).
fn list_args(nightly: bool) -> Vec<&'static str> {
    if nightly { vec!["--", "--list", "--format", "json", "-Zunstable-options"] } else { vec!["--", "--list"] }
}

/// A step's listing as read: the tests, and every listed test that could not be named (red in the lint: the
/// register would miss a test the gate runs).
#[derive(Debug, Default)]
pub struct Listing {
    pub tests: Vec<HostTest>,
    pub lost: Vec<String>,
}

/// Reads one step's listing: the JSON form names each test's source; the plain form only its name.
pub fn parse_listing(text: &str, step: &HostStep, dir: &Path) -> Listing {
    let mut tr = Tracker::new(step.one_crate);
    let mut out = Listing::default();
    for l in text.lines() {
        if matches!(tr.line(l), Some(Seen::Binary)) {
            continue;
        }
        let (name, ignored, source) = if l.trim_start().starts_with("{ \"type\": \"test\"") {
            let j = match Json::parse(l) {
                Ok(j) => j,
                Err(e) => {
                    out.lost.push(format!("{}: a listing line that does not read ({e}): {l}", step.name));
                    continue;
                }
            };
            let Some(name) = j.get("name").and_then(Json::as_str) else {
                out.lost.push(format!("{}: a listed test without a name: {l}", step.name));
                continue;
            };
            let ignored = matches!(j.get("ignore"), Some(Json::Bool(true))).then(|| j.get("ignore_message").and_then(Json::as_str).unwrap_or("").to_string());
            let src = j.get("source_path").and_then(Json::as_str).zip(match j.get("start_line") {
                Some(Json::Num(n)) => Some(*n as usize),
                _ => None,
            });
            (name.to_string(), ignored, src.map(|(p, n)| (dir.join(p), n)))
        } else if let Some(name) = l.strip_suffix(": test") {
            (name.to_string(), None, None)
        } else {
            continue;
        };
        match tr.id_of(&name) {
            Ok(id) => out.tests.push(HostTest { id, step: step.name, source, ignored, proves: None, judges_time: false }),
            Err((t, p)) => out.lost.push(format!("{}: test {p} of {} has no crate", step.name, t.as_deref().unwrap_or("no binary"))),
        }
    }
    out
}

/// Fills in the proves lines; a test without a source line (the plain listing) is looked for by its function's name
/// in the step's folder, and only a single hit counts.
pub fn add_proves(tests: &mut [HostTest], dir: &Path, src: &mut Sources) -> Result<(), String> {
    let mut by_name: Option<BTreeMap<String, Vec<(PathBuf, usize)>>> = None;
    for t in tests.iter_mut() {
        let TestId::Host { target, path, .. } = &t.id else { continue };
        let doc = target.starts_with("doc:");
        if t.source.is_none() && !doc {
            let idx = match &mut by_name {
                Some(i) => i,
                None => by_name.insert(fn_index(dir, src)?),
            };
            let leaf = path.rsplit("::").next().unwrap_or(path);
            if let Some([one]) = idx.get(leaf).map(Vec::as_slice) {
                t.source = Some((one.0.clone(), one.1 + 1));
            }
        }
        let Some((file, line)) = &t.source else { continue };
        if let Some(lines) = src.lines(file) {
            (t.proves, t.judges_time) = doc_first(lines, line.saturating_sub(1), doc);
        }
    }
    Ok(())
}

/// `fn <name>` lines of every source below `dir` (0-based).
fn fn_index(dir: &Path, src: &mut Sources) -> Result<BTreeMap<String, Vec<(PathBuf, usize)>>, String> {
    let mut m: BTreeMap<String, Vec<(PathBuf, usize)>> = BTreeMap::new();
    for f in rs_files(&[dir.to_path_buf()])? {
        let Some(lines) = src.lines(&f) else { continue };
        for (i, l) in lines.iter().enumerate() {
            if let Some(n) = fn_name(l) {
                m.entry(n.to_string()).or_default().push((f.clone(), i));
            }
        }
    }
    Ok(m)
}

/// Runs one step's listing; a listing that fails is an error (the register would miss its tests).
pub fn list_step(root: &Path, hs: &HostStep) -> Result<Listing, String> {
    let dir = xdir(root).join("register");
    std::fs::create_dir_all(&dir).map_err(|e| format!("register: {}: {e}", dir.display()))?;
    let file = dir.join(format!("{}.txt", hs.name.replace(|c: char| !c.is_ascii_alphanumeric(), "-")));
    let mut c = (hs.mk)(root);
    c.args(list_args(hs.nightly(root)));
    eprintln!("xtask: register: listing {} (builds what it tests) into {}", hs.name, file.display());
    let f = std::fs::File::create(&file).map_err(|e| format!("register: {}: {e}", file.display()))?;
    let g = f.try_clone().map_err(|e| format!("register: {}: {e}", file.display()))?;
    let st = c.stdout(f).stderr(g).status().map_err(|e| format!("register: {}: cannot start: {e}", hs.name))?;
    if !st.success() {
        return Err(format!("register: listing {} failed ({st}), see {}", hs.name, file.display()));
    }
    let text = std::fs::read_to_string(&file).map_err(|e| format!("register: {}: {e}", file.display()))?;
    Ok(parse_listing(&text, hs, &root.join(hs.dir)))
}

/// Every host test of every step, with proves lines.
pub fn scan(root: &Path) -> Result<Listing, String> {
    let mut src = Sources::default();
    let mut all = Listing::default();
    for hs in HOST_STEPS {
        let mut l = list_step(root, hs)?;
        add_proves(&mut l.tests, &root.join(hs.dir), &mut src)?;
        all.tests.extend(l.tests);
        all.lost.extend(l.lost);
    }
    Ok(all)
}

/// The quoted words of `key = [ ... ]` in a manifest.
fn array(toml: &str, key: &str) -> Vec<String> {
    let Some(at) = toml.lines().position(|l| l.trim_start().starts_with(key) && l.contains('=')) else { return vec![] };
    let rest: String = toml.lines().skip(at).collect::<Vec<_>>().join("\n");
    let Some(open) = rest.find('[') else { return vec![] };
    let close = rest[open..].find(']').map_or(rest.len(), |i| open + i);
    rest[open + 1..close].split('"').skip(1).step_by(2).map(String::from).collect()
}

/// A package's name from its manifest's `[package]` table.
fn package_name(toml: &str) -> Option<String> {
    let at = toml.find("[package]")?;
    let body = &toml[at + 9..];
    let body = &body[..body.find("\n[").unwrap_or(body.len())];
    body.lines().find_map(|l| l.trim().strip_prefix("name")?.trim().strip_prefix('=')?.trim().strip_prefix('"')?.split('"').next().map(String::from))
}

/// The packages each step runs: (workspace folder, package name).
fn covered(root: &Path) -> Result<BTreeSet<(String, String)>, String> {
    let mut out = BTreeSet::new();
    for hs in HOST_STEPS {
        let toml = std::fs::read_to_string(root.join(hs.dir).join("Cargo.toml")).map_err(|e| format!("register: {}/Cargo.toml: {e}", hs.dir))?;
        let members = array(&toml, "members");
        let pkgs: Vec<String> = if members.is_empty() {
            package_name(&toml).into_iter().collect()
        } else {
            let mut v = Vec::new();
            for m in members {
                let p = root.join(hs.dir).join(&m).join("Cargo.toml");
                let t = std::fs::read_to_string(&p).map_err(|e| format!("register: {}: {e}", p.display()))?;
                v.extend(package_name(&t));
            }
            v
        };
        for p in pkgs {
            let ran = match &hs.covers {
                Covers::WorkspaceBut(but) => !but.contains(&p.as_str()),
                Covers::Packages(only) => only.contains(&p.as_str()),
            };
            if ran {
                out.insert((hs.dir.to_string(), p));
            }
        }
    }
    Ok(out)
}

/// Folders a package search never enters: build trees, the reference sources, stages.
const NOT_SOURCES: &[&str] = &["target", "build", "out", "ref", "vendor", ".git", "sysroot"];

/// Every package of the tree with `#[test]` lines (how many) that no gate step runs, by name.
pub fn uncovered(root: &Path) -> Result<Vec<(String, PathBuf, usize)>, String> {
    let ran: BTreeSet<String> = covered(root)?.into_iter().map(|(_, p)| p).collect();
    let mut out = Vec::new();
    let mut todo: Vec<PathBuf> = ["crates", "user", "host", "boot", "kernel"].iter().map(|d| root.join(d)).collect();
    while let Some(d) = todo.pop() {
        let manifest = d.join("Cargo.toml");
        if let Some(t) = read_or_absent(&manifest)?
            && let Some(name) = package_name(&t)
            && !ran.contains(&name)
        {
            let n = test_lines(&d)?;
            if n > 0 {
                out.push((name, d.strip_prefix(root).unwrap_or(&d).to_path_buf(), n));
            }
        }
        for e in list_dir_if_there(&d)?.unwrap_or_default() {
            let n = e.file_name();
            if e.path().is_dir() && !NOT_SOURCES.iter().any(|x| n == *x) {
                todo.push(e.path());
            }
        }
    }
    out.sort();
    Ok(out)
}

/// `#[test]` lines in the package at `dir`, not counting packages inside it.
fn test_lines(dir: &Path) -> Result<usize, String> {
    let mut n = 0;
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in list_dir_if_there(&d)?.unwrap_or_default() {
            let p = e.path();
            if p.is_dir() {
                if !NOT_SOURCES.iter().any(|x| e.file_name() == *x) && !p.join("Cargo.toml").is_file() {
                    todo.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "rs") {
                let t = std::fs::read_to_string(&p).map_err(|e| format!("register: {}: {e}", p.display()))?;
                n += t.lines().filter(|l| l.trim_start().starts_with("#[test]")).count();
            }
        }
    }
    Ok(n)
}

#[cfg(test)]
#[path = "scan_host_tests.rs"]
mod tests;
