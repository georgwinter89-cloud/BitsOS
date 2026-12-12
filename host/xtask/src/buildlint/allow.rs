//! The build-rule lints' allow list (`host/tests/build-rules-allow.txt`): the few real cases a lint cannot tell from
//! a mistake, each with its reason. A line: `<lint> <path> [text]  because: <why>`. The path is a file, or a folder
//! when it ends in `/`; the text, where given, is what the line must hold. A line that cannot be read is an error,
//! so a typo never lets a case through unseen.

use super::Lint;

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub lint: Lint,
    pub path: String,
    pub text: Option<String>,
    pub why: String,
}

#[derive(Debug, Default)]
pub struct Allow {
    pub entries: Vec<Entry>,
}

impl Allow {
    pub fn parse(text: &str) -> Result<Allow, String> {
        let mut entries = Vec::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let at = || format!("{}:{}", super::ALLOW_FILE, n + 1);
            let (head, why) = line.split_once(" because: ").ok_or_else(|| format!("{}: no ' because: <why>'", at()))?;
            let why = why.trim();
            if why.is_empty() {
                return Err(format!("{}: the reason after 'because:' is empty", at()));
            }
            let mut w = head.split_whitespace();
            let word = w.next().ok_or_else(|| format!("{}: no lint", at()))?;
            let lint = Lint::from_word(word).ok_or_else(|| format!("{}: unknown lint '{word}' (one of {})", at(), Lint::words()))?;
            let path = w.next().ok_or_else(|| format!("{}: no path", at()))?.to_string();
            let rest = head.trim_start()[word.len()..].trim_start()[path.len()..].trim();
            let text = (!rest.is_empty()).then(|| rest.to_string());
            if text.is_none() && lint != Lint::Size {
                return Err(format!("{}: a {word} entry names the text its line holds (only a size entry is a whole file)", at()));
            }
            entries.push(Entry { lint, path, text, why: why.to_string() });
        }
        Ok(Allow { entries })
    }

    /// The entry that lets `line` of `path` pass `lint`, if any.
    pub fn allows(&self, lint: Lint, path: &str, line: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| {
            e.lint == lint && (e.path == path || (e.path.ends_with('/') && path.starts_with(&e.path))) && e.text.as_ref().is_none_or(|t| line.contains(t.as_str()))
        })
    }
}
