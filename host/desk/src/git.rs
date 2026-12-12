//! The few git questions the verdict asks, each a plain `git` call in the repository of the current directory.

use std::process::Command;

fn git(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git").args(["-c", "core.quotePath=false"]).args(args).output().map_err(|e| format!("git {}: {e}", args.join(" ")))
}

fn text(args: &[&str]) -> Result<String, String> {
    let out = git(args)?;
    if !out.status.success() {
        return Err(format!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("git {}: the output is not UTF-8", args.join(" ")))
}

/// The full hash of `rev`, or `None` when it names no commit here.
pub fn commit(rev: &str) -> Result<Option<String>, String> {
    let spec = format!("{rev}^{{commit}}");
    let out = git(&["rev-parse", "--verify", "--quiet", &spec])?;
    Ok(out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()))
}

pub fn is_ancestor(a: &str, b: &str) -> Result<bool, String> {
    let out = git(&["merge-base", "--is-ancestor", a, b])?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!("git merge-base --is-ancestor failed: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// `(status letter, path)` of every file that differs, renames split into a delete and an add.
pub fn changed(base: &str, head: &str) -> Result<Vec<(char, String)>, String> {
    let out = text(&["diff", "--name-status", "-z", "--no-renames", base, head])?;
    let mut parts = out.split('\0').filter(|p| !p.is_empty());
    let mut v = Vec::new();
    while let Some(status) = parts.next() {
        let path = parts.next().ok_or_else(|| format!("git diff --name-status: no path after {status:?}"))?;
        let letter = status.chars().next().ok_or("git diff --name-status: an empty status")?;
        v.push((letter, path.to_string()));
    }
    Ok(v)
}

/// The `-U0` diff of one file.
pub fn diff(base: &str, head: &str, path: &str) -> Result<String, String> {
    text(&["diff", "-U0", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", base, head, "--", path])
}

/// The file at `rev`, or `None` when it does not exist there.
pub fn show(rev: &str, path: &str) -> Result<Option<String>, String> {
    let spec = format!("{rev}:{path}");
    let out = git(&["cat-file", "-e", &spec])?;
    if !out.status.success() {
        return Ok(None);
    }
    text(&["show", &spec]).map(Some)
}
