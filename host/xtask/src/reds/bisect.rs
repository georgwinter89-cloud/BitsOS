//! The second step, only for a new red that is red alone 3 of 3: which lane's merge made it red. One git worktree of
//! its own (`<target>/xtask/reds/bisect`, kept for the next search so its builds stay warm; never the integration
//! worktree's checkout) tries the base, then the tip without each lane's merge commit (`git revert -m 1`), and runs
//! the test there alone once. A lane is named when the test is green without it; a revert that conflicts or a build
//! that fails is said as such, never guessed.
use std::path::{Path, PathBuf};
use std::process::Command;

/// The untracked prebuilt trees a fresh worktree needs (a wave's lane text names them), copied from the tree that
/// runs `reds` when the worktree is made.
pub const PREBUILT: &[&str] = &[
    "user/sysroot/out",
    "user/ports/bubblewrap/build",
    "user/ports/bubblewrap/out",
    "user/ports/busybox/build",
    "user/ports/busybox/out",
    "user/ports/llama-cpp/build",
    "user/ports/llama-cpp/out",
    "user/ports/wine-wayland/out",
    "target/xtask/pkg/stick",
    "target/xtask/pkg/bin",
    "target/xtask/pkg/locale",
];

/// One merge of a lane into the integration branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Merge {
    pub commit: String,
    pub lane: String,
}

/// A test's run in one tree.
#[derive(Clone, Debug, PartialEq)]
pub enum Try {
    Green,
    Red,
    BuildFailed(String),
    NotRun(String),
    /// The lane's merge does not revert cleanly on the tip.
    Conflicts,
}

/// What the search found.
#[derive(Clone, Debug, PartialEq)]
pub struct Search {
    pub base: Try,
    pub lanes: Vec<(String, Try)>,
}

