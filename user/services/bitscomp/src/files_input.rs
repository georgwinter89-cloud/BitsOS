//! Wave 60: the mouse in the file view, as Explorer has it: a click selects (Strg toggles, Umschalt selects the
//! range), a double click opens, a frame drawn on the empty area selects what it touches, the right button opens
//! the menu of what is under it, dragging items onto a folder (in the content, the navigation pane or Dieser PC)
//! moves them within one drive and copies them to another (Strg copies, Umschalt moves; onto the Papierkorb
//! deletes), the wheel scrolls three rows. A button acts on release over the same part. Coordinates are design px.

use std::time::Duration;

use bitsfiles::Op;

use crate::files_layout::{Layout, Metrics, layout};
use crate::files_look::{Btn, Hit, Look, Tool};
use crate::files_menu::Kind;
use crate::files_model::{Cmd, Focus, Place, Press, View};
use crate::files_text as words;

pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
/// Design px a press moves before it becomes a drag or a frame (bitscomp's `drag_threshold`, 6 logical px).
pub const DRAG_START: f32 = 6.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
}

/// What a drop does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drop {
    Move,
    Copy,
    Delete,
}

/// Explorer's rule for a drag: onto the Papierkorb deletes; Strg copies, Umschalt moves; else within one drive
/// (the same letter) it moves and onto another drive it copies.
pub fn drop_rule(from: Option<char>, to: Option<char>, trash: bool, m: Mods) -> Drop {
    if trash {
        Drop::Delete
    } else if m.ctrl {
        Drop::Copy
    } else if m.shift || (from.is_some() && from == to) {
        Drop::Move
    } else {
        Drop::Copy
    }
}

impl View {
    pub fn laid_out(&self) -> Option<(Look, Layout)> {
        let look = self.look()?;
        let lay = layout(&look, &Metrics::new(&look.geo));
        Some((look, lay))
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        if self.bits.is_some() {
            return self.bits_hit(x, y);
        }
        let (look, lay) = self.laid_out()?;
        lay.hit(&look, x, y)
    }

    /// The place a Dieser PC tile or a navigation row stands for.
    pub fn tile_place(&self, h: Hit) -> Option<Place> {
        match h {
            Hit::Pinned(i) => self.pc.pinned.get(i).map(|p| Place::Folder(p.path.clone())),
            Hit::Drive(i) => self.pc.drives.get(i).map(|d| Place::Folder(d.root.clone())),
            Hit::Nav(i) => self.nav().into_iter().nth(i).map(|(_, p)| p),
            _ => None,
        }
    }

    pub fn open_tile(&mut self, h: Hit) -> Vec<Cmd> {
        self.tile_place(h).map(|p| self.go(p)).unwrap_or_default()
    }

    /// Where a drop on `h` goes: a folder item, a folder's or drive's row or tile, the Papierkorb.
    fn drop_target(&self, h: Option<Hit>) -> Option<Place> {
        match h? {
            Hit::Item(i) => self.shown().get(i).filter(|e| e.folder_like() && !self.sel.has(&e.name.raw)).map(|e| Place::Folder(e.path.clone())),
            h @ (Hit::Nav(_) | Hit::Pinned(_) | Hit::Drive(_)) => self.tile_place(h).filter(|p| matches!(p, Place::Folder(_) | Place::Trash)),
            Hit::Bits(b) => self.bits_drop_target(b),
            _ => None,
        }
    }

    fn letter(&self, p: &std::path::Path) -> Option<char> {
        self.drive_of(p).map(|d| d.letter.as_char())
    }

    /// What a drop onto the place under the pointer would do (None: nothing there takes it).
    pub fn drop_now(&self, m: Mods) -> Option<(Drop, Place)> {
        let to = self.drop_target(self.hover)?;
        let from = self.folder().and_then(|f| self.letter(f));
        let rule = match &to {
            Place::Trash => drop_rule(from, None, true, m),
            Place::Folder(p) => drop_rule(from, self.letter(p), false, m),
            _ => return None,
        };
        if let Place::Folder(p) = &to
            && Some(p.as_path()) == self.folder()
        {
            return None;
        }
        Some((rule, to))
    }

