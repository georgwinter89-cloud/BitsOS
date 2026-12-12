//! Reading a Rust source line by line the way the lints need it: the code without its comments and string contents,
//! its words, and which lines are test code.

/// The words of `code`: runs of letters, digits and `_`.
pub fn words(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty())
}

/// True when `src` has the word `unsafe` outside line comments (the forbid-unsafe gate's test for files that must not).
pub fn mentions_unsafe(src: &str) -> bool {
    src.lines().any(|l| words(crate::util::before(l, "//")).any(|w| w == "unsafe"))
}

/// `line` with its `//` comment, its `/* */` comments and the contents of its string and char literals left out
/// (each literal stays as `""`), so that a word inside a text or a comment is not taken for code. A literal or a block
/// comment that runs on to the next line is cut at the line's end; the next line is read as code again.
pub fn code_of(line: &str) -> String {
    let b: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            break;
        }
        if c == '/' && next == Some('*') {
            i = find(&b, i + 2, &['*', '/']).map_or(b.len(), |e| e + 2);
            continue;
        }
        if c == 'r' && (next == Some('"') || next == Some('#')) && !ident_before(&b, i) {
            let hashes = b[i + 1..].iter().take_while(|&&h| h == '#').count();
            if b.get(i + 1 + hashes) == Some(&'"') {
                let close: Vec<char> = std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
                i = find(&b, i + 2 + hashes, &close).map_or(b.len(), |e| e + close.len());
                out.push_str("\"\"");
                continue;
            }
        }
        if c == '"' {
            i = string_end(&b, i + 1);
            out.push_str("\"\"");
            continue;
        }
        if c == '\'' && let Some(e) = char_literal_end(&b, i) {
            i = e;
            out.push_str("''");
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn ident_before(b: &[char], i: usize) -> bool {
    i > 0 && (b[i - 1].is_alphanumeric() || b[i - 1] == '_')
}

fn find(b: &[char], from: usize, pat: &[char]) -> Option<usize> {
    (from..b.len()).find(|&k| b[k..].starts_with(pat))
}

/// The index after the `"` that closes a string whose text starts at `from`.
fn string_end(b: &[char], from: usize) -> usize {
    let mut k = from;
    while k < b.len() {
        match b[k] {
            '\\' => k += 2,
            '"' => return k + 1,
            _ => k += 1,
        }
    }
    b.len()
}

/// `'x'`, `'\n'`, `'\u{1F600}'`: the index after it. A lifetime (`'a`) is none.
fn char_literal_end(b: &[char], i: usize) -> Option<usize> {
    match b.get(i + 1)? {
        '\\' => (i + 3..b.len().min(i + 12)).find(|&k| b[k] == '\'').map(|k| k + 1),
        _ => (b.get(i + 2) == Some(&'\'')).then_some(i + 3),
    }
}

/// A file that holds only tests: a folder `tests`, `ktests` or `benches` on its path, or a name such as `tests.rs`,
/// `tests_boot.rs`, `image_tests.rs`, `ktests_window.rs`.
pub fn is_test_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let (file, dirs) = parts.split_last().expect("split yields one part at least");
    if dirs.iter().any(|d| matches!(*d, "tests" | "ktests" | "benches")) {
        return true;
    }
    let stem = file.strip_suffix(".rs").unwrap_or(file);
    matches!(stem, "tests" | "ktests") || ["tests_", "ktests_"].iter().any(|p| stem.starts_with(p)) || ["_tests", "_ktests", "_test"].iter().any(|s| stem.ends_with(s))
}

/// The 0-based index of the line from which `lines` are test code: a `#[cfg(test)]` before an inline `mod ... {`
/// (the tests at a file's end). None when the file has no such module.
pub fn tests_from(lines: &[&str]) -> Option<usize> {
    for (i, l) in lines.iter().enumerate() {
        if l.trim() != "#[cfg(test)]" {
            continue;
        }
        let item = lines[i + 1..].iter().map(|l| l.trim()).find(|t| !t.is_empty() && !t.starts_with("#[") && !t.starts_with("//"));
        if let Some(t) = item {
            let t = t.trim_start_matches("pub(crate) ").trim_start_matches("pub ");
            if t.starts_with("mod ") && t.ends_with('{') {
                return Some(i);
            }
        }
    }
    None
}

/// The comment and attribute lines right above line `i` (0-based), nearest first.
pub fn comments_above<'a>(lines: &[&'a str], i: usize) -> impl Iterator<Item = &'a str> {
    lines[..i].iter().rev().map(|l| l.trim()).take_while(|t| t.starts_with("//") || t.starts_with("#[") || t.starts_with("/*") || t.starts_with('*'))
}
