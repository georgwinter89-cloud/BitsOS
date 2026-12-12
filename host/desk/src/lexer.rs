//! Rust source reduced to its code: comments dropped and every literal kept as one placeholder, so braces, `;` and
//! attributes can be counted without being fooled by a `{` inside a string or a comment.

/// The code of one file.
pub struct Code {
    /// Code characters with their 1-based line. Whitespace and comments stand as one `' '` (so words stay apart), a
    /// string literal as `"`, a char literal as `'`.
    pub chars: Vec<(char, usize)>,
    /// Index `line - 1`: true when the line holds code or the content of a literal; false for a blank or
    /// comment-only line.
    pub has_code: Vec<bool>,
}

impl Code {
    pub fn line_has_code(&self, line: usize) -> bool {
        line >= 1 && self.has_code.get(line - 1).copied().unwrap_or(false)
    }
}

fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

struct Lexer {
    s: Vec<char>,
    i: usize,
    line: usize,
    out: Code,
}

impl Lexer {
    fn at(&self, k: usize) -> Option<char> {
        self.s.get(k).copied()
    }

    fn mark(&mut self, line: usize) {
        if self.out.has_code.len() < line {
            self.out.has_code.resize(line, false);
        }
        self.out.has_code[line - 1] = true;
    }

    fn push(&mut self, c: char, line: usize) {
        if c != ' ' {
            self.mark(line);
        }
        self.out.chars.push((c, line));
    }

    /// One char, counting lines; inside a literal every line it touches counts as code.
    fn step(&mut self, literal: bool) {
        if self.s[self.i] == '\n' {
            self.line += 1;
            if literal {
                self.mark(self.line);
            }
        }
        self.i += 1;
    }

