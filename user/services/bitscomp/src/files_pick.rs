//! Wave 63 (Georg 28.11.): "Anderes Programm wählen …" is a small dialog in each look, as Windows' and KDE's: every
//! program of the library (bitscomp's one index, `View::programs`) with its icon, a search field that filters them
//! as the library's own search does (library_search `ranked`: name, GenericName, keywords, the program's file), OK
//! and Abbrechen. It is modal: the view behind it is dimmed and takes no key or click. Typing goes to the search
//! field; Pfeil hoch and runter, Bild auf and ab walk the list; Enter, OK or a double click open the file with the
//! program highlighted (`open_other`: the file as its last argument, a Windows program's by its Windows path); Esc
//! and Abbrechen close it with nothing started. The words are Windows 10's in the Windows look and KDE's
//! "Öffnen mit" dialog's in the BitsOS look.

use std::path::PathBuf;

use smithay::input::keyboard::Keysym as K;

use crate::files_field::Field;
use crate::files_look::{Btn, PickHit, PickLook, PickRow};
use crate::files_model::{Cmd, Focus, View};

/// The dialog's state while it is open.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    /// The file it opens.
    pub file: PathBuf,
    pub search: Field,
    /// The highlighted program, of the list as filtered now.
    pub hl: Option<usize>,
    /// The first row on screen.
    pub top: usize,
}

/// The words of each look: Windows 10's dialog, KDE's "Öffnen mit" dialog.
struct Words {
    title: &'static str,
    placeholder: &'static str,
}

const WINDOWS: Words = Words { title: "Wie möchten Sie diese Datei öffnen?", placeholder: "Apps durchsuchen" };
const KDE: Words = Words { title: "Öffnen mit", placeholder: "Suchen …" };
pub const EMPTY: &str = "Kein Programm gefunden";

impl View {
    /// Opens the dialog for `file`, the first program highlighted; the search field has the keys.
    pub fn pick_open(&mut self, file: PathBuf) {
        self.menu = None;
        let hl = (!self.programs.is_empty()).then_some(0);
        self.pick = Some(Pick { file, search: Field::default(), hl, top: 0 });
        self.focus = Focus::Pick;
    }

    fn pick_close(&mut self) {
        self.pick = None;
        self.focus = Focus::List;
    }

    /// The library's programs the search finds, best first (all, A to Z, while it is empty): their places in
    /// `programs`.
    pub fn picked(&self) -> Vec<usize> {
        let q = self.pick.as_ref().map_or("", |p| p.search.text());
        let all: Vec<usize> = (0..self.programs.len()).collect();
        let of = |&i: &usize| {
            let p = &self.programs[i];
            crate::library::Searched { name: &p.name, generic: &p.generic, keywords: &p.keywords, program: &p.program }
        };
        crate::library::ranked(&all, q, of).into_iter().copied().collect()
    }

    /// How many rows the list is high in this window.
    fn pick_fit(&self) -> usize {
        let h = self.geo.as_ref().map_or(0.0, |g| crate::files_layout::design_size(self.size, &crate::files_layout::Metrics::new(g)).1);
        crate::files_layout_pick::rows_fit(h, self.programs.len())
    }

    pub fn pick_look(&self) -> Option<PickLook> {
        let p = self.pick.as_ref()?;
        let bits = self.bits.is_some();
        let w = if bits { KDE } else { WINDOWS };
        let shown = bitsfiles::shown_file(&p.file);
        let line = if bits { format!("Wählen Sie das Programm aus, mit dem „{shown}“ geöffnet werden soll.") } else { shown };
        let picked = self.picked();
        let fit = self.pick_fit();
        let rows = picked.iter().skip(p.top).take(fit).map(|&i| &self.programs[i]).map(|lp| PickRow { id: lp.id.clone(), name: lp.name.clone(), sub: lp.generic.clone() }).collect();
        Some(PickLook {
            title: w.title.into(),
            line,
            search: p.search.look(true),
            placeholder: w.placeholder.into(),
            fit,
            first: p.top,
            total: picked.len(),
            rows,
            hl: p.hl,
            empty: EMPTY.into(),
            buttons: vec![(Btn::Ok, "OK".into()), (Btn::Cancel, "Abbrechen".into())],
        })
    }

