//! The proves lines of Rust tests: the first line of a test function's doc comment, and the `fn` lines that find the
//! function. The one reader for ktests and host tests.

/// The first non-empty line of the doc block above line `at` (0-based), across attributes, and whether one of its
/// lines says `Judges time`. `inside`: a doc test's block, the `///` or `//!` block that holds `at` itself. A code
/// fence (```` ``` ````) is never the proves line.
pub fn doc_first<S: AsRef<str>>(lines: &[S], at: usize, inside: bool) -> (Option<String>, bool) {
    let is_doc = |t: &str| t.starts_with("///") || inside && t.starts_with("//!");
    let mut docs = Vec::new();
    let mut i = if inside { (at + 1).min(lines.len()) } else { at };
    while i > 0 {
        i -= 1;
        let t = lines[i].as_ref().trim();
        if is_doc(t) {
            docs.push(t[3..].trim().to_string());
        } else if !(t.starts_with("#[") && !inside) {
            break;
        }
    }
    docs.reverse();
    let judges = docs.iter().any(|d| d.starts_with("Judges time"));
    (docs.into_iter().find(|d| !d.is_empty() && !d.starts_with("```")), judges)
}

/// The name of the function a line defines (`fn x(`, `pub(crate) async fn x<T>(`), none for a comment or any other
/// line.
pub fn fn_name(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with("//") {
        return None;
    }
    let (at, _) = t.match_indices("fn ").find(|(i, _)| *i == 0 || t[..*i].ends_with(' '))?;
    let rest = &t[at + 3..];
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    (end > 0 && rest[end..].starts_with(['(', '<'])).then(|| &rest[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The doc line across attributes, a fence skipped, `Judges time` seen; a doc test's own block.
    #[test]
    fn the_first_doc_line_and_judges_time_are_read() {
        let src = ["/// ```", "/// Reads a page.", "///", "/// Judges time: the host's bound.", "#[test]", "fn a() {}"];
        assert_eq!(doc_first(&src, 5, false), (Some("Reads a page.".into()), true));
        assert_eq!(doc_first(&["// plain", "fn b() {}"], 1, false), (None, false));
        let lib = vec!["//! The parser.".to_string(), "//! ```".into(), "//! x();".into()];
        assert_eq!(doc_first(&lib, 2, true), (Some("The parser.".into()), false));
    }

    /// Function lines in their forms, and the lines that only look like one.
    #[test]
    fn fn_lines_name_their_function() {
        assert_eq!(fn_name("    fn alloc_page() -> R {"), Some("alloc_page"));
        assert_eq!(fn_name("pub(crate) async fn run<T>(t: T)"), Some("run"));
        assert_eq!(fn_name("pub fn x("), Some("x"));
        assert_eq!(fn_name("// fn not_this() {}"), None);
        assert_eq!(fn_name("let f = format!(\"fn {name}(\");"), None);
        assert_eq!(fn_name("type F = fn(u8);"), None);
        assert_eq!(fn_name("fn_ptr(x)"), None);
    }
}
