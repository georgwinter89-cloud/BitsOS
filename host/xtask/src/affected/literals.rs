//! Repo paths that sources and scripts name as text (`include_str!("../../../user/x")`, `root.join("plan/hw/..")`,
//! `grep .. user/init/src/main.rs`): what a test reads that Cargo's graph does not know.

/// The repo's top folders a named path may start with. Top-level files are not matched: `"Cargo.toml"` in a crate
/// is that crate's own.
const TOPS: &[&str] = &["crates", "user", "host", "kernel", "boot", "plan", "docs", "private"];

/// The repo path a piece of text names: from a top folder on (at the start or after a `/`, so `../../user/x` and
/// `$ROOT/user/x` count), cut before the first shell or format part (`$`, `{`, a glob). Only when it has a second
/// part and some file of the repo starts with it (`files` sorted): `/sys/kernel/mm` names nothing here.
pub fn repo_path(text: &str, files: &[String]) -> Option<String> {
    for top in TOPS {
        let pat = format!("{top}/");
        let mut from = 0;
        while let Some(i) = text[from..].find(&pat).map(|i| i + from) {
            from = i + 1;
            if i > 0 && text.as_bytes()[i - 1] != b'/' {
                continue;
            }
            let rest = &text[i..];
            let end = rest.find(['$', '{', '*', '?', '[', '`', '\\']).unwrap_or(rest.len());
            let p = &rest[..end];
            if p.len() > pat.len() && is_prefix_of_a_file(p, files) {
                return Some(p.to_string());
            }
        }
    }
    None
}

fn is_prefix_of_a_file(p: &str, files: &[String]) -> bool {
    let i = files.partition_point(|f| f.as_str() < p);
    files.get(i).is_some_and(|f| f.starts_with(p))
}

/// The string literals of a Rust source's lines that are not `//` comments (escaped quotes are rare in paths and
/// only split a literal).
pub fn rs_literals(line: &str) -> impl Iterator<Item = &str> {
    let code = if line.trim_start().starts_with("//") { "" } else { line };
    code.split('"').skip(1).step_by(2)
}

/// A shell line's words as a reader of filters and paths sees them: split on blanks, quotes and the shell's
/// operators; empty for a comment line.
pub fn sh_words(line: &str) -> impl Iterator<Item = &str> {
    let code = if line.trim_start().starts_with('#') { "" } else { line };
    code.split(|c: char| c.is_whitespace() || "\"'`;=()|&<>{}:".contains(c)).filter(|w| !w.is_empty())
}

/// The names right after a command-shaped `prefix` in `text` (`-p bitspkg`, `/bin/settings`, `cargo xtask`).
pub fn names_after<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
    let mut v = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find(prefix).map(|i| i + from) {
        from = i + prefix.len();
        let rest = &text[from..];
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')).unwrap_or(rest.len());
        if end > 0 {
            v.push(&rest[..end]);
        }
    }
    v
}

/// The names that open a quoted log line, `"bitsmcp: serving MCP"`: a program's own lines a script waits for.
pub fn log_names(text: &str) -> Vec<&str> {
    names_after(text, "\"").into_iter().filter(|n| text.contains(&format!("\"{n}: "))).collect()
}
