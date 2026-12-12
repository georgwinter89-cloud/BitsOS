//! Wave 61: the BitsOS look's keys, as KDE's Dolphin has them: F3 splits the view (and closes the split), Tab
//! switches its side, F7 the folder tree, F9 the places, F11 the information panel, Strg+H hidden files, Strg+L
//! and F6 the address as text (with its completion: Pfeil runter and hoch, Tab, Enter, Esc), Strg+1/2/3 Symbole,
//! Kompakt and Details, Alt+Pos1 the person's folder, Strg+F the search. Everything both looks have alike (F2,
//! Entf, Strg+C/X/V, Strg+A, Alt+Links/Rechts, Alt+Hoch, F5, Enter, the arrows, a menu's and a question's keys)
//! is the view's own (files_keys). The Windows look's keys that Dolphin gives another meaning are not taken: F4
//! (Dolphin's terminal), Strg+Umschalt+2/6/7 (Explorer's views).

use std::time::Duration;

use smithay::input::keyboard::Keysym as K;

use crate::files_bits::BitsCmd;
use crate::files_input::Mods;
use crate::files_look::Mode;
use crate::files_model::{Cmd, Focus, Place, View};

impl View {
    /// A key in the BitsOS look (`text`: what it types), at event time `time`.
    pub fn bits_key(&mut self, sym: K, text: &str, m: Mods, time: Duration) -> Vec<Cmd> {
        // The copy card's question and "Endgültig löschen?" (View::asks) are modal as in the Windows look.
        let modal = self.asks() || self.menu.is_some() || self.props.is_some() || self.pick.is_some();
        if modal {
            return self.key(sym, text, m, time);
        }
        if self.focus == Focus::Address {
            return self.address_key(sym, text, m, time);
        }
        if self.focus != Focus::List {
            return self.key(sym, text, m, time);
        }
        let (ctrl, shift, alt) = (m.ctrl, m.shift, m.alt);
        let plain = !ctrl && !shift && !alt;
        match sym {
            K::F3 if plain => self.toggle_split(),
            K::Tab | K::ISO_Left_Tab if !ctrl && !alt && self.b().split() => vec![Cmd::Bits(BitsCmd::Swap)],
            K::F7 if plain => {
                let b = self.b_mut();
                b.tree_on = !b.tree_on;
                self.tree_follow()
            }
            K::F9 if plain => {
                let b = self.b_mut();
                b.places = !b.places;
                Vec::new()
            }
            K::F11 if plain => {
                let b = self.b_mut();
                b.info = !b.info;
                Vec::new()
            }
            K::F6 if plain => {
                self.begin_address();
                self.complete_typed()
            }
            K::l | K::L if ctrl && !alt => {
                self.begin_address();
                self.complete_typed()
            }
            K::h | K::H if ctrl && !alt && !shift => self.bits_hidden(),
            K::_1 | K::_2 | K::_3 if ctrl && !alt && !shift => {
                let mode = match sym {
                    K::_1 => Mode::Icons,
                    K::_2 => Mode::Tiles,
                    _ => Mode::Details,
                };
                self.set_mode(mode);
                Vec::new()
            }
            K::Home | K::KP_Home if alt && !ctrl => self.go(Place::Folder(self.home.clone())),
            K::F4 if plain => Vec::new(),
            K::at | K::_2 | K::quotedbl | K::ampersand | K::_6 | K::slash | K::_7 if ctrl && shift => Vec::new(),
            _ => self.key(sym, text, m, time),
        }
    }

    /// Keys while the address is text: the completion's first, then the field's (files_keys), Enter goes.
    fn address_key(&mut self, sym: K, text: &str, m: Mods, time: Duration) -> Vec<Cmd> {
        match sym {
            K::Down | K::KP_Down if self.complete_step(1) => return Vec::new(),
            K::Up | K::KP_Up if self.complete_step(-1) => return Vec::new(),
            K::Tab if !m.shift && self.complete_tab() => return self.complete_typed(),
            K::Return | K::KP_Enter => return self.bits_address_go(),
            K::Escape => {
                self.b_mut().complete = Default::default();
                return self.key(sym, text, m, time);
            }
            _ => {}
        }
        let before = self.address.as_ref().map(|f| f.text().to_string());
        let mut out = self.key(sym, text, m, time);
        if self.address.is_some() && self.address.as_ref().map(|f| f.text().to_string()) != before {
            out.extend(self.complete_typed());
        }
        out
    }

    /// F3 and "Teilen": a second pane at this pane's place, read by the engine; again: the other pane goes.
    pub fn toggle_split(&mut self) -> Vec<Cmd> {
        if self.b().split() {
            self.b_mut().parked = None;
            self.b_mut().side = 0;
            return Vec::new();
        }
        let p = crate::files_bits::Parked::like(self);
        self.b_mut().parked = Some(Box::new(p));
        vec![Cmd::Bits(BitsCmd::ListParked)]
    }

    /// Strg+H: hidden files in both panes and the tree.
    pub fn bits_hidden(&mut self) -> Vec<Cmd> {
        let mut out = self.toggle_hidden();
        if self.b().split() {
            out.push(Cmd::Bits(BitsCmd::ListParked));
        }
        out.extend(self.tree_reread());
        out
    }
}

#[cfg(test)]
#[path = "files_bits_keys_tests.rs"]
mod tests;
