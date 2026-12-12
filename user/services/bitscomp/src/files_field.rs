//! Wave 60: a text field of the file view (the address line, the search, a name being renamed): the address bar's
//! `Edit` and a selected range, as Explorer's fields have it (the whole path selected when the address line opens,
//! the name without its extension when F2 renames; typing replaces what is selected).

use crate::address::Edit;
use crate::files_look::FieldLook;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    pub e: Edit,
    /// The other end of the selection (the cursor is the one end).
    pub anchor: Option<usize>,
}

impl Field {
    pub fn new(text: &str) -> Field {
        let mut e = Edit { text: text.to_string(), ..Default::default() };
        e.end();
        Field { e, anchor: None }
    }

    /// The text with `from..to` (characters) selected and the cursor at `to`.
    pub fn selecting(text: &str, from: usize, to: usize) -> Field {
        let mut f = Field::new(text);
        f.e.cursor = to;
        f.anchor = (from != to).then_some(from);
        f
    }

    pub fn text(&self) -> &str {
        &self.e.text
    }

    fn range(&self) -> Option<(usize, usize)> {
        self.anchor.filter(|a| *a != self.e.cursor).map(|a| (a.min(self.e.cursor), a.max(self.e.cursor)))
    }

    /// Removes the selected characters (true when there were any).
    fn cut_selection(&mut self) -> bool {
        let Some((a, b)) = self.range() else {
            self.anchor = None;
            return false;
        };
        let chars: Vec<char> = self.e.text.chars().collect();
        self.e.text = chars[..a].iter().chain(&chars[b..]).collect();
        self.e.cursor = a;
        self.anchor = None;
        true
    }

    pub fn insert(&mut self, s: &str) {
        self.cut_selection();
        for c in s.chars().filter(|c| !c.is_control()) {
            self.e.insert(c);
        }
    }

    pub fn backspace(&mut self) {
        if !self.cut_selection() {
            self.e.backspace();
        }
    }

    pub fn delete(&mut self) {
        if !self.cut_selection() {
            self.e.delete();
        }
    }

    /// A cursor move; with Umschalt the selection follows it.
    pub fn go(&mut self, shift: bool, f: impl FnOnce(&mut Edit)) {
        if shift && self.anchor.is_none() {
            self.anchor = Some(self.e.cursor);
        }
        f(&mut self.e);
        if !shift {
            self.anchor = None;
        }
    }

    pub fn select_all(&mut self) {
        self.e.end();
        self.anchor = Some(0);
    }

    pub fn look(&self, focused: bool) -> FieldLook {
        FieldLook { text: self.e.text.clone(), cursor: self.e.cursor, sel: self.range(), focused }
    }
}
