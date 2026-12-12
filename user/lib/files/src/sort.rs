//! The order of a listing: Windows' natural order for names (StrCmpLogicalW: runs of digits by their value, so
//! "Datei 2" comes before "Datei 10"; letters without regard to case, while the case is shown as it is), folders
//! first, and the four columns Name, Änderungsdatum, Typ and Größe each both ways. Names equal without case
//! (`Hafen.JPG`, `Hafen.jpg`) keep a fixed order by their bytes, so a listing never jumps. Sorted descending by
//! any column, a Windows room turns the whole listing round as Explorer does (folders last, Georg 27.11. for the
//! name, 28.11. for every column), a BitsOS room keeps the folders first as Dolphin does.

use crate::entry::Entry;
use crate::room::RoomKind;
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Name,
    Date,
    Type,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub by: By,
    pub descending: bool,
}

/// Natural order of two shown names: digit runs by value (leading zeros only break a tie), everything else by its
/// lower case character's code point.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    let mut zeros = Ordering::Equal;
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return zeros,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (m, n) = (digits(&mut x), digits(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let by_value = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt));
                if by_value != Ordering::Equal {
                    return by_value;
                }
                // "01" after "1": fewer leading zeros first, decided only if nothing else differs.
                if zeros == Ordering::Equal {
                    zeros = m.len().cmp(&n.len());
                }
            }
            (Some(c), Some(d)) => {
                x.next();
                y.next();
                let by_char = c.to_lowercase().cmp(d.to_lowercase());
                if by_char != Ordering::Equal {
                    return by_char;
                }
            }
        }
    }
}

fn digits(it: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut s = String::new();
    while let Some(c) = it.next_if(char::is_ascii_digit) {
        s.push(c);
    }
    s
}

/// Two entries by name: natural order, then the stored bytes.
pub fn by_name(a: &Entry, b: &Entry) -> Ordering {
    natural(&a.name.shown, &b.name.shown).then_with(|| a.name.raw.as_encoded_bytes().cmp(b.name.raw.as_encoded_bytes()))
}

/// The listing's order: folders (and links to folders) first, then the column; in a Windows room sorted
/// descending the folders come last.
pub fn compare(a: &Entry, b: &Entry, o: Order, room: RoomKind) -> Ordering {
    let first = b.folder_like().cmp(&a.folder_like());
    let group = if room == RoomKind::Windows && o.descending { first.reverse() } else { first };
    let column = match o.by {
        By::Name => by_name(a, b),
        By::Date => a.modified.cmp(&b.modified).then_with(|| by_name(a, b)),
        By::Type => natural(&a.label, &b.label).then_with(|| by_name(a, b)),
        By::Size => a.size.cmp(&b.size).then_with(|| by_name(a, b)),
    };
    group.then(if o.descending { column.reverse() } else { column })
}

pub fn sort(entries: &mut [Entry], o: Order, room: RoomKind) {
    entries.sort_by(|a, b| compare(a, b, o, room));
}