    fn block_comment(&mut self) -> Result<(), String> {
        let start = self.line;
        let mut depth = 0usize;
        loop {
            match (self.at(self.i), self.at(self.i + 1)) {
                (None, _) => return Err(format!("a block comment from line {start} never ends")),
                (Some('/'), Some('*')) => {
                    depth += 1;
                    self.i += 2;
                }
                (Some('*'), Some('/')) => {
                    depth -= 1;
                    self.i += 2;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                _ => self.step(false),
            }
        }
    }

    fn string(&mut self) -> Result<(), String> {
        let start = self.line;
        self.mark(start);
        self.i += 1;
        loop {
            match self.at(self.i) {
                None => return Err(format!("a string from line {start} never ends")),
                Some('\\') => {
                    self.i += 1;
                    if self.at(self.i).is_some() {
                        self.step(true);
                    }
                }
                Some('"') => {
                    self.i += 1;
                    break;
                }
                Some(_) => self.step(true),
            }
        }
        self.out.chars.push(('"', start));
        Ok(())
    }

    /// `r"…"`, `r#"…"#` (and `br`, `cr`): `self.i` stands on the first `#` or the `"`.
    fn raw_string(&mut self, hashes: usize) -> Result<(), String> {
        let start = self.line;
        self.mark(start);
        self.i += hashes + 1;
        loop {
            match self.at(self.i) {
                None => return Err(format!("a raw string from line {start} never ends")),
                Some('"') if (1..=hashes).all(|h| self.at(self.i + h) == Some('#')) => {
                    self.i += hashes + 1;
                    break;
                }
                Some(_) => self.step(true),
            }
        }
        self.out.chars.push(('"', start));
        Ok(())
    }

    /// A char literal (`'a'`, `'\n'`, `'\u{1F600}'`) or a lifetime/label (`'a`), which is plain code.
    fn quote(&mut self) -> Result<(), String> {
        let line = self.line;
        if self.at(self.i + 1) == Some('\\') {
            let end = (self.i + 2..(self.i + 14).min(self.s.len())).find(|&k| self.s[k] == '\'' && k > self.i + 2);
            let Some(end) = end else { return Err(format!("an escaped char literal on line {line} never ends")) };
            self.i = end + 1;
        } else if self.at(self.i + 1).is_some_and(|c| c != '\n') && self.at(self.i + 2) == Some('\'') {
            self.i += 3;
        } else {
            self.i += 1;
        }
        self.push('\'', line);
        Ok(())
    }

    fn word(&mut self) -> Result<(), String> {
        let start = self.i;
        while self.at(self.i).is_some_and(ident_char) {
            self.i += 1;
        }
        let w: String = self.s[start..self.i].iter().collect();
        if matches!(w.as_str(), "r" | "br" | "cr") {
            let hashes = (self.i..self.s.len()).take_while(|&k| self.s[k] == '#').count();
            if self.at(self.i + hashes) == Some('"') {
                return self.raw_string(hashes);
            }
        }
        let line = self.line;
        for c in w.chars() {
            self.push(c, line);
        }
        Ok(())
    }

    fn run(mut self) -> Result<Code, String> {
        while let Some(c) = self.at(self.i) {
            let next = self.at(self.i + 1);
            match c {
                '/' if next == Some('/') => {
                    while self.at(self.i).is_some_and(|c| c != '\n') {
                        self.i += 1;
                    }
                    self.out.chars.push((' ', self.line));
                }
                '/' if next == Some('*') => {
                    self.block_comment()?;
                    self.out.chars.push((' ', self.line));
                }
                '"' => self.string()?,
                '\'' => self.quote()?,
                c if c.is_whitespace() => {
                    let line = self.line;
                    self.step(false);
                    self.out.chars.push((' ', line));
                }
                c if ident_char(c) => self.word()?,
                c => {
                    let line = self.line;
                    self.push(c, line);
                    self.i += 1;
                }
            }
        }
        let lines = self.line;
        if self.out.has_code.len() < lines {
            self.out.has_code.resize(lines, false);
        }
        Ok(self.out)
    }
}

/// The code of `src`, or why it cannot be read safely (an unterminated comment, string or char literal).
pub fn code(src: &str) -> Result<Code, String> {
    Lexer { s: src.chars().collect(), i: 0, line: 1, out: Code { chars: Vec::new(), has_code: Vec::new() } }.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(src: &str) -> String {
        code(src).unwrap().chars.iter().map(|&(c, _)| c).filter(|&c| c != ' ').collect()
    }

    /// Braces inside strings, raw strings, chars and comments are not code.
    #[test]
    fn braces_inside_literals_and_comments_are_not_code() {
        let src = "fn a() { let s = \"{ \\\" }\"; let r = r#\"}\"# ; let c = '{'; } // }\n/* { /* } */ { */";
        assert_eq!(text(src), "fna(){lets=\";letr=\";letc=';}");
    }

    /// A lifetime stays code and an escaped char is a literal.
    #[test]
    fn lifetimes_stay_code_and_escaped_chars_are_literals() {
        assert_eq!(text("fn f<'a>(x: &'a u8) -> char { '\\'' }"), "fnf<'a>(x:&'au8)->char{'}");
        assert_eq!(text("let u = '\\u{1F600}';"), "letu=';");
    }

    /// A raw identifier (`r#type`) is code, not the start of a raw string.
    #[test]
    fn raw_identifiers_are_not_raw_strings() {
        assert_eq!(text("let r#type = 1; let br = 2;"), "letr#type=1;letbr=2;");
    }

    /// Comment-only and blank lines hold no code; the lines of a string do.
    #[test]
    fn comment_only_and_blank_lines_hold_no_code_but_string_lines_do() {
        let c = code("// a\n\nfn x() {\n  let s = \"one\ntwo\";\n}\n/* c\n */\n").unwrap();
        let lines: Vec<bool> = (1..=8).map(|l| c.line_has_code(l)).collect();
        assert_eq!(lines, [false, false, true, true, true, true, false, false]);
    }

    /// An unterminated string, raw string or block comment is refused with where it began.
    #[test]
    fn unterminated_literals_and_comments_are_refused() {
        assert!(code("let s = \"open").err().unwrap().contains("string from line 1"));
        assert!(code("a\n/* /* */").err().unwrap().contains("block comment from line 2"));
        assert!(code("let r = r##\"x\"#;").err().unwrap().contains("raw string"));
    }
}
