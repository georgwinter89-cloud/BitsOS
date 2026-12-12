//! Wave 60: the file view's menus. A file's and a folder's context menu as Ordner.dc.html draws it (Öffnen,
//! Öffnen mit and its programs, Ausschneiden, Kopieren, Pfad kopieren, Umbenennen, In den Papierkorb,
//! Eigenschaften, each with Explorer's key), the empty area's (Neu, Einfügen, Sortieren, Ansicht, Aktualisieren)
//! and the command bar's lists (Neu, Sortieren, Ansicht) in the same look. The BitsOS look names the same entries
//! with Dolphin's words (Georg 28.11.: "Speicherort kopieren", "Umbenennen …", "In den Papierkorb verschieben").
//! Each entry says what it does (`Act`); `menu_act` does it.

use bitsfiles::{By, Order};

use crate::files_look::{EntryLook, Hit, Mark, MenuIcon, MenuLook, Mode};
use crate::files_model::{Cmd, Place, View};
use crate::files_bits_text as bw;

pub const MENU_W: f32 = 300.0;
pub const SUB_W: f32 = 280.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The selection's menu (a file, a folder, several).
    Item,
    Empty,
    New,
    Sort,
    View,
    OpenWith,
    /// A pinned folder's or a drive's tile on Dieser PC.
    Tile(Hit),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub kind: Kind,
    pub at: (f32, f32),
    pub hl: Option<usize>,
    /// The open submenu: the entry it belongs to and its kind, its highlighted entry.
    pub sub: Option<(usize, Kind, Option<usize>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Open,
    OpenWith(usize),
    /// "Anderes Programm wählen …": its dialog opens (files_pick).
    Other,
    Sub(Kind),
    Cut,
    Copy,
    CopyPath,
    Rename,
    Delete,
    Props,
    NewFolder,
    Paste,
    SortBy(By),
    Descending(bool),
    Mode(Mode),
    Hidden,
    Refresh,
    Sep,
    /// A line that only says something ("Wird gesucht …").
    Say,
}

pub struct Entry {
    pub look: EntryLook,
    pub act: Act,
}

fn entry(text: &str, icon: Option<MenuIcon>, key: &str, act: Act) -> Entry {
    Entry {
        look: EntryLook { text: Some(text.into()), icon, swatch: None, key: key.into(), sub: matches!(act, Act::Sub(_)), strong: false, muted: false, enabled: true, mark: Mark::None, open: false },
        act,
    }
}

fn sep() -> Entry {
    Entry { look: EntryLook { text: None, icon: None, swatch: None, key: String::new(), sub: false, strong: false, muted: false, enabled: false, mark: Mark::None, open: false }, act: Act::Sep }
}

fn radio(text: &str, on: bool, act: Act) -> Entry {
    let mut e = entry(text, None, "", act);
    e.look.mark = if on { Mark::RadioOn } else { Mark::Radio };
    e
}

fn enabled(mut e: Entry, on: bool) -> Entry {
    e.look.enabled = on;
    e
}