    pub fn drag_text(&self) -> String {
        let n = self.sel.len();
        match self.drop_now(self.drag_mods) {
            Some((Drop::Delete, _)) => "In den Papierkorb verschieben".into(),
            Some((d, to)) => format!("Nach „{}“ {}", self.place_name(&to), if d == Drop::Move { "verschieben" } else { "kopieren" }),
            None => words::elements(n),
        }
    }

    pub fn motion(&mut self, x: f32, y: f32, m: Mods) -> Vec<Cmd> {
        self.pointer = (x, y);
        self.drag_mods = m;
        self.hover = self.hit_at(x, y);
        let mut out = Vec::new();
        if let Some(Hit::Menu(level, i)) = self.hover {
            out.extend(self.menu_hover(level, i));
        }
        let mut drag = None;
        let mut frame = None;
        match &mut self.press {
            Some(Press::Item { at, item, dragging, .. }) => {
                if !*dragging && dist(*at, (x, y)) > DRAG_START {
                    *dragging = true;
                    drag = Some(*item);
                }
            }
            Some(Press::Frame { at, base, ctrl, moved }) => {
                if dist(*at, (x, y)) > DRAG_START {
                    *moved = true;
                }
                if *moved {
                    frame = Some((*at, base.clone(), *ctrl));
                }
            }
            _ => {}
        }
        // A drag takes what is selected; an item dragged that was not selected becomes the selection.
        if let Some(item) = drag
            && let Some(n) = self.shown().get(item).map(|e| e.name.raw.clone())
            && !self.sel.has(&n)
        {
            self.sel.only(&n);
        }
        if let Some((at, base, ctrl)) = frame {
            self.frame_select(at, base, ctrl);
        }
        out
    }

    fn frame_select(&mut self, at: (f32, f32), base: std::collections::BTreeSet<std::ffi::OsString>, ctrl: bool) {
        let (p, q) = (at, self.pointer);
        let r = crate::files_layout::R::new(p.0.min(q.0), p.1.min(q.1), (p.0 - q.0).abs(), (p.1 - q.1).abs());
        let framed = if self.bits.is_some() {
            self.bits_framed(&r)
        } else {
            let Some((_, lay)) = self.laid_out() else { return };
            lay.body.framed(&r)
        };
        self.with_sel(|sel, names| {
            let hit: Vec<&std::ffi::OsStr> = framed.iter().filter_map(|i| names.get(*i).copied()).collect();
            sel.frame(&base, &hit, ctrl);
        });
    }

    pub fn press(&mut self, x: f32, y: f32, button: u32, m: Mods, time: Duration) -> Vec<Cmd> {
        self.pointer = (x, y);
        let hit = self.hit_at(x, y);
        let mut out = Vec::new();
        // "Anderes Programm wählen …" is modal: only its own parts take a press.
        if self.pick.is_some() {
            let double = button == BTN_LEFT && self.double_click(hit, time, (x, y));
            return match hit {
                Some(Hit::Pick(h)) if button == BTN_LEFT => self.pick_press(h, double),
                _ => out,
            };
        }
        if self.menu.is_some() && !matches!(hit, Some(Hit::Menu(..))) {
            self.menu = None;
            return out;
        }
        if self.rename.is_some() && !matches!(hit, Some(Hit::Item(_))) {
            out.extend(self.commit_rename());
        }
        if self.address.is_some() && !matches!(hit, Some(Hit::Address | Hit::Crumb(_))) {
            self.address = None;
            self.focus = Focus::List;
        }
        if button == BTN_RIGHT {
            out.extend(self.right_press(hit, (x, y)));
            return out;
        }
        if button != BTN_LEFT {
            return out;
        }
        let double = self.double_click(hit, time, (x, y));
        match hit {
            Some(Hit::Item(i)) => {
                if self.rename.as_ref().is_some_and(|(n, _)| self.shown().get(i).is_some_and(|e| e.name.raw == *n)) {
                    return out;
                }
                if self.rename.is_some() {
                    out.extend(self.commit_rename());
                }
                self.focus = Focus::List;
                let Some(name) = self.names().get(i).map(|n| n.to_os_string()) else { return out };
                if double {
                    self.sel.only(&name);
                    out.extend(self.open_selected());
                    return out;
                }
                let defer = !m.ctrl && !m.shift && self.sel.has(&name) && self.sel.len() > 1;
                if !defer {
                    self.with_sel(|sel, names| sel.click(names, i, m.ctrl, m.shift));
                }
                self.press = Some(Press::Item { at: (x, y), item: i, defer, dragging: false });
            }
            Some(Hit::Empty) => {
                self.focus = Focus::List;
                self.pc_sel = None;
                if !m.ctrl && !m.shift {
                    self.sel.clear();
                }
                self.press = Some(Press::Frame { at: (x, y), base: self.sel.set.clone(), ctrl: m.ctrl, moved: false });
            }
            Some(h @ (Hit::Pinned(_) | Hit::Drive(_))) => {
                self.pc_sel = Some(h);
                if double {
                    out.extend(self.open_tile(h));
                } else {
                    self.press = Some(Press::Part(h));
                }
            }
            Some(h) => self.press = Some(Press::Part(h)),
            None => {}
        }
        out
    }

