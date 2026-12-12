//! The lints themselves, each on one changed file. Only new lines count (a file's size is the exception: it is the
//! whole file against the base).

use super::allow::Allow;
use super::diff::Change;
use super::source::{code_of, comments_above, is_test_path, tests_from, words};
use super::{Finding, Lint};

/// Rule 7: "a file that grows past about 800 lines is split"; taken as more than 800 lines, counted as `wc -l` does.
pub const SIZE_LIMIT: usize = 800;
/// The kinds of source file rule 7 looks at (text, data and plan files are not cut by concern).
pub const SIZE_KINDS: &[&str] = &["rs", "sh", "py", "js", "mjs", "c", "h"];

fn ext(path: &str) -> &str {
    path.rsplit_once('.').map_or("", |(_, e)| e)
}

/// True for the files the lints read.
pub fn wanted(path: &str) -> bool {
    SIZE_KINDS.contains(&ext(path))
}

/// A file a generator wrote (`@generated` or `GENERATED` in its first five lines): it is made again, never cut by hand.
fn generated(text: &str) -> bool {
    text.lines().take(5).any(|l| l.contains("@generated") || l.contains("GENERATED"))
}

/// The findings of one file go to `out`; one the allow list lets pass goes to `allowed` with its reason, so the gate
/// shows it.
pub fn check(c: &Change, allow: &Allow, feeds: &mut dyn FnMut(&str) -> Result<bool, String>, out: &mut Vec<Finding>, allowed: &mut Vec<(Finding, String)>) -> Result<(), String> {
    let lines: Vec<&str> = c.text.lines().collect();
    let mut push = |lint: Lint, line: usize, what: String| {
        let text = lines.get(line.wrapping_sub(1)).copied().unwrap_or("");
        let f = Finding { lint, path: c.path.clone(), line, what };
        match allow.allows(lint, &c.path, text) {
            Some(e) => allowed.push((f, e.why.clone())),
            None => out.push(f),
        }
    };
    let now = lines.len();
    if now > SIZE_LIMIT && now > c.base_lines && !generated(&c.text) {
        let was = if c.base_lines == 0 { "a new file".to_string() } else { format!("{} at the base", c.base_lines) };
        push(Lint::Size, SIZE_LIMIT + 1, format!("{now} lines ({was}): a file past {SIZE_LIMIT} lines is split by concern before more goes in"));
    }
    match ext(&c.path) {
        "rs" => rust(c, &lines, feeds, &mut push)?,
        "sh" | "py" if c.path.starts_with("host/tests/") => script_skips(c, &lines, &mut push),
        _ => {}
    }
    Ok(())
}

fn rust(c: &Change, lines: &[&str], feeds: &mut dyn FnMut(&str) -> Result<bool, String>, push: &mut dyn FnMut(Lint, usize, String)) -> Result<(), String> {
    let test_file = is_test_path(&c.path);
    let tests_at = tests_from(lines);
    for &n in &c.added {
        let Some(raw) = lines.get(n - 1) else { continue };
        let code = code_of(raw);
        let in_tests = test_file || tests_at.is_some_and(|t| n - 1 >= t);
        if !in_tests {
            if code.contains("let _ =") || code.contains("let _: ") {
                push(Lint::Swallow, n, "`let _ =` drops what the call answered: report the error or let the type say it cannot fail".into());
            } else if code.trim_end().ends_with(".ok();") && !assigns(lines, n - 1) {
                push(Lint::Swallow, n, "`.ok();` drops an error: report it or pass it on".into());
            }
        }
        if code.contains("#[ignore") {
            let name = lines[n..].iter().take(6).find_map(|l| fn_name(&code_of(l))).unwrap_or_default();
            if name.is_empty() || !feeds(&name)? {
                push(Lint::Ignore, n, format!("#[ignore] on `{name}` and no scenario of host/tests names it: a host test never skips (only one a scenario feeds may wait for it)"));
            }
        }
        if let Some(what) = unsafe_item(&code)
            && !raw.contains("SAFETY")
            && !comments_above(lines, n - 1).any(|t| t.contains("SAFETY") || (what != "block" && t.contains("# Safety")))
        {
            push(Lint::Safety, n, format!("an unsafe {what} without a `// SAFETY:` line naming the rule it relies on (CONTRACTS section 2)"));
        }
    }
    Ok(())
}

/// The statement that ends on line `i` keeps its value: a `let`, an assignment or a `return`.
fn assigns(lines: &[&str], i: usize) -> bool {
    let mut start = i;
    while start > 0 {
        let prev = code_of(lines[start - 1]);
        let t = prev.trim_end();
        if t.is_empty() || t.ends_with(';') || t.ends_with('{') || t.ends_with('}') {
            break;
        }
        start -= 1;
    }
    let stmt: String = lines[start..=i].iter().map(|l| code_of(l)).collect::<Vec<_>>().join(" ");
    let t = stmt.trim_start();
    t.starts_with("let ") || t.starts_with("return ") || stmt.contains(" = ") || stmt.contains(" += ")
}

fn fn_name(code: &str) -> Option<String> {
    let mut w = words(code);
    w.by_ref().find(|x| *x == "fn")?;
    w.next().map(String::from)
}

/// `unsafe` opening a block, fn, impl, trait or extern block in `code`: which of them.
fn unsafe_item(code: &str) -> Option<&'static str> {
    let mut rest = code;
    while let Some(at) = rest.find("unsafe") {
        let before_ok = rest[..at].chars().next_back().is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        let after = rest[at + 6..].trim_start();
        let glued = rest[at + 6..].chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_');
        if before_ok && !glued {
            for (p, what) in [("{", "block"), ("fn", "fn"), ("impl", "impl"), ("trait", "trait"), ("extern", "extern block")] {
                if after.starts_with(p) && (p == "{" || !after[p.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')) {
                    return Some(what);
                }
            }
        }
        rest = &rest[at + 6..];
    }
    None
}

/// A scenario never skips (Georg 30.10.; `ledger::skip_line` turns such output red when it happens): new script text
/// that would print a skip.
fn script_skips(c: &Change, lines: &[&str], push: &mut dyn FnMut(Lint, usize, String)) {
    const SAYS: &[&str] = &["echo SKIP", "echo \"SKIP", "echo 'SKIP", "printf \"SKIP", "printf 'SKIP", "print(\"SKIP", "print('SKIP", "print(f\"SKIP", "print(f'SKIP"];
    for &n in &c.added {
        let Some(raw) = lines.get(n - 1) else { continue };
        let t = raw.trim_start();
        if !t.starts_with('#') && SAYS.iter().any(|s| raw.contains(s)) {
            push(Lint::Skip, n, "the script would print a skip: a test that cannot run is a failure with a plain reason".into());
        }
    }
}