impl View {
    /// An entry's word in the look shown: Explorer's, or Dolphin's in the BitsOS look.
    fn word(&self, explorer: &'static str, dolphin: &'static str) -> &'static str {
        if self.bits.is_some() { dolphin } else { explorer }
    }

    pub fn menu_entries(&self, kind: Kind) -> Vec<Entry> {
        let one = self.selected().len() == 1;
        let any = !self.selected().is_empty();
        let in_folder = self.folder().is_some();
        match kind {
            Kind::Item => {
                let file = self.selected().iter().any(|e| !e.folder_like());
                let mut open = entry("Öffnen", Some(MenuIcon::Open), "Enter", Act::Open);
                open.look.strong = true;
                let mut v = vec![open];
                if one && file && self.dialog.is_none() {
                    v.push(entry("Öffnen mit", Some(MenuIcon::OpenWith), "", Act::Sub(Kind::OpenWith)));
                }
                v.extend([
                    sep(),
                    entry("Ausschneiden", Some(MenuIcon::Cut), "Strg+X", Act::Cut),
                    entry("Kopieren", Some(MenuIcon::Copy), "Strg+C", Act::Copy),
                    entry(self.word("Pfad kopieren", bw::COPY_PLACE), Some(MenuIcon::Path), "Strg+Umschalt+C", Act::CopyPath),
                    sep(),
                    enabled(entry(self.word("Umbenennen", bw::RENAME), Some(MenuIcon::Rename), "F2", Act::Rename), one),
                    entry(self.word("In den Papierkorb", bw::TO_TRASH), Some(MenuIcon::Trash), "Entf", Act::Delete),
                    sep(),
                    enabled(entry("Eigenschaften", Some(MenuIcon::Info), "Alt+Enter", Act::Props), one),
                ]);
                v
            }
            Kind::Empty if !in_folder => vec![entry(self.word("Aktualisieren", bw::RELOAD), Some(MenuIcon::Refresh), "F5", Act::Refresh)],
            Kind::Empty => vec![
                entry(self.word("Neu", bw::NEW), Some(MenuIcon::Folder), "", Act::Sub(Kind::New)),
                enabled(entry("Einfügen", Some(MenuIcon::Paste), "Strg+V", Act::Paste), self.can_paste),
                sep(),
                entry(self.word("Sortieren", bw::SORT_BY), Some(MenuIcon::Sort), "", Act::Sub(Kind::Sort)),
                entry(self.word("Ansicht", bw::VIEW_MODE), Some(MenuIcon::View), "", Act::Sub(Kind::View)),
                sep(),
                entry(self.word("Aktualisieren", bw::RELOAD), Some(MenuIcon::Refresh), "F5", Act::Refresh),
            ],
            Kind::New => vec![enabled(entry(self.word("Ordner", bw::NEW_FOLDER), Some(MenuIcon::Folder), "Strg+Umschalt+N", Act::NewFolder), in_folder)],
            Kind::Sort => {
                let by = |b: By, s: &str| radio(s, self.order.by == b, Act::SortBy(b));
                vec![
                    by(By::Name, "Name"),
                    by(By::Date, "Änderungsdatum"),
                    by(By::Type, "Typ"),
                    by(By::Size, "Größe"),
                    sep(),
                    radio("Aufsteigend", !self.order.descending, Act::Descending(false)),
                    radio("Absteigend", self.order.descending, Act::Descending(true)),
                ]
            }
            // Wave 61: the BitsOS look's views by Dolphin's names (its Kompakt is the shared mode Tiles).
            Kind::View if self.bits.is_some() => {
                let m = |mode: Mode, s: &str| radio(s, self.mode == mode, Act::Mode(mode));
                let mut hidden = entry("Versteckte Dateien", None, "Strg+H", Act::Hidden);
                hidden.look.mark = if self.show_hidden { Mark::CheckOn } else { Mark::Check };
                vec![m(Mode::Icons, "Symbole"), m(Mode::Tiles, "Kompakt"), m(Mode::Details, "Details"), sep(), hidden]
            }
            Kind::View => {
                let m = |mode: Mode, s: &str| radio(s, self.mode == mode, Act::Mode(mode));
                let mut hidden = entry("Ausgeblendete Elemente", None, "", Act::Hidden);
                hidden.look.mark = if self.show_hidden { Mark::CheckOn } else { Mark::Check };
                vec![m(Mode::Details, "Details"), m(Mode::Tiles, "Kacheln"), m(Mode::Icons, "Große Symbole"), sep(), hidden]
            }
            Kind::OpenWith => {
                let path = self.selected().first().map(|e| e.path.clone());
                let mut v = Vec::new();
                match self.choices.as_ref().filter(|(p, _)| Some(p) == path.as_ref()).map(|(_, c)| c) {
                    None => v.push(enabled(entry("Wird gesucht …", None, "", Act::Say), false)),
                    Some(Err(e)) => v.push(enabled(entry(e, None, "", Act::Say), false)),
                    Some(Ok(list)) if list.is_empty() => v.push(enabled(entry("Kein Programm öffnet diese Datei", None, "", Act::Say), false)),
                    Some(Ok(list)) => {
                        for (i, p) in list.iter().enumerate() {
                            let mut e = entry(&p.name, None, if p.default { "Standard" } else { "" }, Act::OpenWith(i));
                            // The draft's order of the colours: blue, red, yellow (kontext 2, 0, 1).
                            e.look.swatch = Some(((i + 2) % 3) as u8);
                            v.push(e);
                        }
                    }
                }
                v.extend([sep(), enabled(entry("Anderes Programm wählen …", None, "", Act::Other), !self.programs.is_empty())]);
                v
            }
            Kind::Tile(_) => vec![
                {
                    let mut o = entry("Öffnen", Some(MenuIcon::Open), "Enter", Act::Open);
                    o.look.strong = true;
                    o
                },
                sep(),
                entry("Eigenschaften", Some(MenuIcon::Info), "Alt+Enter", Act::Props),
            ],
        }
        .into_iter()
        .map(|e| if any || !matches!(e.act, Act::Cut | Act::Copy | Act::Delete) { e } else { enabled(e, false) })
        .collect()
    }

    /// Opens a menu of `kind` at (x, y).
    pub fn open_menu(&mut self, kind: Kind, at: (f32, f32)) {
        self.menu = Some(Menu { kind, at, hl: None, sub: None });
    }

    pub fn menu_looks(&self) -> Vec<MenuLook> {
        let Some(m) = &self.menu else { return Vec::new() };
        let mut main: Vec<EntryLook> = self.menu_entries(m.kind).into_iter().map(|e| e.look).collect();
        if let Some((i, _, _)) = m.sub
            && let Some(e) = main.get_mut(i)
        {
            e.open = true;
        }
        let mut out = vec![MenuLook { x: m.at.0, y: m.at.1, w: MENU_W, entries: main }];
        if let Some((_, k, _)) = m.sub {
            out.push(MenuLook { x: 0.0, y: 0.0, w: SUB_W, entries: self.menu_entries(k).into_iter().map(|e| e.look).collect() });
        }
        out
    }

    /// The pointer over entry `i` of menu `level`: a submenu entry opens its submenu (the Open with list asks the
    /// engine for its programs), another entry of the menu closes it.
    pub fn menu_hover(&mut self, level: usize, i: usize) -> Vec<Cmd> {
        let Some(kind) = self.menu.as_ref().map(|m| m.kind) else { return Vec::new() };
        if level == 1 {
            if let Some(m) = &mut self.menu
                && let Some(s) = &mut m.sub
            {
                s.2 = Some(i);
            }
            return Vec::new();
        }
        let act = self.menu_entries(kind).get(i).map(|e| e.act);
        let Some(m) = &mut self.menu else { return Vec::new() };
        m.hl = Some(i);
        match act {
            Some(Act::Sub(k)) if m.sub.map(|s| s.0) != Some(i) => {
                m.sub = Some((i, k, None));
                self.sub_opened(k)
            }
            Some(Act::Sub(_)) => Vec::new(),
            _ => {
                m.sub = None;
                Vec::new()
            }
        }
    }

    fn sub_opened(&mut self, k: Kind) -> Vec<Cmd> {
        match (k, self.selected().first().map(|e| e.path.clone())) {
            (Kind::OpenWith, Some(p)) if self.choices.as_ref().is_none_or(|(q, _)| *q != p) => vec![Cmd::Choices(p)],
            _ => Vec::new(),
        }
    }

    /// A click on entry `i` of menu `level`.
    pub fn menu_act(&mut self, level: usize, i: usize) -> Vec<Cmd> {
        let Some(m) = self.menu.clone() else { return Vec::new() };
        let kind = if level == 0 { m.kind } else { m.sub.map_or(m.kind, |s| s.1) };
        let Some(e) = self.menu_entries(kind).into_iter().nth(i) else { return Vec::new() };
        if !e.look.enabled {
            return Vec::new();
        }
        if let Act::Sub(_) = e.act {
            return self.menu_hover(level, i);
        }
        self.menu = None;
        self.act(e.act, m.kind)
    }

    /// "Eigenschaften" (the menu, Alt+Enter): of tile `tile` on Dieser PC or Start, else of the first selected.
    pub fn props_of(&self, tile: Option<Hit>) -> Vec<Cmd> {
        match tile {
            Some(h) => match self.tile_place(h) {
                Some(Place::Folder(f)) => vec![Cmd::Props(f)],
                _ => Vec::new(),
            },
            None => self.selected().first().map(|e| vec![Cmd::Props(e.path.clone())]).unwrap_or_default(),
        }
    }

    pub fn act(&mut self, a: Act, from: Kind) -> Vec<Cmd> {
        match a {
            Act::Open => match from {
                Kind::Tile(h) => self.open_tile(h),
                _ => self.open_selected(),
            },
            Act::OpenWith(i) => match &self.choices {
                Some((_, Ok(list))) => list.get(i).map(|p| vec![Cmd::Open(p.argv.clone())]).unwrap_or_default(),
                _ => Vec::new(),
            },
            Act::Other => {
                if let Some(file) = self.selected().first().map(|e| e.path.clone()) {
                    self.pick_open(file);
                }
                Vec::new()
            }
            Act::Cut => self.copy_selected(true),
            Act::Copy => self.copy_selected(false),
            Act::CopyPath => self.copy_path(),
            Act::Rename => {
                self.begin_rename();
                Vec::new()
            }
            Act::Delete => self.delete_selected(),
            Act::Props => self.props_of(match from {
                Kind::Tile(h) => Some(h),
                _ => None,
            }),
            Act::NewFolder => self.new_folder(),
            Act::Paste => self.paste(),
            Act::SortBy(b) => {
                self.set_order(Order { by: b, descending: self.order.descending });
                Vec::new()
            }
            Act::Descending(d) => {
                self.set_order(Order { by: self.order.by, descending: d });
                Vec::new()
            }
            Act::Mode(m) => {
                self.set_mode(m);
                Vec::new()
            }
            Act::Hidden => self.toggle_hidden(),
            Act::Refresh => self.refresh(),
            Act::Sub(_) | Act::Sep | Act::Say => Vec::new(),
        }
    }

    /// The menu's keys: the arrows move the highlight (Rechts opens a submenu, Links closes it), Enter acts, Esc
    /// closes. None: the menu does not take the key.
    pub fn menu_key(&mut self, sym: smithay::input::keyboard::Keysym) -> Option<Vec<Cmd>> {
        use smithay::input::keyboard::Keysym as K;
        let m = self.menu.clone()?;
        let in_sub = m.sub.is_some_and(|s| s.2.is_some());
        let (level, kind, hl) = match m.sub {
            Some((_, k, Some(h))) => (1, k, Some(h)),
            _ => (0, m.kind, m.hl),
        };
        let entries = self.menu_entries(kind);
        let usable: Vec<usize> = entries.iter().enumerate().filter(|(_, e)| e.look.enabled && e.act != Act::Sep).map(|(i, _)| i).collect();
        let step = |d: isize| {
            let at = hl.and_then(|h| usable.iter().position(|u| *u == h));
            let n = usable.len() as isize;
            match at {
                _ if n == 0 => None,
                Some(p) => Some(usable[((p as isize + d).rem_euclid(n)) as usize]),
                None if d > 0 => usable.first().copied(),
                None => usable.last().copied(),
            }
        };
        match sym {
            K::Escape => {
                if in_sub {
                    if let Some(mm) = &mut self.menu {
                        mm.sub = None;
                    }
                } else {
                    self.menu = None;
                }
                Some(Vec::new())
            }
            K::Down | K::Up => {
                let to = step(if sym == K::Down { 1 } else { -1 });
                if let (Some(mm), Some(t)) = (&mut self.menu, to) {
                    match &mut mm.sub {
                        Some(s) if level == 1 => s.2 = Some(t),
                        _ => mm.hl = Some(t),
                    }
                }
                Some(Vec::new())
            }
            K::Right if level == 0 => {
                if let Some(h) = hl
                    && matches!(entries.get(h).map(|e| e.act), Some(Act::Sub(_)))
                {
                    let out = self.menu_hover(0, h);
                    if let Some(k) = self.menu.as_ref().and_then(|m| m.sub).map(|s| s.1) {
                        let first = self.menu_entries(k).iter().position(|e| e.look.enabled && e.act != Act::Sep);
                        if let Some(s) = self.menu.as_mut().and_then(|m| m.sub.as_mut()) {
                            s.2 = first;
                        }
                    }
                    return Some(out);
                }
                Some(Vec::new())
            }
            K::Left if level == 1 => {
                if let Some(mm) = &mut self.menu {
                    mm.sub = None;
                }
                Some(Vec::new())
            }
            K::Return | K::KP_Enter => Some(hl.map(|h| self.menu_act(level, h)).unwrap_or_default()),
            _ => Some(Vec::new()),
        }
    }
}
