//! A red against the rows: the same identity and a message the row's pattern matches. A match only labels a red (the
//! row, its owner, its due wave); it never turns it into a pass. Patterns are plain text with `*` for any text and
//! match anywhere in the message (xtask has no regex crate, and none is downloaded).
use super::table::Row;
use crate::testreg::id::TestId;

/// Whether `pattern` occurs in `text`, `*` standing for any text (none included).
pub fn matches(pattern: &str, text: &str) -> bool {
    let mut at = 0;
    for part in pattern.split('*').filter(|p| !p.is_empty()) {
        match text[at..].find(part) {
            Some(i) => at += i + part.len(),
            None => return false,
        }
    }
    true
}

/// The row a red of `id` with `message` belongs to: the first row of that identity whose pattern matches it.
pub fn row_for(rows: &[Row], id: &TestId, message: Option<&str>) -> Option<usize> {
    rows.iter().position(|r| r.test == *id && matches(&r.pattern, message.unwrap_or("")))
}

/// A message's first line that is not empty, trimmed; none or only empty lines give "".
pub fn first_line(message: Option<&str>) -> &str {
    message.and_then(|m| m.lines().map(str::trim).find(|l| !l.is_empty())).unwrap_or("")
}

/// The longest pattern a new row gets.
const PATTERN_MAX: usize = 120;

/// A new row's pattern from a red's message: its first line, every home path a `*` (the row lands in the committed
/// plan/KNOWN-REDS.md, which the home-path gate does not search), every number a `*` (a count or a time differs from
/// one red to the next), cut to `PATTERN_MAX` characters; no message gives `*`.
pub fn pattern_of(message: Option<&str>) -> String {
    pattern_with_home(message, crate::util::env_var("HOME").as_deref())
}

/// `pattern_of` with the home of the user who runs it given: that path and every `/home/<name>` become `*`.
fn pattern_with_home(message: Option<&str>, home: Option<&str>) -> String {
    let mut line = first_line(message).to_string();
    if let Some(h) = home.map(|h| h.trim_end_matches('/')).filter(|h| h.starts_with('/') && h.matches('/').count() >= 2) {
        line = star_paths(&line, h, false);
    }
    line = star_paths(&line, "/home/", true);
    let mut p = String::new();
    for c in line.chars() {
        let c = if c.is_ascii_digit() { '*' } else { c };
        if !(c == '*' && p.ends_with('*')) {
            p.push(c);
        }
    }
    let p: String = p.chars().take(PATTERN_MAX).collect();
    let p = p.trim();
    if p.is_empty() { "*".into() } else { p.to_string() }
}

/// `line` with each `prefix` (and, with `name`, the user name after it) as `*`, where the path does not go on with
/// more of a name (`/home/ann` is not a part of `/home/anna`).
fn star_paths(line: &str, prefix: &str, name: bool) -> String {
    let is_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
    let (mut out, mut rest) = (String::new(), line);
    while let Some(i) = rest.find(prefix) {
        let after = &rest[i + prefix.len()..];
        let len = if name { after.find(|c: char| !is_name(c)).unwrap_or(after.len()) } else { 0 };
        let whole = (!name || len > 0) && !after[len..].starts_with(is_name);
        out.push_str(&rest[..i]);
        out.push_str(if whole { "*" } else { &rest[i..i + prefix.len() + len] });
        rest = &after[len..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pattern matches anywhere in the message, `*` stands for any text, and its parts keep their order.
    #[test]
    fn a_pattern_matches_anywhere_with_stars() {
        assert!(matches("did not preempt", "smp: a pending reschedule did not preempt (smp_ktests.rs:578)"));
        assert!(matches("RED: * start lines (want 2", "RED: 1 start lines (want 2: boot and the restart)"));
        assert!(matches("*", ""));
        assert!(matches("a*b*c", "xaxbxc"));
        assert!(!matches("a*b*c", "xcxbxa"), "the parts keep their order");
        assert!(!matches("drew only", "the holder drew more"));
    }

    /// A new row's pattern is the message's first line with its numbers as stars, and it matches that message.
    #[test]
    fn a_new_pattern_has_stars_for_numbers() {
        let m = "the holder drew only 13 frames during 24 shots (ktests_shot.rs:111)\nmore";
        let p = pattern_of(Some(m));
        assert_eq!(p, "the holder drew only * frames during * shots (ktests_shot.rs:*)");
        assert!(matches(&p, m) && matches(&p, "the holder drew only 9 frames during 24 shots (ktests_shot.rs:112)"));
        assert_eq!(pattern_of(None), "*");
        assert_eq!(pattern_of(Some("\n  \n")), "*");
        assert_eq!(pattern_of(Some(&"x".repeat(500))).len(), PATTERN_MAX);
    }

    /// A home path never reaches a new row's pattern: the runner's home and every `/home/<name>` become `*`, and the
    /// pattern still matches the message.
    #[test]
    fn a_new_pattern_names_no_home() {
        let m = "cannot read /var/home/ann/BitsOS/x.log, nor /home/bob.b/y or /home/ann";
        let p = pattern_with_home(Some(m), Some("/var/home/ann/"));
        assert_eq!(p, "cannot read */BitsOS/x.log, nor */y or *");
        assert!(matches(&p, m));
        assert_eq!(pattern_with_home(Some("at /home/carl/z"), None), "at */z");
        assert_eq!(pattern_with_home(Some("in / and /x"), Some("/")), "in / and /x", "a home that is no home path replaces nothing");
        assert_eq!(pattern_with_home(Some("/srv/u/annex and /srv/u/ann:"), Some("/srv/u/ann")), "/srv/u/annex and *:");
    }
}