impl Search {
    /// The lanes without whose merge the test is green.
    pub fn guilty(&self) -> Vec<&str> {
        self.lanes.iter().filter(|(_, t)| *t == Try::Green).map(|(l, _)| l.as_str()).collect()
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(format!("git {}: {} {}", args.join(" "), out.status, String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// The lane of a merge's subject: `Merge lane/KS-w53 into int/w53` is KS; another subject names its branch.
pub fn lane_of(subject: &str) -> String {
    let rest = subject.strip_prefix("Merge ").unwrap_or(subject);
    let rest = rest.strip_prefix("branch ").unwrap_or(rest);
    let branch = rest.split_whitespace().next().unwrap_or(rest).trim_matches(|c| c == '\'' || c == '"' || c == ':');
    match branch.strip_prefix("lane/") {
        Some(l) => l.split_once("-w").map_or(l, |(code, _)| code).to_string(),
        None => branch.to_string(),
    }
}

/// The lanes' merges on the first-parent line from `base` to `tip`, oldest first.
pub fn merges(repo: &Path, base: &str, tip: &str) -> Result<Vec<Merge>, String> {
    let log = git(repo, &["log", "--first-parent", "--merges", "--reverse", "--format=%H%x09%s", &format!("{base}..{tip}")])?;
    Ok(log
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(c, s)| Merge { commit: c.to_string(), lane: lane_of(s) })
        .collect())
}

/// The worktree of the search, made at `tip` with the prebuilt trees of `src` when it is not there yet.
pub fn worktree(repo: &Path, dir: &Path, tip: &str, src: &Path) -> Result<PathBuf, String> {
    if dir.join(".git").exists() {
        return Ok(dir.to_path_buf());
    }
    if let Some(p) = dir.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    git(repo, &["worktree", "add", "--detach", &dir.to_string_lossy(), tip])?;
    for p in PREBUILT {
        let from = src.join(p);
        if from.exists() {
            let to = dir.join(p);
            std::fs::create_dir_all(to.parent().expect("a path below the tree")).map_err(|e| format!("{}: {e}", to.display()))?;
            let st = Command::new("cp").arg("-a").arg(&from).arg(&to).status().map_err(|e| format!("cp: {e}"))?;
            if !st.success() {
                return Err(format!("cp -a {} {}: {st}", from.display(), to.display()));
            }
        }
    }
    Ok(dir.to_path_buf())
}

/// What the search's worktree `dir` holds on the disk and the line that removes it: it keeps the prebuilt trees and a
/// target folder of its own, and nothing removes it but that line.
pub fn footprint(repo: &Path, dir: &Path) -> String {
    let remove = format!("git -C {} worktree remove --force {}", repo.display(), dir.display());
    let size = match Command::new("du").arg("-sh").arg(dir).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap_or("?").to_string(),
        Ok(o) => format!("unbekannt (du: {} {})", o.status, String::from_utf8_lossy(&o.stderr).trim()),
        Err(e) => format!("unbekannt (du startet nicht: {e})"),
    };
    format!("der Suchbaum {} belegt {size}; entfernen: {remove}", dir.display())
}

/// Whether the disk of the search's worktree `dir` has room for the next search: a build there takes about what the
/// target folder of the tree that runs `reds` holds (`target`, measured now, less the worktree inside it), less what
/// the worktree holds already. Too little is an error with both numbers: the search would fill the disk.
pub fn room(target: &Path, dir: &Path) -> Result<(), String> {
    let held = if dir.exists() { du_bytes(dir)? } else { 0 };
    // The worktree lies inside the target folder: out of the target's count once, and once as what it holds.
    let need = du_bytes(target)?.saturating_sub(held.saturating_mul(2));
    let at = dir.ancestors().find(|a| a.exists()).ok_or_else(|| format!("{}: no folder of its path is there", dir.display()))?;
    enough(need, df_avail(at)?, at)
}

/// `need` bytes against `free` bytes on the disk of `at`.
pub fn enough(need: u64, free: u64, at: &Path) -> Result<(), String> {
    const GB: u64 = 1 << 30;
    if free >= need {
        return Ok(());
    }
    Err(format!("auf der Platte von {} sind {} GB frei, eine Suche braucht etwa {} GB (so viel hält der target-Ordner dieses Baums)", at.display(), free / GB, need.div_ceil(GB)))
}

fn du_bytes(p: &Path) -> Result<u64, String> {
    let o = Command::new("du").arg("-sb").arg(p).output().map_err(|e| format!("du startet nicht: {e}"))?;
    let text = String::from_utf8_lossy(&o.stdout);
    match text.split_whitespace().next().map(str::parse::<u64>) {
        Some(Ok(n)) if o.status.success() => Ok(n),
        _ => Err(format!("du -sb {}: {} {}", p.display(), o.status, String::from_utf8_lossy(&o.stderr).trim())),
    }
}

fn df_avail(p: &Path) -> Result<u64, String> {
    let o = Command::new("df").args(["--output=avail", "-B1"]).arg(p).output().map_err(|e| format!("df startet nicht: {e}"))?;
    let text = String::from_utf8_lossy(&o.stdout);
    match text.lines().nth(1).map(|l| l.trim().parse::<u64>()) {
        Some(Ok(n)) if o.status.success() => Ok(n),
        _ => Err(format!("df {}: {} {}", p.display(), o.status, String::from_utf8_lossy(&o.stderr).trim())),
    }
}

/// The worktree at `rev`, tracked files as there (untracked ones stay: the prebuilt trees, the target folder).
fn checkout(dir: &Path, rev: &str) -> Result<(), String> {
    git(dir, &["reset", "--hard", "-q"])?;
    git(dir, &["checkout", "-q", "--detach", rev])?;
    Ok(())
}

/// Tries the base, then the tip without each merge; `run` builds and runs the test in the tree once.
pub fn search(dir: &Path, base: &str, tip: &str, merges: &[Merge], run: &mut dyn FnMut(&Path) -> Try) -> Result<Search, String> {
    checkout(dir, base)?;
    let base_try = run(dir);
    let mut lanes = Vec::new();
    if base_try == Try::Green {
        for m in merges {
            checkout(dir, tip)?;
            let t = match git(dir, &["revert", "-m", "1", "--no-commit", &m.commit]) {
                Ok(_) => run(dir),
                // Only a revert that left conflicted files is a conflict; any other failure ends the search.
                Err(e) if git(dir, &["diff", "--name-only", "--diff-filter=U"])?.is_empty() => return Err(e),
                Err(_) => {
                    git(dir, &["revert", "--abort"])?;
                    Try::Conflicts
                }
            };
            lanes.push((m.lane.clone(), t));
        }
    }
    checkout(dir, tip)?;
    Ok(Search { base: base_try, lanes })
}

#[cfg(test)]
#[path = "bisect_tests.rs"]
mod tests;
