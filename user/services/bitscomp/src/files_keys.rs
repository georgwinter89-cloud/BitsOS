//! Wave 60: the file view's keys, as Explorer has them: the arrows (with Umschalt a range, with Strg the focus
//! alone), Pos1/Ende, Bild auf/ab, Enter opens, Rücktaste and Alt+Links back, Alt+Rechts forward, Alt+Oben one
//! level up, F2 renames, Entf into the Papierkorb, Strg+A/C/X/V, Strg+Umschalt+C copies the path,
//! Strg+Umschalt+N makes a folder, Alt+Enter the properties, F5 reads again, Strg+L, F4 and Alt+D the address
//! line, Strg+F, Strg+E and F3 the search, Umschalt+F10 and the menu key the context menu, Strg+Umschalt+2/6/7 the
//! views; letters jump to a name. A field being edited takes its keys first, a menu before everything.

use std::time::Duration;

use smithay::input::keyboard::Keysym as K;

use crate::files_field::Field;
use crate::files_input::Mods;
use crate::files_look::{Hit, Mode};
use crate::files_menu::Kind;
use crate::files_model::{Clip, Cmd, Focus, PasteTo, Place, View};

/// Typed letters that follow each other within this time are one name to jump to (Explorer's type-ahead).
const TYPE_AHEAD: Duration = Duration::from_millis(1000);

impl View {
    /// A key pressed (`text`: what it types), at event time `time`.
    pub fn key(&mut self, sym: K, text: &str, m: Mods, time: Duration) -> Vec<Cmd> {
        if self.shown_job().is_some_and(|j| j.question.is_some()) {
            return self.question_key(sym, m.shift);
        }
        if self.shown_job().is_some_and(crate::files_jobs::JobView::asks_forever) {
            return self.forever_key(sym);
        }
        if self.pick.is_some() {
            return match self.pick_key(sym) {
                Some(out) => out,
                None => self.field_key(sym, text, m),
            };
        }
        if let Some(out) = self.menu_key(sym) {
            return out;
        }
        if self.props.is_some() && matches!(sym, K::Escape | K::Return | K::KP_Enter) {
            self.props = None;
            return Vec::new();
        }
        if self.shown_job().is_some_and(|j| j.end.is_some()) {
            match sym {
                K::Escape => return self.copy_escape(),
                K::Return | K::KP_Enter => return self.copy_enter(),
                _ => {}
            }
        }
        match self.focus {
            Focus::Address | Focus::Search | Focus::Rename | Focus::Name | Focus::Pick => self.field_key(sym, text, m),
            Focus::List => self.list_key(sym, text, m, time),
        }
    }

    /// The field that has the keys.
    pub(crate) fn field(&mut self) -> Option<&mut Field> {
        match self.focus {
            Focus::Address => self.address.as_mut(),
            Focus::Search => Some(&mut self.search),
            Focus::Rename => self.rename.as_mut().map(|(_, f)| f),
            Focus::Name => self.dialog.as_mut().map(|d| &mut d.name),
            Focus::Pick => self.pick.as_mut().map(|p| &mut p.search),
            Focus::List => None,
        }
    }

