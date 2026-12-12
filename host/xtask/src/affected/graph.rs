//! The packages of the repo's Cargo workspaces and their path dependencies, from `cargo metadata --no-deps`
//! (offline, locked: no network, no writes).
use crate::abi_diff::Json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

/// The workspaces with no host tests in the gate: abi-tests/rust's programs and files still belong to it.
const UNTESTED_WORKSPACES: &[&str] = &["user/abi-tests/rust"];

/// The repo's workspaces, and whether the gate runs their members' host tests: the folders of the gate's host steps
/// (suite/host_steps.rs `HOST_STEPS`, the one table), then the untested ones. A tested workspace counts whole: the
/// user workspace's `-p` list is the host step's, and a member it leaves out is printed too.
pub fn workspaces() -> &'static [(&'static str, bool)] {
    static WS: std::sync::OnceLock<Vec<(&'static str, bool)>> = std::sync::OnceLock::new();
    WS.get_or_init(|| {
        let mut v: Vec<(&'static str, bool)> = Vec::new();
        for h in crate::suite::host_steps::HOST_STEPS {
            if !v.iter().any(|(w, _)| *w == h.dir) {
                v.push((h.dir, true));
            }
        }
        v.extend(UNTESTED_WORKSPACES.iter().map(|w| (*w, false)));
        v
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Normal,
    Dev,
    Build,
}

#[derive(Debug)]
pub struct Pkg {
    pub name: String,
    /// Repo-relative, no trailing slash.
    pub dir: String,
    /// The workspace it is a member of (a `workspaces()` entry).
    pub ws: &'static str,
    pub host_tested: bool,
    /// Its binary targets: the programs an image gets from it.
    pub bins: Vec<String>,
    deps: Vec<(String, Kind)>,
}

#[derive(Debug, Default)]
pub struct Graph {
    pub pkgs: Vec<Pkg>,
    /// Package index -> (dependent index, edge kind).
    rev: Vec<Vec<(usize, Kind)>>,
}

/// One workspace's `cargo metadata --format-version 1 --no-deps` output.
pub fn metadata(root: &Path, ws: &str) -> Result<String, String> {
    // The root's pinned nightly comes from the cargo that runs xtask; the user workspaces have their own toolchain
    // file, which RUSTUP_TOOLCHAIN would override (as image.rs builds them). A toolchain file naming a toolchain
    // that is not installed must fail here: rustup would otherwise download it (no downloads, Georg 26.11.).
    let mut c = if ws == "." { crate::util::cargo(root) } else { Command::new("cargo") };
    c.current_dir(root.join(ws)).env_remove("CARGO_TARGET_DIR").env_remove("RUSTUP_TOOLCHAIN").env("RUSTUP_AUTO_INSTALL", "0");
    c.args(["metadata", "--format-version", "1", "--no-deps", "--offline", "--locked"]);
    let o = c.output().map_err(|e| format!("cargo metadata in {ws}: cannot start: {e}"))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        return Err(format!("cargo metadata in {ws} failed ({}): {}", o.status, err.trim()));
    }
    String::from_utf8(o.stdout).map_err(|e| format!("cargo metadata in {ws}: not UTF-8: {e}"))
}

fn rel(root: &str, abs: &str, what: &str) -> Result<String, String> {
    let r = abs.strip_prefix(root).and_then(|r| r.strip_prefix('/').or((r.is_empty()).then_some(r)));
    r.map(String::from).ok_or_else(|| format!("{what} {abs} lies outside the repo {root}"))
}

impl Graph {
    /// The graph of every workspace's metadata, `(workspace, json)`. A package listed twice, a path dependency
    /// outside the repo or a shape cargo does not write is an error: the map would be wrong without a word.
    pub fn build(root: &Path, metas: &[(&'static str, String)]) -> Result<Graph, String> {
        let root_s = root.to_string_lossy();
        let mut pkgs: Vec<Pkg> = Vec::new();
        for (ws, text) in metas {
            let bad = |what: &str| format!("cargo metadata of {ws}: {what}");
            let j = Json::parse(text).map_err(|e| bad(&e))?;
            let tested = workspaces().iter().find(|(w, _)| w == ws).ok_or_else(|| bad("not a known workspace"))?.1;
            for p in arr(&j, "packages").map_err(|e| bad(&e))? {
                let s = |k: &str| p.get(k).and_then(Json::as_str).ok_or_else(|| bad(&format!("a package without {k}")));
                let (name, manifest) = (s("name")?.to_string(), s("manifest_path")?);
                let dir = rel(&root_s, manifest.strip_suffix("/Cargo.toml").ok_or_else(|| bad("a manifest not named Cargo.toml"))?, "package")?;
                let mut deps = Vec::new();
                for d in arr(p, "dependencies").map_err(|e| bad(&e))? {
                    let Some(path) = d.get("path").and_then(Json::as_str) else { continue };
                    let kind = match d.get("kind") {
                        None | Some(Json::Null) => Kind::Normal,
                        Some(k) if k.as_str() == Some("dev") => Kind::Dev,
                        Some(k) if k.as_str() == Some("build") => Kind::Build,
                        Some(k) => return Err(bad(&format!("dependency kind {k:?}"))),
                    };
                    deps.push((rel(&root_s, path, "path dependency")?, kind));
                }
                let mut bins = Vec::new();
                for t in arr(p, "targets").map_err(|e| bad(&e))? {
                    if arr(t, "kind").map_err(|e| bad(&e))?.iter().any(|k| k.as_str() == Some("bin")) {
                        bins.push(t.get("name").and_then(Json::as_str).ok_or_else(|| bad("a target without name"))?.to_string());
                    }
                }
                pkgs.push(Pkg { name, dir, ws, host_tested: tested, bins, deps });
            }
        }
        pkgs.sort_by(|a, b| a.dir.cmp(&b.dir));
        if let Some(w) = pkgs.windows(2).find(|w| w[0].dir == w[1].dir) {
            return Err(format!("the package in {} is in two workspaces", w[0].dir));
        }
        let at: BTreeMap<&str, usize> = pkgs.iter().enumerate().map(|(i, p)| (p.dir.as_str(), i)).collect();
        let mut rev = vec![Vec::new(); pkgs.len()];
        for (i, p) in pkgs.iter().enumerate() {
            for (d, k) in &p.deps {
                // A path dependency that is a member of no listed workspace has no package here: the files below
                // it then belong to no package and are printed as unknown.
                if let Some(&j) = at.get(d.as_str()) {
                    rev[j].push((i, *k));
                }
            }
        }
        Ok(Graph { pkgs, rev })
    }

    /// The package whose folder holds `file` (the deepest one).
    pub fn owner(&self, file: &str) -> Option<usize> {
        let under = |d: &str| file.strip_prefix(d).is_some_and(|r| r.starts_with('/'));
        self.pkgs.iter().enumerate().filter(|(_, p)| under(&p.dir)).max_by_key(|(_, p)| p.dir.len()).map(|(i, _)| i)
    }

    /// The members of one workspace.
    pub fn members<'a>(&'a self, ws: &'a str) -> impl Iterator<Item = usize> + 'a {
        self.pkgs.iter().enumerate().filter(move |(_, p)| p.ws == ws).map(|(i, _)| i)
    }

    /// What a change of `start` reaches: `built`, every package whose build output changes (the packages and their
    /// dependents over normal and build edges: the kernel's crates, the programs); `tested`, every package whose host
    /// tests link one of those (`built` and their direct dev-dependents: a dev edge does not pass on).
    pub fn reach(&self, start: &BTreeSet<usize>) -> (BTreeSet<usize>, BTreeSet<usize>) {
        let mut built = start.clone();
        let mut todo: Vec<usize> = start.iter().copied().collect();
        while let Some(i) = todo.pop() {
            for &(j, k) in &self.rev[i] {
                if k != Kind::Dev && built.insert(j) {
                    todo.push(j);
                }
            }
        }
        let mut tested = built.clone();
        for &i in &built {
            tested.extend(self.rev[i].iter().filter(|(_, k)| *k == Kind::Dev).map(|(j, _)| *j));
        }
        (built, tested)
    }
}

fn arr<'a>(j: &'a Json, k: &str) -> Result<&'a [Json], String> {
    match j.get(k) {
        Some(Json::Arr(v)) => Ok(v),
        _ => Err(format!("no list {k}")),
    }
}
