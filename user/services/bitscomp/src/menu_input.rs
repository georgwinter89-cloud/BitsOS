//! Opening the circle menu and picking from it (the geometry is in `menu`).

use crate::win::Window;

use crate::grab::Grab;
use crate::layout::Place;
use crate::menu::{self, Menu, MenuHit};
use crate::state::App;

impl App {
    pub(crate) fn open_menu(&mut self, target: Option<Window>) {
        let items = match &target {
            Some(w) => {
                let floating = matches!(self.ws.find(w), Some(Place::Floating { .. }));
                let depth = match self.ws.find(w) {
                    Some(Place::Tiled { depth, .. }) => depth,
                    _ => 0,
                };
                let maximised = floating.then(|| self.ws.is_max(w));
                menu::window_items(floating, maximised, !floating && self.ws.tiles.len() > 1, depth > 1)
            }
            None => menu::empty_items(self.ws_count() > 1 && self.ws_counts(self.desk.active) == (0, 0)),
        };
        self.open_menu_with(target, items, None);
    }

    /// The circle menu with `items` at the pointer (PK-L1b: a library tile's own items).
    pub(crate) fn open_menu_with(&mut self, target: Option<Window>, items: menu::Items, entry: Option<String>) {
        self.open_menu_at(target, items, entry, (self.pointer.x, self.pointer.y), true);
    }

    /// The circle menu centred at `at` (PK-L1c: the pad's X on a tile, `held` false: no button to release).
    pub(crate) fn open_menu_at(&mut self, target: Option<Window>, items: menu::Items, entry: Option<String>, at: (f64, f64), held: bool) {
        let centre = menu::clamp_centre(at.0, at.1, self.area(), &items, &self.theme);
        self.anim.menu_opened(crate::pacer::now());
        let opened_at = (self.pointer.x, self.pointer.y);
        self.menu = Some(Menu { centre, target, items, hover: None, held, opened_at, entry });
        self.hover = None;
        self.needs_frame = true;
        self.motion(self.now_ms());
    }

    fn menu_pick(&mut self) -> MenuHit {
        let m = self.menu.as_ref().unwrap();
        menu::hit(m.centre, &m.items, &self.theme, self.pointer.x, self.pointer.y)
    }

    pub(crate) fn run_menu_item(&mut self, d: usize) {
        let Some(m) = self.menu.take() else { return };
        match m.items[d] {
            Some(item) if item.enabled => {
                // The library's entries act on the tile the menu was opened on.
                self.lib.menu_for = m.entry;
                self.act_on(m.target.as_ref(), item.action);
                self.lib.menu_for = None;
            }
            // A greyed-out entry does nothing and leaves the menu open.
            _ => self.menu = Some(m),
        }
        self.needs_frame = true;
    }

    pub(crate) fn menu_press(&mut self) {
        match self.menu_pick() {
            MenuHit::Item(d) => self.run_menu_item(d),
            MenuHit::Centre => {}
            MenuHit::Outside => self.menu_close(),
        }
    }

    /// Releasing the opening right button picks the item under it; released where it opened, the menu stays
    /// open for a click.
    pub(crate) fn menu_release(&mut self) {
        let (p, threshold) = (self.pointer, self.theme.drag_threshold);
        let m = self.menu.as_mut().unwrap();
        if !m.held {
            return;
        }
        m.held = false;
        if (p.x - m.opened_at.0).hypot(p.y - m.opened_at.1) >= threshold {
            self.menu_press();
        }
    }

    /// The pad or the keyboard lights the item in direction `dir` (0 up, 2 right, 4 down, 6 left), when there is one.
    pub(crate) fn menu_light(&mut self, dir: usize) {
        let Some(m) = self.menu.as_mut() else { return };
        if m.items[dir].is_some() && m.hover != Some(dir) {
            m.hover = Some(dir);
            self.needs_frame = true;
        }
    }

    /// The pad's A or the keyboard's Enter: runs the lit item, when one is lit.
    pub(crate) fn menu_run_hover(&mut self) {
        if let Some(d) = self.menu.as_ref().and_then(|m| m.hover) {
            self.run_menu_item(d);
        }
    }

    pub(crate) fn menu_close(&mut self) {
        self.menu = None;
        self.needs_frame = true;
    }

    /// A key while the circle menu is open from the keyboard (the library's Menu key or Shift+F10): the arrows light
    /// the item in their direction, as the pad's, Enter runs it, Esc or the Menu key again closes the menu. Other
    /// keys do nothing while it is open.
    pub(crate) fn menu_key(&mut self, sym: smithay::input::keyboard::Keysym) {
        use smithay::input::keyboard::Keysym as K;
        match sym {
            K::Up | K::KP_Up => self.menu_light(0),
            K::Right | K::KP_Right => self.menu_light(2),
            K::Down | K::KP_Down => self.menu_light(4),
            K::Left | K::KP_Left => self.menu_light(6),
            K::Return | K::KP_Enter => self.menu_run_hover(),
            K::Escape | K::Menu => self.menu_close(),
            _ => {}
        }
    }

    /// Esc: closes the menu or drops a header drag. Returns whether there was one.
    pub fn cancel_pointer_modes(&mut self) -> bool {
        if self.menu.take().is_some() {
            self.needs_frame = true;
            return true;
        }
        if let Some(Grab::MoveTile { .. }) = self.grab {
            self.grab = None;
            self.needs_frame = true;
            return true;
        }
        false
    }
}