    /// The highlight moved to `to` (of the filtered list, clamped); the list scrolls to keep it on screen.
    fn pick_move(&mut self, to: isize) {
        let (n, fit) = (self.picked().len(), self.pick_fit());
        let Some(p) = self.pick.as_mut() else { return };
        if n == 0 {
            p.hl = None;
            return;
        }
        let i = to.clamp(0, n as isize - 1) as usize;
        p.hl = Some(i);
        if i < p.top {
            p.top = i;
        } else if i >= p.top + fit {
            p.top = i + 1 - fit;
        }
    }

    /// The search text changed: the best one found is highlighted, the list starts at the top.
    pub fn pick_filtered(&mut self) {
        let any = !self.picked().is_empty();
        if let Some(p) = self.pick.as_mut() {
            p.top = 0;
            p.hl = any.then_some(0);
        }
    }

    /// The program highlighted opens the file, and the dialog closes (nothing highlighted: nothing happens).
    fn pick_take(&mut self) -> Vec<Cmd> {
        let Some(p) = self.pick.clone() else { return Vec::new() };
        let Some(i) = p.hl.and_then(|h| self.picked().get(h).copied()) else { return Vec::new() };
        self.pick_close();
        self.open_other(i, &p.file)
    }

    /// The keys the dialog takes before its search field (None: the field's own key).
    pub fn pick_key(&mut self, sym: K) -> Option<Vec<Cmd>> {
        let hl = self.pick.as_ref()?.hl.map_or(-1, |h| h as isize);
        let page = self.pick_fit().max(1) as isize;
        match sym {
            K::Escape => self.pick_close(),
            K::Return | K::KP_Enter => return Some(self.pick_take()),
            K::Down | K::KP_Down => self.pick_move(hl + 1),
            K::Up | K::KP_Up => self.pick_move(hl - 1),
            K::Page_Down | K::KP_Page_Down => self.pick_move(hl + page),
            K::Page_Up | K::KP_Page_Up => self.pick_move(hl - page),
            // One field and one list: Tab has nowhere else to go.
            K::Tab | K::ISO_Left_Tab => {}
            _ => return None,
        }
        Some(Vec::new())
    }

    /// A press on the dialog: a row is highlighted (a double click opens with it); the buttons act on release.
    pub fn pick_press(&mut self, h: PickHit, double: bool) -> Vec<Cmd> {
        match h {
            PickHit::Row(i) => {
                if let Some(p) = self.pick.as_mut() {
                    p.hl = Some(i);
                }
                if double { self.pick_take() } else { Vec::new() }
            }
            PickHit::Search => {
                self.focus = Focus::Pick;
                Vec::new()
            }
            PickHit::Button(b) => {
                self.press = Some(crate::files_model::Press::Part(crate::files_look::Hit::Pick(PickHit::Button(b))));
                Vec::new()
            }
        }
    }

    /// A click on a button of the dialog.
    pub fn pick_click(&mut self, h: PickHit) -> Vec<Cmd> {
        match h {
            PickHit::Button(Btn::Ok) => self.pick_take(),
            PickHit::Button(_) => {
                self.pick_close();
                Vec::new()
            }
            PickHit::Row(_) | PickHit::Search => Vec::new(),
        }
    }

    /// The wheel over the open dialog scrolls its list (the highlight stays where it is).
    pub fn pick_wheel(&mut self, rows: f32) {
        let (n, fit) = (self.picked().len(), self.pick_fit());
        if let Some(p) = self.pick.as_mut() {
            let max = n.saturating_sub(fit) as isize;
            p.top = (p.top as isize + rows.round() as isize).clamp(0, max) as usize;
        }
    }
}

#[cfg(test)]
#[path = "files_pick_tests.rs"]
mod tests;