    fn field_key(&mut self, sym: K, text: &str, m: Mods) -> Vec<Cmd> {
        let focus = self.focus;
        match sym {
            K::Return | K::KP_Enter => {
                return match focus {
                    Focus::Address => {
                        let t = self.address.as_ref().map(|f| f.text().to_string()).unwrap_or_default();
                        self.address_go(&t)
                    }
                    Focus::Rename => self.commit_rename(),
                    _ => {
                        self.focus = Focus::List;
                        Vec::new()
                    }
                };
            }
            K::Escape => {
                match focus {
                    Focus::Address => self.address = None,
                    Focus::Rename => self.rename = None,
                    _ => self.search = Field::default(),
                }
                self.focus = Focus::List;
                return Vec::new();
            }
            K::Tab | K::ISO_Left_Tab => {
                if focus == Focus::Rename {
                    return self.commit_rename();
                }
                self.address = None;
                self.focus = Focus::List;
                return Vec::new();
            }
            _ => {}
        }
        if m.ctrl && !m.alt {
            match sym {
                K::a | K::A => self.field().into_iter().for_each(Field::select_all),
                K::v | K::V => return vec![Cmd::Paste(PasteTo::Field)],
                K::c | K::C => {
                    let t = self.field().map(|f| f.look(true)).and_then(|l| l.sel.map(|(a, b)| l.text.chars().skip(a).take(b - a).collect::<String>()));
                    return t.filter(|t| !t.is_empty()).map(|t| vec![Cmd::Clip(Clip::Text(t))]).unwrap_or_default();
                }
                _ => {}
            }
            return Vec::new();
        }
        let shift = m.shift;
        let Some(f) = self.field() else { return Vec::new() };
        match sym {
            K::BackSpace => f.backspace(),
            K::Delete | K::KP_Delete => f.delete(),
            K::Left | K::KP_Left => f.go(shift, |e| e.left()),
            K::Right | K::KP_Right => f.go(shift, |e| e.right()),
            K::Home | K::KP_Home => f.go(shift, |e| e.home()),
            K::End | K::KP_End => f.go(shift, |e| e.end()),
            _ if !text.is_empty() && !m.alt && !m.logo => f.insert(text),
            _ => {}
        }
        if focus == Focus::Search {
            self.sel.keep_only(&[]);
            self.scroll = 0.0;
        }
        if focus == Focus::Pick {
            self.pick_filtered();
        }
        Vec::new()
    }


    fn list_key(&mut self, sym: K, text: &str, m: Mods, time: Duration) -> Vec<Cmd> {
        let (ctrl, shift, alt) = (m.ctrl, m.shift, m.alt);
        if alt && !ctrl {
            return match sym {
                K::Left | K::KP_Left => self.go_back(),
                K::Right | K::KP_Right => self.go_forward(),
                K::Up | K::KP_Up => self.go_up(),
                K::Return | K::KP_Enter => self.props_of(self.pc_sel.filter(|_| matches!(self.place, Place::Pc | Place::Start))),
                K::d | K::D => {
                    self.begin_address();
                    Vec::new()
                }
                _ => Vec::new(),
            };
        }
        if ctrl && shift {
            return match sym {
                K::n | K::N => self.new_folder(),
                K::c | K::C => self.copy_path(),
                K::at | K::_2 | K::quotedbl => self.mode_key(Mode::Icons),
                K::ampersand | K::_6 => self.mode_key(Mode::Details),
                K::slash | K::_7 => self.mode_key(Mode::Tiles),
                _ => self.move_key(sym, shift, ctrl),
            };
        }
        if ctrl {
            return match sym {
                K::a | K::A => {
                    self.with_sel(|sel, names| sel.all(names));
                    Vec::new()
                }
                K::c | K::C => self.copy_selected(false),
                K::x | K::X => self.copy_selected(true),
                K::v | K::V => self.paste(),
                K::l | K::L => {
                    self.begin_address();
                    Vec::new()
                }
                K::f | K::F | K::e | K::E => {
                    self.begin_search();
                    Vec::new()
                }
                K::r | K::R => self.refresh(),
                K::space => {
                    self.sel.toggle_focus();
                    Vec::new()
                }
                _ => self.move_key(sym, shift, ctrl),
            };
        }
        match sym {
            K::Return | K::KP_Enter => self.open_focused(),
            K::BackSpace => self.go_back(),
            K::F2 => {
                self.begin_rename();
                Vec::new()
            }
            K::Delete | K::KP_Delete => self.delete_selected(),
            K::F5 => self.refresh(),
            K::F4 => {
                self.begin_address();
                Vec::new()
            }
            K::F3 => {
                self.begin_search();
                Vec::new()
            }
            K::Escape => self.escape(),
            K::Menu | K::F10 if sym == K::Menu || shift => {
                let at = self.focus_cell_corner();
                if self.selected().is_empty() {
                    self.open_menu(Kind::Empty, at);
                } else {
                    self.open_menu(Kind::Item, at);
                }
                Vec::new()
            }
            _ => {
                let moved = self.move_key(sym, shift, ctrl);
                if moved.is_empty() && !text.is_empty() && text.chars().all(|c| !c.is_control()) {
                    self.type_ahead(text, time);
                }
                moved
            }
        }
    }

