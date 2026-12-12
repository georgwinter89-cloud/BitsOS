//! Wave 60: the file view's selection as Explorer keeps it: by name (a listing read again keeps what is still
//! there), with the anchor a Shift range starts from and the focus the arrow keys move. Click selects one,
//! Strg+click toggles one, Umschalt+click selects the range from the anchor (Strg+Umschalt adds it), Strg+A all,
//! the frame selects what it touches (with Strg: added to what was selected before it).

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sel {
    pub set: BTreeSet<OsString>,
    pub anchor: Option<OsString>,
    pub focus: Option<OsString>,
}

impl Sel {
    pub fn has(&self, n: &OsStr) -> bool {
        self.set.contains(n)
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn clear(&mut self) {
        self.set.clear();
        self.anchor = None;
    }

    /// Only `n`, which becomes anchor and focus.
    pub fn only(&mut self, n: &OsStr) {
        self.set = BTreeSet::from([n.to_os_string()]);
        self.anchor = Some(n.to_os_string());
        self.focus = Some(n.to_os_string());
    }

    /// The index of a name in `names` (the order shown).
    fn at(names: &[&OsStr], n: Option<&OsString>) -> Option<usize> {
        let n = n?;
        names.iter().position(|x| *x == n.as_os_str())
    }

    /// A click on item `i` of `names` with the modifiers held.
    pub fn click(&mut self, names: &[&OsStr], i: usize, ctrl: bool, shift: bool) {
        let Some(n) = names.get(i).copied() else { return };
        if shift {
            let from = Self::at(names, self.anchor.as_ref()).unwrap_or(i);
            let range = names[from.min(i)..=from.max(i)].iter().map(|s| s.to_os_string());
            if ctrl {
                self.set.extend(range);
            } else {
                self.set = range.collect();
            }
            self.focus = Some(n.to_os_string());
            return;
        }
        if ctrl {
            if !self.set.remove(n) {
                self.set.insert(n.to_os_string());
            }
            self.anchor = Some(n.to_os_string());
            self.focus = Some(n.to_os_string());
            return;
        }
        self.only(n);
    }

    pub fn all(&mut self, names: &[&OsStr]) {
        self.set = names.iter().map(|s| s.to_os_string()).collect();
        if self.focus.is_none() {
            self.focus = names.first().map(|s| s.to_os_string());
        }
    }

    /// The arrow keys: the focus moves by `delta` (clamped to the list); Umschalt selects the range from the
    /// anchor, Strg moves the focus alone, otherwise the new focus is the selection.
    pub fn step(&mut self, names: &[&OsStr], delta: isize, shift: bool, ctrl: bool) {
        if names.is_empty() {
            return;
        }
        let now = Self::at(names, self.focus.as_ref());
        let to = match now {
            Some(i) => (i as isize + delta).clamp(0, names.len() as isize - 1) as usize,
            None if delta < 0 => names.len() - 1,
            None => 0,
        };
        let n = names[to];
        if shift {
            if self.anchor.is_none() {
                self.anchor = Some(now.map_or(n, |i| names[i]).to_os_string());
            }
            let from = Self::at(names, self.anchor.as_ref()).unwrap_or(to);
            self.set = names[from.min(to)..=from.max(to)].iter().map(|s| s.to_os_string()).collect();
            self.focus = Some(n.to_os_string());
        } else if ctrl {
            self.focus = Some(n.to_os_string());
        } else {
            self.only(n);
        }
    }

    /// Strg+Leertaste: the focused item in or out of the selection.
    pub fn toggle_focus(&mut self) {
        if let Some(f) = self.focus.clone()
            && !self.set.remove(&f)
        {
            self.set.insert(f);
        }
    }

    /// The frame drawn on the empty area touches `framed`; `base` was selected when it began (kept with Strg).
    pub fn frame(&mut self, base: &BTreeSet<OsString>, framed: &[&OsStr], ctrl: bool) {
        let mut set: BTreeSet<OsString> = if ctrl { base.clone() } else { BTreeSet::new() };
        for n in framed {
            if ctrl && base.contains(*n) {
                set.remove(*n);
            } else {
                set.insert(n.to_os_string());
            }
        }
        self.set = set;
        if let Some(f) = framed.last() {
            self.focus = Some(f.to_os_string());
            self.anchor = framed.first().map(|s| s.to_os_string());
        }
    }

    /// What is gone after the folder was read again leaves the selection (and the anchor and focus with it).
    pub fn keep_only(&mut self, names: &[&OsStr]) {
        self.set.retain(|n| names.contains(&n.as_os_str()));
        let gone = |x: &Option<OsString>| x.as_ref().is_some_and(|n| !names.contains(&n.as_os_str()));
        if gone(&self.anchor) {
            self.anchor = None;
        }
        if gone(&self.focus) {
            self.focus = None;
        }
    }
}

#[cfg(test)]
#[path = "files_select_tests.rs"]
mod tests;
