//! The gate step "build rules": the classes of `plan/workflows/build-rules.md` and of the test rules that a tool can
//! see, checked on the code that is new against the base (Georg 27.11.2026, wave 61). Old code is not judged: the
//! lints read the lines the branch added or changed, and a file's size against its size at the base.
//!
//! | lint | rule | red when |
//! |---|---|---|
//! | size | build rule 7 | a source file has more than 800 lines and more than at the base |
//! | swallow | build rule 6 | a new line outside the tests holds `let _ =` or ends a statement on `.ok();` |
//! | ignore | test rule (host/tests/README.md) | a new `#[ignore]` whose test no scenario of host/tests names |
//! | skip | test rule (Georg 30.10.) | a new line of a host/tests script prints `SKIP` |
//! | safety | CONTRACTS section 2 | a new `unsafe` block, fn, impl, trait or extern block without `SAFETY` on it or in the comments above |
//!
//! The base: `--base REV` of `cargo xtask precheck`, `test-host` or `test`, else `git merge-base HEAD main` (on main
//! itself nothing is new). The real cases a lint cannot tell from a mistake are lines of `ALLOW_FILE`, each with its
//! reason.

pub mod allow;
pub mod diff;
pub mod lints;
pub mod source;

use crate::util::*;
use std::path::Path;
use std::sync::OnceLock;

pub const ALLOW_FILE: &str = "host/tests/build-rules-allow.txt";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lint {
    Size,
    Swallow,
    Ignore,
    Skip,
    Safety,
}

impl Lint {
    const ALL: [Lint; 5] = [Lint::Size, Lint::Swallow, Lint::Ignore, Lint::Skip, Lint::Safety];

    pub fn word(self) -> &'static str {
        match self {
            Lint::Size => "size",
            Lint::Swallow => "swallow",
            Lint::Ignore => "ignore",
            Lint::Skip => "skip",
            Lint::Safety => "safety",
        }
    }

    pub fn from_word(w: &str) -> Option<Lint> {
        Lint::ALL.into_iter().find(|l| l.word() == w)
    }

    pub fn words() -> String {
        Lint::ALL.map(Lint::word).join(", ")
    }

    /// The rule a finding names.
    pub fn rule(self) -> &'static str {
        match self {
            Lint::Size => "build rule 7",
            Lint::Swallow => "build rule 6",
            Lint::Ignore | Lint::Skip => "test rule",
            Lint::Safety => "CONTRACTS 2",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub lint: Lint,
    pub path: String,
    pub line: usize,
    pub what: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} ({}) {}:{}: {}", self.lint.rule(), self.lint.word(), self.path, self.line, self.what)
    }
}

/// The base a command was given (`--base REV`); set once, before the steps run.
static BASE: OnceLock<String> = OnceLock::new();

/// Takes `--base REV` off a command's arguments.
pub fn take_base(a: &mut Args) -> Result<(), String> {
    if let Some(rev) = a.value("--base")? {
        BASE.set(rev).map_err(|_| "--base is given once".to_string())?;
    }
    Ok(())
}

/// The gate step.
pub fn build_rules_gate(root: &Path) -> Result<(), String> {
    let (base, how) = match BASE.get() {
        Some(b) => (b.clone(), "--base"),
        None => (merge_base_main(root).map_err(|e| format!("build rules: {e}; give the base with --base REV"))?, "the merge base with main"),
    };
    let Report { found, allowed, files } = check(root, &base)?;
    println!("build rules: {files} changed source file(s) against {base} ({how})");
    for (f, why) in &allowed {
        println!("build rules: allowed {f} because: {why}");
    }
    if found.is_empty() {
        println!("build rules: ok");
        return Ok(());
    }
    for f in &found {
        println!("build rules: OFFENDER {f}");
    }
    Err(format!("{} offender(s) in new code (the real cases go into {ALLOW_FILE} with their reason)", found.len()))
}

/// What the lints found in the changes since a base.
#[derive(Debug, Default)]
pub struct Report {
    /// The offenders.
    pub found: Vec<Finding>,
    /// The findings the allow list let pass, each with its reason.
    pub allowed: Vec<(Finding, String)>,
    /// How many source files changed.
    pub files: usize,
}

/// Every finding of the changes since `base`.
pub fn check(root: &Path, base: &str) -> Result<Report, String> {
    let allow = allow::Allow::parse(&read_or_absent(&root.join(ALLOW_FILE))?.unwrap_or_default())?;
    let changes = diff::changes(root, base, lints::wanted)?;
    let mut r = Report { files: changes.len(), ..Report::default() };
    let mut feeds = |leaf: &str| crate::testreg::register::feeders(root, leaf).map(|v| !v.is_empty());
    for c in &changes {
        lints::check(c, &allow, &mut feeds, &mut r.found, &mut r.allowed)?;
    }
    Ok(r)
}

#[cfg(test)]
mod tests;