    fn mode_key(&mut self, m: Mode) -> Vec<Cmd> {
        self.set_mode(m);
        Vec::new()
    }

    /// Enter: the selection opens; on Dieser PC the chosen tile.
    fn open_focused(&mut self) -> Vec<Cmd> {
        match (&self.place, self.pc_sel) {
            (Place::Pc | Place::Start, Some(h)) => self.open_tile(h),
            _ => self.open_selected(),
        }
    }

    /// The arrows, Pos1, Ende and the page keys (on Dieser PC they walk the tiles).
    fn move_key(&mut self, sym: K, shift: bool, ctrl: bool) -> Vec<Cmd> {
        if matches!(self.place, Place::Pc | Place::Start) {
            self.pc_step(sym);
            return Vec::new();
        }
        // Rows step a row down and a cell to the right; Kompakt's columns (BitsOS) a cell down and a column right.
        let ((down, right), page) = self.grid().map_or(((1, 1), 1), |g| (g.steps(), g.page()));
        let n = self.names().len() as isize;
        let grid = self.mode != Mode::Details;
        let d = match sym {
            K::Down | K::KP_Down => down,
            K::Up | K::KP_Up => -down,
            K::Right | K::KP_Right if grid => right,
            K::Left | K::KP_Left if grid => -right,
            K::Page_Down | K::KP_Page_Down => page,
            K::Page_Up | K::KP_Page_Up => -page,
            K::Home | K::KP_Home => -n,
            K::End | K::KP_End => n,
            _ => return Vec::new(),
        };
        self.with_sel(|sel, names| sel.step(names, d, shift, ctrl));
        self.reveal_focus();
        Vec::new()
    }

    /// The tiles of Dieser PC in order: the pinned folders, then the drives.
    fn pc_step(&mut self, sym: K) {
        let tiles: Vec<Hit> = (0..self.pc.pinned.len()).map(Hit::Pinned).chain((0..if self.place == Place::Pc { self.pc.drives.len() } else { 0 }).map(Hit::Drive)).collect();
        if tiles.is_empty() {
            return;
        }
        let at = self.pc_sel.and_then(|h| tiles.iter().position(|t| *t == h));
        let d: isize = match sym {
            K::Right | K::Down | K::KP_Right | K::KP_Down => 1,
            K::Left | K::Up | K::KP_Left | K::KP_Up => -1,
            K::Home | K::KP_Home => -(tiles.len() as isize),
            K::End | K::KP_End => tiles.len() as isize,
            _ => return,
        };
        let to = match at {
            Some(i) => (i as isize + d).clamp(0, tiles.len() as isize - 1) as usize,
            None => 0,
        };
        self.pc_sel = Some(tiles[to]);
    }

    /// Letters typed one after the other jump to the first name that begins with them.
    fn type_ahead(&mut self, text: &str, time: Duration) {
        let fresh = self.typed.1.is_none_or(|t| time < t || time - t > TYPE_AHEAD);
        if fresh {
            self.typed.0.clear();
        }
        self.typed = (format!("{}{}", self.typed.0, text.to_lowercase()), Some(time));
        let want = self.typed.0.clone();
        let hit = self.shown().iter().find(|e| e.name.shown.to_lowercase().starts_with(&want)).map(|e| e.name.raw.clone());
        if let Some(n) = hit {
            self.sel.only(&n);
            self.reveal_focus();
        }
    }

    /// Where the menu key opens the menu: the focused item's cell, else the content's corner.
    fn focus_cell_corner(&self) -> (f32, f32) {
        if self.bits.is_some() {
            return self.bits_focus_corner();
        }
        let Some((_, lay)) = self.laid_out() else { return (0.0, 0.0) };
        let names = self.names();
        let i = self.sel.focus.as_ref().and_then(|f| names.iter().position(|n| *n == f.as_os_str()));
        match i.and_then(|i| lay.body.cell_of(i)) {
            Some(r) => (r.x + 24.0, r.bottom()),
            None => (crate::files_layout::NAV_W + 24.0, crate::files_layout::BAR_H + crate::files_layout::ROW_H + 24.0),
        }
    }
}

#[cfg(test)]
#[path = "files_keys_tests.rs"]
mod tests;
