//! Wave 61: clicks on the BitsOS look's own controls (the view's pointer, its selection, frames, double clicks
//! and drags are the view's: files_input). A place row goes there, a crumb to its folder, the view switch sets
//! the view, "Teilen" splits, "Suchen" types a name to look for, the menu button opens the folder's menu, a tree
//! row shows its folder and its disclosure opens it. A drag onto the other pane copies into its folder (with
//! Umschalt it moves, Strg copies), onto a place into that place, onto the Papierkorb deletes: the view's drop
//! rule (files_input::drop_rule) with no drive letters in a BitsOS room.

use crate::files_bits_look::BitsHit;
use crate::files_menu::Kind;
use crate::files_model::{Cmd, Place, View};

impl View {
    pub fn bits_click(&mut self, h: BitsHit) -> Vec<Cmd> {
        match h {
            BitsHit::Place(i) => self.bits_places().into_iter().nth(i).map(|(_, p)| self.go(p)).unwrap_or_default(),
            BitsHit::Eject(i) => self.bits_eject(i),
            BitsHit::Crumb(i) => self.bits_crumbs().into_iter().nth(i).map(|(_, p)| self.go(p)).unwrap_or_default(),
            BitsHit::View(m) => {
                self.set_mode(m);
                Vec::new()
            }
            BitsHit::Split => self.toggle_split(),
            BitsHit::Search => {
                self.begin_search();
                Vec::new()
            }
            BitsHit::Menu => {
                let at = self.bits_laid_out().map_or((0.0, 0.0), |(_, lay)| {
                    (lay.menu.right() - crate::files_menu::MENU_W, lay.menu.bottom() + 4.0)
                });
                self.open_menu(Kind::Empty, at);
                Vec::new()
            }
            BitsHit::Hidden => self.bits_hidden(),
            BitsHit::Slider(s) => {
                self.set_slider(s);
                Vec::new()
            }
            BitsHit::OpenWith => self.info_open_with(),
            BitsHit::Tree(i) => self.tree_go(i),
            BitsHit::Twist(i) => self.tree_twist(i),
            BitsHit::Complete(i) => self.complete_take(i),
            // A press on the other pane swaps it in before its click (files_bits_proc).
            BitsHit::Other => Vec::new(),
        }
    }

    /// A stick row's eject: its mount point goes to bitseject (files_bits_proc), the status line says it is under
    /// way until the answer replaces it. A row that is gone since the layout (the devices changed) asks nothing.
    fn bits_eject(&mut self, i: usize) -> Vec<Cmd> {
        match self.bits_places().into_iter().nth(i) {
            Some((r, Place::Folder(p))) if r.device.as_ref().is_some_and(|d| d.eject) => {
                self.note = Some(crate::files_bits_text::EJECTING.into());
                vec![Cmd::Bits(crate::files_bits::BitsCmd::Eject(p))]
            }
            _ => Vec::new(),
        }
    }

    /// bitseject's answer in the status line; after an eject the devices are read again, so the stick's row goes.
    pub fn bits_ejected(&mut self, a: Result<bitseject::Answer, String>) -> Vec<Cmd> {
        match a {
            Ok(a) => {
                self.note = Some(a.text);
                if a.ok { vec![Cmd::Bits(crate::files_bits::BitsCmd::Devices)] } else { Vec::new() }
            }
            Err(why) => {
                self.note = Some(why);
                Vec::new()
            }
        }
    }

    /// The icon size slider at `step` (1..=5); the view keeps the focused item on screen.
    pub fn set_slider(&mut self, step: usize) {
        self.b_mut().slider = step.clamp(1, crate::files_bits::SLIDER_MAX);
        self.reveal_focus();
    }

    /// "Öffnen mit …" of the information panel: the programs for the one selected file, as a menu at the button.
    fn info_open_with(&mut self) -> Vec<Cmd> {
        let Some(path) = self.selected().first().map(|e| e.path.clone()) else { return Vec::new() };
        let at = self
            .bits_laid_out()
            .and_then(|(_, lay)| lay.info.and_then(|i| i.open_with))
            .map_or((0.0, 0.0), |r| (r.x, r.bottom() + 4.0));
        self.open_menu(Kind::OpenWith, at);
        if self.choices.as_ref().is_some_and(|(p, _)| *p == path) { Vec::new() } else { vec![Cmd::Choices(path)] }
    }

    /// Where a drop on this look's part `h` goes: the other pane's folder, a place's.
    pub fn bits_drop_target(&self, h: BitsHit) -> Option<Place> {
        match h {
            BitsHit::Other => self.b().parked.as_ref().and_then(|p| p.folder()).map(|f| Place::Folder(f.to_path_buf())),
            BitsHit::Place(i) => self
                .bits_places()
                .into_iter()
                .nth(i)
                .map(|(_, p)| p)
                .filter(|p| matches!(p, Place::Folder(_) | Place::Trash)),
            BitsHit::Tree(i) => self.tree_rows().into_iter().nth(i).map(|(_, p)| Place::Folder(p)),
            _ => None,
        }
    }
}