    /// Whether a left press on `hit` at `time` is the second of a double click (and remembers it otherwise).
    fn double_click(&mut self, hit: Option<Hit>, time: Duration, (x, y): (f32, f32)) -> bool {
        let double = self.last_click.as_ref().is_some_and(|(h, t, p)| Some(*h) == hit && crate::zones::is_double(Some((*t, (p.0 as f64, p.1 as f64))), time, (x as f64, y as f64), DRAG_START as f64));
        self.last_click = if double { None } else { hit.map(|h| (h, time, (x, y))) };
        double
    }

    fn right_press(&mut self, hit: Option<Hit>, at: (f32, f32)) -> Vec<Cmd> {
        match hit {
            Some(Hit::Item(i)) => {
                if let Some(n) = self.shown().get(i).map(|e| e.name.raw.clone())
                    && !self.sel.has(&n)
                {
                    self.sel.only(&n);
                }
                self.open_menu(Kind::Item, at);
            }
            Some(Hit::Empty) => {
                self.sel.clear();
                self.open_menu(Kind::Empty, at);
            }
            Some(h @ (Hit::Pinned(_) | Hit::Drive(_))) => {
                self.pc_sel = Some(h);
                self.open_menu(Kind::Tile(h), at);
            }
            _ => {}
        }
        Vec::new()
    }

    pub fn release(&mut self, x: f32, y: f32, button: u32, m: Mods) -> Vec<Cmd> {
        self.pointer = (x, y);
        if button != BTN_LEFT {
            return Vec::new();
        }
        let hit = self.hit_at(x, y);
        match self.press.take() {
            Some(Press::Item { dragging: true, .. }) => {
                self.hover = hit;
                self.drop_selection(m)
            }
            Some(Press::Item { item, defer: true, .. }) => {
                if let Some(n) = self.shown().get(item).map(|e| e.name.raw.clone()) {
                    self.sel.only(&n);
                }
                Vec::new()
            }
            Some(Press::Part(h)) if hit == Some(h) => self.click(h),
            _ => Vec::new(),
        }
    }

    fn drop_selection(&mut self, m: Mods) -> Vec<Cmd> {
        let Some((rule, to)) = self.drop_now(m) else { return Vec::new() };
        let sources = self.selected_paths();
        if sources.is_empty() {
            return Vec::new();
        }
        match (rule, to) {
            (Drop::Delete, _) => self.start_job(Op::Delete { paths: sources }),
            (Drop::Move, Place::Folder(to)) => self.start_job(Op::Move { sources, to }),
            (Drop::Copy, Place::Folder(to)) => self.start_job(Op::Copy { sources, to, room: self.room.kind() }),
            _ => Vec::new(),
        }
    }

