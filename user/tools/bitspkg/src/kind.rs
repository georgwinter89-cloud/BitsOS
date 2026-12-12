//! CR-PK-7a-8: the kind of a refusal, one stable word each (plan/PACKAGES.md 6.9), so the desktop and Claude
//! never read a German message to learn what went wrong. The producer that knows the cause names it; a refusal
//! no producer typed yet is `other`.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A signature is missing, does not verify, or its key is not trusted; or no keyring is there to check it.
    Signature,
    /// No mirror gave the file (network, server, wrong bytes).
    Mirror,
    /// Not enough room on /data, or over the programs' limit (D4).
    Space,
    /// No package source is loaded yet: Aktualisieren first.
    NotLoaded,
    /// The name is in no loaded source, or the program is not installed.
    NotFound,
    /// BitsOS's rules refuse it: a system part, not a program, a source that is off, an extra the program
    /// does not offer, caches of a running program or with a mount below them.
    Policy,
    /// Two parts of the closure exclude each other, or the folder belongs to another program.
    Conflict,
    /// Something that must be read to go on could not be read (wave 51: stop instead of guess).
    Unreadable,
    /// The package or its database entry is broken (a field, the sizes, the file names another package).
    Package,
    Other,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Signature => "signature",
            Kind::Mirror => "mirror",
            Kind::Space => "space",
            Kind::NotLoaded => "not_loaded",
            Kind::NotFound => "not_found",
            Kind::Policy => "policy",
            Kind::Conflict => "conflict",
            Kind::Unreadable => "unreadable",
            Kind::Package => "package",
            Kind::Other => "other",
        }
    }
}

/// A refusal with its kind; the German text is what people read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub kind: Kind,
    pub text: String,
}

impl Refusal {
    pub fn new(kind: Kind, text: impl Into<String>) -> Refusal {
        Refusal { kind, text: text.into() }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// An untyped error of a step whose producer does not name a kind (yet): `other`, never a kind guessed from
/// the text.
impl From<String> for Refusal {
    fn from(text: String) -> Refusal {
        Refusal { kind: Kind::Other, text }
    }
}

impl From<&str> for Refusal {
    fn from(text: &str) -> Refusal {
        Refusal { kind: Kind::Other, text: text.to_string() }
    }
}

/// For a caller that only prints the text (the command line).
impl From<Refusal> for String {
    fn from(r: Refusal) -> String {
        r.text
    }
}

/// `Result<_, String>` with a kind put on its error.
pub trait KindOf<T> {
    fn kind(self, k: Kind) -> Result<T, Refusal>;
}

impl<T> KindOf<T> for Result<T, String> {
    fn kind(self, k: Kind) -> Result<T, Refusal> {
        self.map_err(|e| Refusal::new(k, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_once_and_snake_case() {
        let all = [Kind::Signature, Kind::Mirror, Kind::Space, Kind::NotLoaded, Kind::NotFound, Kind::Policy, Kind::Conflict, Kind::Unreadable, Kind::Package, Kind::Other];
        let words: Vec<&str> = all.iter().map(|k| k.word()).collect();
        let mut sorted = words.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), words.len());
        assert!(words.iter().all(|w| w.chars().all(|c| c.is_ascii_lowercase() || c == '_')));
        assert_eq!(Refusal::from("x".to_string()).kind, Kind::Other);
        assert_eq!(Err::<(), String>("kein Platz".into()).kind(Kind::Space).unwrap_err(), Refusal::new(Kind::Space, "kein Platz"));
    }
}
