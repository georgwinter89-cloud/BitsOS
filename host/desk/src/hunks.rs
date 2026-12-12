//! The hunks of a `git diff -U0` of one file: the old and the new line numbers each hunk touches, with their text.

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Hunk {
    /// Removed lines: (line in the old file, text).
    pub old: Vec<(usize, String)>,
    /// Added lines: (line in the new file, text).
    pub new: Vec<(usize, String)>,
}

/// `-a[,b]` or `+c[,d]` of a hunk header: the first line.
fn start(range: &str) -> Result<usize, String> {
    let n = range[1..].split(',').next().unwrap_or("");
    n.parse().map_err(|_| format!("a hunk range {range:?} is not a number"))
}

pub fn parse(diff: &str) -> Result<Vec<Hunk>, String> {
    let mut hunks: Vec<Hunk> = Vec::new();
    let (mut old_line, mut new_line) = (0, 0);
    for l in diff.lines() {
        if let Some(rest) = l.strip_prefix("@@ ") {
            let mut it = rest.split(' ');
            let (Some(o), Some(n)) = (it.next(), it.next()) else { return Err(format!("a hunk header {l:?} lacks its ranges")) };
            (old_line, new_line) = (start(o)?, start(n)?);
            hunks.push(Hunk::default());
            continue;
        }
        let Some(h) = hunks.last_mut() else { continue };
        if let Some(t) = l.strip_prefix('-') {
            h.old.push((old_line, t.to_string()));
            old_line += 1;
        } else if let Some(t) = l.strip_prefix('+') {
            h.new.push((new_line, t.to_string()));
            new_line += 1;
        } else if !l.starts_with('\\') {
            return Err(format!("a -U0 diff has a context line {l:?}"));
        }
    }
    Ok(hunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A diff's hunks give each old and new line its number from the hunk headers.
    #[test]
    fn line_numbers_follow_the_headers() {
        let d = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -3 +3,2 @@ fn f\n-a\n+b\n+c\n@@ -10,0 +12 @@\n+d\n\\ No newline at end of file\n";
        let h = parse(d).unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].old, [(3, "a".to_string())]);
        assert_eq!(h[0].new, [(3, "b".to_string()), (4, "c".to_string())]);
        assert_eq!((h[1].old.len(), h[1].new.clone()), (0, vec![(12, "d".to_string())]));
    }

    /// A hunk header that does not read is refused with its reason.
    #[test]
    fn a_broken_header_is_refused() {
        assert!(parse("@@ -x +1 @@\n").unwrap_err().contains("not a number"));
    }
}
