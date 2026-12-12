//! Each changed file sorted into product, test, comments, documents or desk tools, and the counts of tests that
//! went away. Whatever cannot be told for sure is product: a second full run too many costs hours, one too few
//! lets a product change reach a release unmeasured.

use crate::paths::{ByPath, by_path};
use crate::regions::{Regions, contains, test_regions};
use crate::{git, hunks, lexer};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Product(String),
    Test,
    /// Only comments or blank lines outside test code changed.
    Comments,
    Docs,
    Desk,
}

/// How many tests of one kind appeared and went away.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Delta {
    pub added: usize,
    pub removed: usize,
}

/// The tests that appeared and went away, per kind.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TestCounts {
    pub host_tests: Delta,
    pub ktests: Delta,
    pub scenarios: Delta,
}

/// One side of a Rust file: its test regions and which lines hold code, or why it cannot be read.
struct Side {
    regions: Regions,
    code: lexer::Code,
}

fn side(text: Option<String>) -> Result<Option<Side>, String> {
    let Some(t) = text else { return Ok(None) };
    let code = lexer::code(&t)?;
    let regions = test_regions(&code)?;
    Ok(Some(Side { regions, code }))
}

/// Where a changed line lies: in test code, on a code line outside it, or on a comment or blank line.
#[derive(PartialEq)]
enum At {
    Test,
    Code,
    Comment,
}

fn at(s: &Option<Side>, line: usize) -> At {
    match s {
        Some(s) if contains(&s.regions, line) => At::Test,
        Some(s) if !s.code.line_has_code(line) => At::Comment,
        _ => At::Code,
    }
}

/// A Rust file outside the test paths, judged by where its changed lines lie in the old and the new file.
fn rust_kind(base: &str, head: &str, path: &str, hs: &[hunks::Hunk]) -> Kind {
    let read = |rev| git::show(rev, path).and_then(side);
    let (old, new) = match (read(base), read(head)) {
        (Ok(o), Ok(n)) => (o, n),
        (Err(e), _) | (_, Err(e)) => return Kind::Product(format!("its test code cannot be told: {e}")),
    };
    let mut comments = false;
    for h in hs {
        let places = h.old.iter().map(|(l, _)| (at(&old, *l), "old", *l)).chain(h.new.iter().map(|(l, _)| (at(&new, *l), "new", *l)));
        for (place, which, line) in places {
            match place {
                At::Code => return Kind::Product(format!("code outside test code changed ({which} line {line})")),
                At::Comment => comments = true,
                At::Test => {}
            }
        }
    }
    if comments { Kind::Comments } else { Kind::Test }
}

fn count(lines: &[(usize, String)], pat: &[&str]) -> usize {
    lines.iter().filter(|(_, t)| pat.iter().any(|p| t.trim_start().starts_with(p))).count()
}

/// Every changed file between two commits with its kind, and the tests added and removed.
pub fn judge(base: &str, head: &str) -> Result<(Vec<(String, Kind)>, TestCounts), String> {
    let mut out = Vec::new();
    let mut counts = TestCounts::default();
    for (status, path) in git::changed(base, head)? {
        let class = by_path(&path);
        if path.starts_with("host/tests/") && path.ends_with(".sh") {
            match status {
                'A' => counts.scenarios.added += 1,
                'D' => counts.scenarios.removed += 1,
                _ => {}
            }
        }
        let rust = path.ends_with(".rs");
        let hs = if rust {
            match git::diff(base, head, &path).and_then(|d| hunks::parse(&d)) {
                Ok(hs) => hs,
                Err(e) => {
                    out.push((path, Kind::Product(format!("its diff cannot be read: {e}"))));
                    continue;
                }
            }
        } else {
            Vec::new()
        };
        for h in &hs {
            counts.host_tests.added += count(&h.new, &["#[test]"]);
            counts.host_tests.removed += count(&h.old, &["#[test]"]);
            counts.ktests.added += count(&h.new, &["ktest!(", "ktest::ktest!("]);
            counts.ktests.removed += count(&h.old, &["ktest!(", "ktest::ktest!("]);
        }
        let kind = match class {
            ByPath::Desk => Kind::Desk,
            ByPath::Docs => Kind::Docs,
            ByPath::Test => Kind::Test,
            ByPath::Product => Kind::Product("not a test path and not a document".into()),
            ByPath::Rust => rust_kind(base, head, &path, &hs),
        };
        out.push((path, kind));
    }
    Ok((out, counts))
}
