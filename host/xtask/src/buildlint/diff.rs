//! What is new against the base: each changed file's text now, the numbers of its added lines and its line count at
//! the base. The working tree counts (uncommitted edits too), and so do the files git neither tracks nor ignores
//! (every line of those is new).

use crate::util::*;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

#[derive(Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub text: String,
    /// 1-based numbers of the lines that are new or changed.
    pub added: BTreeSet<usize>,
    /// Lines at the base (0 for a new file).
    pub base_lines: usize,
}

/// One file's part of `git diff -U0`: its new path (None when it was deleted or is binary), added line numbers and
/// the count of removed lines.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub path: Option<String>,
    pub added: BTreeSet<usize>,
    pub removed: usize,
}

/// Reads `git diff -U0 --no-renames` output. A path git had to quote (a control character, a quote or a backslash in
/// it) is an error: the lint would not know the file.
pub fn parse(diff: &str) -> Result<Vec<FileDiff>, String> {
    let mut out: Vec<FileDiff> = Vec::new();
    let mut in_hunk = false;
    for l in diff.lines() {
        if l.starts_with("diff --git ") {
            out.push(FileDiff::default());
            in_hunk = false;
            continue;
        }
        let Some(cur) = out.last_mut() else { return Err(format!("diff: a line before the first file: {l}")) };
        if !in_hunk {
            if let Some(p) = l.strip_prefix("+++ ") {
                if p.starts_with('"') {
                    return Err(format!("diff: a path git quotes is not read: {p}"));
                }
                cur.path = p.strip_prefix("b/").map(String::from);
            } else if l.starts_with("Binary files ") {
                cur.path = None;
            }
        }
        if let Some(h) = l.strip_prefix("@@ ") {
            in_hunk = true;
            let (from, n) = hunk_new(h).ok_or_else(|| format!("diff: a hunk head that cannot be read: {l}"))?;
            cur.added.extend(from..from + n);
        } else if in_hunk && l.starts_with('-') {
            cur.removed += 1;
        }
    }
    Ok(out)
}

/// `-a,b +c,d @@ ...` -> (c, d); `+c` alone means one line.
fn hunk_new(h: &str) -> Option<(usize, usize)> {
    let plus = h.split_whitespace().find(|w| w.starts_with('+'))?;
    let (c, d) = plus[1..].split_once(',').unwrap_or((&plus[1..], "1"));
    Some((c.parse().ok()?, d.parse().ok()?))
}

/// The changes since `base` of the files `wanted` takes (by path).
pub fn changes(root: &Path, base: &str, wanted: impl Fn(&str) -> bool) -> Result<Vec<Change>, String> {
    crate::affected::verify_commit(root, base)?;
    let o = Command::new("git")
        .current_dir(root)
        .args(["-c", "core.quotePath=false", "diff", "-U0", "--no-renames", "--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/", base, "--"])
        .output()
        .map_err(|e| format!("git diff: cannot start: {e}"))?;
    if !o.status.success() {
        return Err(format!("git diff {base} failed ({}): {}", o.status, String::from_utf8_lossy(&o.stderr).trim()));
    }
    let mut out = Vec::new();
    for f in parse(&String::from_utf8_lossy(&o.stdout))? {
        let Some(path) = f.path.filter(|p| wanted(p)) else { continue };
        let Some(text) = read_or_absent(&root.join(&path))? else { continue };
        let now = text.lines().count();
        let base_lines = (now + f.removed).checked_sub(f.added.len()).ok_or_else(|| format!("diff: {path} adds more lines than it has"))?;
        out.push(Change { path, text, added: f.added, base_lines });
    }
    for path in crate::affected::untracked(root)?.into_iter().filter(|p| wanted(p)) {
        let Some(text) = read_or_absent(&root.join(&path))? else { continue };
        let added = (1..=text.lines().count()).collect();
        out.push(Change { path, text, added, base_lines: 0 });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}
