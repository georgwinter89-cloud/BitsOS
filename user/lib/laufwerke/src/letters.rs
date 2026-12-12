//! The remembered letters of sticks and further disks: which id has which letter, and its text form in the
//! letters file. A letter once given stays with its id while the stick is away; it is never given to another.

use crate::letter::{DriveId, Letter, VOLUME_LETTERS};
use std::collections::BTreeMap;
use std::fmt;

/// The file's first line; a later format changes the number.
const HEADER: &str = "laufwerke 1";
/// The longest line the file can hold; with one line per letter E..Y it bounds the whole file.
const LONGEST_LINE: &str = "Y partuuid 00000000-0000-0000-0000-000000000000\n";
/// The most bytes a letters file that is not damaged can have.
pub(crate) const MAX_TEXT: usize = HEADER.len() + 1 + VOLUME_LETTERS * LONGEST_LINE.len();

/// Letter -> id for E..Y. The only state: an id's letter is found by asking this map.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Letters {
    by_letter: BTreeMap<Letter, DriveId>,
}

/// Every letter E..Y is taken by a remembered id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoFreeLetter;

/// A line of the letters file that is not understood: the file is damaged and is never repaired by a guess.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineError {
    pub line: usize,
    pub why: LineWhy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineWhy {
    Header,
    Fields,
    Letter,
    /// A, B, C, D or Z: not a letter a volume can hold.
    NotForVolumes(Letter),
    Id,
    SameLetter(Letter),
    SameId(DriveId),
}

impl Letters {
    pub fn letter_of(&self, id: &DriveId) -> Option<Letter> {
        self.by_letter.iter().find(|(_, i)| *i == id).map(|(l, _)| *l)
    }

    pub fn id_of(&self, letter: Letter) -> Option<&DriveId> {
        self.by_letter.get(&letter)
    }

    pub fn iter(&self) -> impl Iterator<Item = (Letter, &DriveId)> {
        self.by_letter.iter().map(|(l, i)| (*l, i))
    }

    /// `id`'s letter: the remembered one, else the first letter no id holds (true: newly given).
    pub fn assign(&mut self, id: &DriveId) -> Result<(Letter, bool), NoFreeLetter> {
        if let Some(l) = self.letter_of(id) {
            return Ok((l, false));
        }
        let l = Letter::for_volumes().find(|l| !self.by_letter.contains_key(l)).ok_or(NoFreeLetter)?;
        self.by_letter.insert(l, *id);
        Ok((l, true))
    }

    /// Frees `id`'s letter; its old letter, if it had one.
    pub fn forget(&mut self, id: &DriveId) -> Option<Letter> {
        let l = self.letter_of(id)?;
        self.by_letter.remove(&l);
        Some(l)
    }

    /// The file's text: the header, then `<letter> <kind> <value>` per line in letter order.
    pub fn render(&self) -> String {
        let mut s = format!("{HEADER}\n");
        for (l, id) in &self.by_letter {
            s.push_str(&format!("{} {} {}\n", l.as_char(), id.kind(), id.value()));
        }
        s
    }

    pub fn parse(text: &str) -> Result<Letters, LineError> {
        let err = |line, why| LineError { line, why };
        let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l));
        match lines.next() {
            Some((_, HEADER)) => {}
            _ => return Err(err(1, LineWhy::Header)),
        }
        let mut out = Letters::default();
        for (n, line) in lines {
            let f: Vec<&str> = line.split(' ').collect();
            let [letter, kind, value] = f[..] else { return Err(err(n, LineWhy::Fields)) };
            let mut c = letter.chars();
            let l = match (c.next(), c.next()) {
                (Some(ch), None) if ch.is_ascii_uppercase() => Letter::new(ch),
                _ => None,
            }
            .ok_or(err(n, LineWhy::Letter))?;
            if !l.is_for_volumes() {
                return Err(err(n, LineWhy::NotForVolumes(l)));
            }
            let id = DriveId::parse(kind, value).ok_or(err(n, LineWhy::Id))?;
            if out.by_letter.contains_key(&l) {
                return Err(err(n, LineWhy::SameLetter(l)));
            }
            if out.letter_of(&id).is_some() {
                return Err(err(n, LineWhy::SameId(id)));
            }
            out.by_letter.insert(l, id);
        }
        Ok(out)
    }
}

impl fmt::Display for LineWhy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LineWhy::Header => write!(f, "die erste Zeile ist nicht „{HEADER}“"),
            LineWhy::Fields => write!(f, "die Zeile hat nicht die Form „Buchstabe Art Kennung“"),
            LineWhy::Letter => write!(f, "kein Laufwerksbuchstabe"),
            LineWhy::NotForVolumes(l) => write!(f, "{l} wird nie einem Stick gegeben"),
            LineWhy::Id => write!(f, "die Kennung ist nicht lesbar"),
            LineWhy::SameLetter(l) => write!(f, "{l} steht zweimal in der Datei"),
            LineWhy::SameId(id) => write!(f, "die Kennung {id} hat zwei Buchstaben"),
        }
    }
}
