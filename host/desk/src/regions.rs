//! The lines of a Rust file that are test code: an item after `#[test]`, `#[cfg(test)]` or `#[cfg(all(test, …))]`
//! (to the end of the item, a whole `mod tests { … }` included), and the declaration of a test module
//! (`mod tests;`, `mod around_ktest;`) with the attributes above it.

use crate::lexer::Code;
use crate::paths::test_module_name;

/// Inclusive 1-based line ranges.
pub type Regions = Vec<(usize, usize)>;

pub fn contains(r: &Regions, line: usize) -> bool {
    r.iter().any(|&(a, b)| a <= line && line <= b)
}

/// Words that start an item whose `,` (inside generics) does not end it.
const ITEM_WORDS: &[&str] =
    &["fn", "mod", "impl", "struct", "enum", "const", "static", "use", "trait", "type", "macro_rules", "pub", "unsafe", "extern", "async"];

struct Scan<'a> {
    c: &'a [(char, usize)],
}

impl Scan<'_> {
    fn ch(&self, k: usize) -> Option<char> {
        self.c.get(k).map(|&(c, _)| c)
    }

    fn line(&self, k: usize) -> usize {
        self.c[k.min(self.c.len() - 1)].1
    }

    fn skip_space(&self, mut k: usize) -> usize {
        while self.ch(k) == Some(' ') {
            k += 1;
        }
        k
    }

    fn word(&self, k: usize) -> (String, usize) {
        let mut e = k;
        while self.ch(e).is_some_and(|c| c.is_alphanumeric() || c == '_') {
            e += 1;
        }
        (self.c[k..e].iter().map(|&(c, _)| c).collect(), e)
    }

    fn word_start(&self, k: usize) -> bool {
        self.ch(k).is_some_and(|c| c.is_alphabetic() || c == '_')
            && (k == 0 || !self.ch(k - 1).is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '#'))
    }

    /// The index of the `]` that closes the `[` at `k`.
    fn close_bracket(&self, k: usize) -> Option<usize> {
        let mut depth = 0usize;
        for i in k..self.c.len() {
            match self.c[i].0 {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The last index of the item that starts at `k`: a `;` (or, outside an item keyword, a `,`) at depth 0, the `}`
    /// that brings the depth back to 0, or the char before a closing bracket of the enclosing block.
    fn item_end(&self, k: usize) -> Option<usize> {
        let keyword = ITEM_WORDS.contains(&self.word(k).0.as_str());
        let mut depth = 0usize;
        let mut last = k;
        for i in k..self.c.len() {
            match self.c[i].0 {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' if depth == 0 => return Some(last),
                ')' | ']' => depth -= 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                ';' if depth == 0 => return Some(i),
                ',' if depth == 0 && !keyword => return Some(i),
                _ => {}
            }
            if self.c[i].0 != ' ' {
                last = i;
            }
        }
        None
    }

    /// `[pub[(…)]] mod NAME;` at `k`: the name and the index of the `;`.
    fn mod_decl(&self, k: usize) -> Option<(String, usize)> {
        let (mut w, mut e) = self.word(k);
        if w == "pub" {
            let mut j = self.skip_space(e);
            if self.ch(j) == Some('(') {
                while self.ch(j).is_some_and(|c| c != ')') {
                    j += 1;
                }
                j += 1;
            }
            (w, e) = self.word(self.skip_space(j));
        }
        if w != "mod" {
            return None;
        }
        let (name, e2) = self.word(self.skip_space(e));
        let semi = self.skip_space(e2);
        (self.ch(semi) == Some(';') && !name.is_empty()).then_some((name, semi))
    }

    /// One or more outer attributes from `k` (the caller saw `#` before `[`): whether one is a test attribute, and
    /// where the item after them starts; `None` when an attribute never closes.
    fn attributes(&self, mut k: usize) -> Option<(bool, usize)> {
        let mut test = false;
        while self.ch(k) == Some('#') && self.ch(self.skip_space(k + 1)) == Some('[') {
            let close = self.close_bracket(self.skip_space(k + 1))?;
            let text: String = self.c[k..=close].iter().map(|&(c, _)| c).filter(|&c| c != ' ').collect();
            test |= text == "#[test]" || text == "#[cfg(test)]" || text.starts_with("#[cfg(all(test,");
            k = self.skip_space(close + 1);
        }
        Some((test, k))
    }
}

/// The test regions of a file, or why they cannot be told (an attribute or item that never ends).
pub fn test_regions(code: &Code) -> Result<Regions, String> {
    let s = Scan { c: &code.chars };
    let mut out = Regions::new();
    let mut k = 0;
    while k < s.c.len() {
        if s.ch(k) == Some('#') && s.ch(s.skip_space(k + 1)) == Some('!') {
            let open = s.skip_space(s.skip_space(k + 1) + 1);
            k = s.close_bracket(open).ok_or_else(|| format!("an inner attribute on line {} never ends", s.line(k)))? + 1;
            continue;
        }
        if s.ch(k) == Some('#') && s.ch(s.skip_space(k + 1)) == Some('[') {
            let (test, item) = s.attributes(k).ok_or_else(|| format!("an attribute on line {} never ends", s.line(k)))?;
            let module = s.mod_decl(item).filter(|(n, _)| test_module_name(n));
            if test || module.is_some() {
                let end = s.item_end(item).ok_or_else(|| format!("the item after line {} never ends", s.line(k)))?;
                out.push((s.line(k), s.line(end)));
                k = end + 1;
            } else {
                k = item;
            }
            continue;
        }
        if s.word_start(k) {
            if let Some((_, semi)) = s.mod_decl(k).filter(|(n, _)| test_module_name(n)) {
                out.push((s.line(k), s.line(semi)));
                k = semi + 1;
                continue;
            }
            k = s.word(k).1;
            continue;
        }
        k += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::code;

    fn regions(src: &str) -> Regions {
        test_regions(&code(src).unwrap()).unwrap()
    }

    /// A `#[cfg(test)]` module is test code up to its closing brace, a brace in a string aside.
    #[test]
    fn a_test_module_is_test_code_to_its_closing_brace() {
        let src = "fn real() {}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn t() { let s = \"}\"; }\n}\nfn after() {}\n";
        assert_eq!(regions(src), [(3, 8)]);
    }

    /// A `#[test]` function beside real code is test code from its first stacked attribute to its end.
    #[test]
    fn a_test_fn_beside_real_code_and_stacked_attributes() {
        let src = "mod m {\n    fn real() {}\n    #[test]\n    #[should_panic]\n    fn t<A, B>() {\n    }\n}\n";
        assert_eq!(regions(src), [(3, 6)]);
    }

    /// The declaration of a test module (`mod tests;`, a ktest module behind its cfg) is test code.
    #[test]
    fn test_module_declarations_with_their_attributes() {
        let src = "mod real;\n#[cfg(not(bitsos_no_ktests))]\nmod around_ktest;\npub(crate) mod tests;\n#[cfg(test)]\nuse x::y;\n";
        assert_eq!(regions(src), [(2, 3), (4, 4), (5, 6)]);
    }

    /// `cfg(all(test, ..))` marks test code; `cfg(any(test, ..))` and `cfg_attr(test, ..)` do not.
    #[test]
    fn cfg_all_test_counts_and_cfg_any_or_cfg_attr_do_not() {
        let src = "#[cfg(all(test, feature = \"x\"))]\nfn a() {}\n#[cfg(any(test, unix))]\nfn b() {}\n#[cfg_attr(test, derive(Debug))]\nstruct C;\n";
        assert_eq!(regions(src), [(1, 2)]);
    }

    /// A test-only match arm or field ends at its comma or at the end of its block.
    #[test]
    fn an_attributed_match_arm_or_field_ends_at_its_comma_or_the_block() {
        let src = "fn f(x: u8) -> u8 {\n    match x {\n        #[cfg(test)]\n        0 => 1,\n        _ => 2,\n    }\n}\nstruct S {\n    #[cfg(test)]\n    seen: u8\n}\n";
        assert_eq!(regions(src), [(3, 4), (9, 10)]);
    }

    /// An inner attribute and a raw identifier named `test` are no test items.
    #[test]
    fn inner_attributes_and_raw_identifiers_are_not_items() {
        let src = "#![forbid(unsafe_code)]\nfn r#test() {}\n#[test]\nfn t() {}\n";
        assert_eq!(regions(src), [(3, 4)]);
    }

    /// A test item that never ends is refused.
    #[test]
    fn an_item_that_never_ends_is_refused() {
        let c = code("#[cfg(test)]\nmod tests {\n    fn t() {}\n").unwrap();
        assert!(test_regions(&c).err().unwrap().contains("never ends"));
    }
}
