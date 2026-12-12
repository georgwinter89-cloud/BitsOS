//! The program library's names in German order and its search (split from library.rs): the first letter of a
//! name, the DIN 5007-1 A-Z key, and the ranking the start search, the library and the file view's "Anderes
//! Programm wählen …" share.

/// The name's first letter, upper case the German way (`ä` -> `Ä`; `ß` stays: it has no one-letter capital).
pub fn letter(name: &str) -> char {
    let c = name.trim().chars().next().unwrap_or('?');
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// The German A-Z key (DIN 5007-1): case-blind, Ä with A, Ö with O, Ü with U, ß as ss, other accents dropped.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        match c {
            'ä' | 'à' | 'á' | 'â' | 'ã' | 'å' => out.push('a'),
            'ö' | 'ò' | 'ó' | 'ô' | 'õ' | 'ø' => out.push('o'),
            'ü' | 'ù' | 'ú' | 'û' => out.push('u'),
            'é' | 'è' | 'ê' | 'ë' => out.push('e'),
            'í' | 'ì' | 'î' | 'ï' => out.push('i'),
            'ç' => out.push('c'),
            'ñ' => out.push('n'),
            'ß' => out.push_str("ss"),
            o => out.push(o),
        }
    }
    out
}

/// The A-Z order of two names (ties by the plain text, so the order is total).
pub fn order(a: &str, b: &str) -> std::cmp::Ordering {
    fold(a).cmp(&fold(b)).then_with(|| a.cmp(b))
}

/// What a search looks at in one program.
pub struct Searched<'a> {
    pub name: &'a str,
    pub generic: &'a str,
    pub keywords: &'a [String],
    /// The program the Exec starts (`Entry::program_name`).
    pub program: &'a str,
}

/// The items `query` finds, best first: a word of the name starting with it, the name containing it, then the same
/// in GenericName, a keyword, the program's file name; ties keep the items' order (A-Z). Empty: all. The library's
/// search and the file view's "Anderes Programm wählen …" search alike.
pub fn ranked<'a, T>(items: &'a [T], query: &str, of: impl Fn(&'a T) -> Searched<'a>) -> Vec<&'a T> {
    let q = fold(query.trim());
    if q.is_empty() {
        return items.iter().collect();
    }
    let word_start = |hay: &str| {
        let h = fold(hay);
        h.starts_with(&q) || h.match_indices(&q).any(|(i, _)| !h[..i].chars().last().is_some_and(char::is_alphanumeric))
    };
    let inside = |hay: &str| fold(hay).contains(&q);
    let rank = |s: Searched| -> Option<u8> {
        if word_start(s.name) {
            Some(0)
        } else if inside(s.name) {
            Some(1)
        } else if word_start(s.generic) {
            Some(2)
        } else if inside(s.generic) {
            Some(3)
        } else if s.keywords.iter().any(|k| inside(k)) {
            Some(4)
        } else if inside(s.program) {
            Some(5)
        } else {
            None
        }
    };
    let mut hits: Vec<(u8, usize, &T)> = items.iter().enumerate().filter_map(|(i, e)| rank(of(e)).map(|r| (r, i, e))).collect();
    hits.sort_by_key(|(r, i, _)| (*r, *i));
    hits.into_iter().map(|(_, _, e)| e).collect()
}