    /// A click (press and release over the same part).
    pub fn click(&mut self, h: Hit) -> Vec<Cmd> {
        match h {
            Hit::Tool(t) => self.tool(t),
            Hit::Back => self.go_back(),
            Hit::Forward => self.go_forward(),
            Hit::Up => self.go_up(),
            Hit::Refresh => self.refresh(),
            Hit::Address => {
                self.begin_address();
                Vec::new()
            }
            Hit::Crumb(i) => self.crumbs().1.into_iter().nth(i).map(|(_, p)| self.go(p)).unwrap_or_default(),
            Hit::Search => {
                self.begin_search();
                Vec::new()
            }
            Hit::Nav(i) => self.nav().into_iter().nth(i).map(|(_, p)| self.go(p)).unwrap_or_default(),
            Hit::Column(c) => {
                self.sort_by(crate::files_model_look::by_of(c));
                Vec::new()
            }
            Hit::StatusView(m) => {
                self.set_mode(m);
                Vec::new()
            }
            Hit::Menu(level, i) => self.menu_act(level, i),
            Hit::Pick(p) => self.pick_click(p),
            Hit::Choice(_) | Hit::ForAll | Hit::Button(_) => self.copy_hit(h),
            Hit::PropsClose => {
                self.props = None;
                Vec::new()
            }
            Hit::Bits(b) => self.bits_click(b),
            Hit::Pinned(_) | Hit::Drive(_) | Hit::Item(_) | Hit::Empty | Hit::Panel => Vec::new(),
        }
    }

    /// The command bar's buttons; the three lists open under their button.
    pub fn tool(&mut self, t: Tool) -> Vec<Cmd> {
        let below = |v: &View| {
            v.laid_out().and_then(|(_, lay)| lay.tools.iter().find(|(x, _)| *x == t).map(|(_, r)| (r.x, r.bottom() + 4.0))).unwrap_or((0.0, 0.0))
        };
        match t {
            Tool::New => {
                let at = below(self);
                self.open_menu(Kind::New, at);
                Vec::new()
            }
            Tool::Sort => {
                let at = below(self);
                self.open_menu(Kind::Sort, at);
                Vec::new()
            }
            Tool::View => {
                let at = below(self);
                self.open_menu(Kind::View, at);
                Vec::new()
            }
            Tool::Cut => self.copy_selected(true),
            Tool::Copy => self.copy_selected(false),
            Tool::Paste => self.paste(),
            Tool::Rename => {
                self.begin_rename();
                Vec::new()
            }
            Tool::Delete => self.delete_selected(),
            Tool::Details => {
                self.pane = !self.pane;
                Vec::new()
            }
        }
    }

    /// The address line in edit mode (a click, Strg+L, F4, Alt+D): the path, all of it selected.
    pub fn begin_address(&mut self) {
        let mut f = crate::files_field::Field::new(&self.address_text());
        f.select_all();
        self.address = Some(f);
        self.focus = Focus::Address;
        self.menu = None;
    }

    /// The search field (a click, Strg+F, Strg+E, F3): what it holds, all of it selected.
    pub fn begin_search(&mut self) {
        self.focus = Focus::Search;
        self.search.select_all();
    }

    /// Esc: the menu, the properties, the copy window's question or result, a field, then the selection.
    pub fn escape(&mut self) -> Vec<Cmd> {
        if self.menu.is_some() {
            self.menu = None;
        } else if self.props.is_some() {
            self.props = None;
        } else if self.shown_job().is_some_and(|j| j.end.is_some() || j.question.is_some()) {
            return self.copy_escape();
        } else if self.press.take().is_some() {
        } else {
            self.sel.clear();
        }
        Vec::new()
    }

    /// Enter in the copy window: the question's focused part (`question_key`), a result's "Schließen".
    pub fn copy_enter(&mut self) -> Vec<Cmd> {
        match self.shown_job() {
            Some(j) if j.question.is_some() => self.question_key(smithay::input::keyboard::Keysym::Return, false),
            Some(j) if j.asks_forever() => self.forever_key(smithay::input::keyboard::Keysym::Return),
            Some(j) if j.end.is_some() => self.copy_hit(Hit::Button(Btn::Close)),
            _ => Vec::new(),
        }
    }
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}
