//! Wave 63: "Anderes Programm wählen …" (design px), the same parts in both looks: a dialog centred over the
//! content, 560 wide (narrower in a narrow window), padding 24/28: the title 28, the line under it 20 (the file),
//! the search field 40, the list of programs (rows 44, an icon of 28 in each) as many rows high as fit (never more
//! than there are programs), the buttons 40 at the right; 14 between the parts. Each look draws it in its own style
//! (files_draw_float, files_bits_draw_float).

use crate::files_layout::{Metrics, R};
use crate::files_look::{Btn, Hit, PickHit, PickLook};
use crate::text::{Family, Weight};

pub const PICK_W: f32 = 560.0;
pub const ROW_H: f32 = 44.0;
pub const ICON: f32 = 28.0;
const PAD_X: f32 = 28.0;
const PAD_Y: f32 = 24.0;
const GAP: f32 = 14.0;
const TITLE_H: f32 = 28.0;
const LINE_H: f32 = 20.0;
const SEARCH_H: f32 = 40.0;
const BUTTON_H: f32 = 40.0;
/// Free above and below the dialog inside the content.
const MARGIN: f32 = 16.0;

/// The dialog's height without its list.
const CHROME: f32 = PAD_Y + TITLE_H + GAP + LINE_H + GAP + SEARCH_H + GAP + GAP + BUTTON_H + PAD_Y;

/// How many rows the list is high in a content `h` design px high with `programs` in the library: as many as
/// fit (at least one), no more than there are programs.
pub fn rows_fit(h: f32, programs: usize) -> usize {
    let fit = ((h - 2.0 * MARGIN - CHROME) / ROW_H).floor().max(1.0) as usize;
    fit.min(programs.max(1))
}

#[derive(Clone, Debug, PartialEq)]
pub struct PickBox {
    pub r: R,
    pub title: R,
    pub line: R,
    pub search: R,
    pub list: R,
    /// The rows on screen, in the look's order; the first is program `first` of the filtered list.
    pub rows: Vec<R>,
    pub first: usize,
    pub buttons: Vec<(Btn, R)>,
}

/// The dialog's parts for `look` in a content `w` x `h`.
pub fn pick_box(look: &PickLook, m: &Metrics, w: f32, h: f32) -> PickBox {
    let pw = PICK_W.min(w - 32.0).max(0.0);
    let iw = (pw - 2.0 * PAD_X).max(0.0);
    let ph = CHROME + look.fit as f32 * ROW_H;
    let (x, y) = ((w - pw) / 2.0, ((h - ph) / 2.0).max(MARGIN));
    let x0 = x + PAD_X;
    let mut cy = y + PAD_Y;
    let mut next = |hh: f32| {
        let r = R::new(x0, cy, iw, hh);
        cy += hh + GAP;
        r
    };
    let title = next(TITLE_H);
    let line = next(LINE_H);
    let search = next(SEARCH_H);
    let list = next(look.fit as f32 * ROW_H);
    let rows = (0..look.rows.len().min(look.fit)).map(|i| R::new(list.x, list.y + i as f32 * ROW_H, list.w, ROW_H)).collect();
    let f = m.font(Family::Ui, 14.0, Weight::SemiBold);
    let by = y + ph - PAD_Y - BUTTON_H;
    let mut bx = x0 + iw;
    let mut buttons: Vec<(Btn, R)> = look
        .buttons
        .iter()
        .rev()
        .map(|(b, s)| {
            let bw = (m.width(&f, s) + 40.0).max(96.0);
            bx -= bw;
            let r = R::new(bx, by, bw, BUTTON_H);
            bx -= 10.0;
            (*b, r)
        })
        .collect();
    buttons.reverse();
    PickBox { r: R::new(x, y, pw, ph), title, line, search, list, rows, first: look.first, buttons }
}

impl PickBox {
    /// What lies at (x, y) while the dialog is open: its parts, its body, and outside it a panel too (it is modal:
    /// nothing under it takes the pointer).
    pub fn hit(&self, x: f32, y: f32) -> Hit {
        if let Some((b, _)) = self.buttons.iter().find(|(_, r)| r.contains(x, y)) {
            return Hit::Pick(PickHit::Button(*b));
        }
        if self.search.contains(x, y) {
            return Hit::Pick(PickHit::Search);
        }
        if let Some(i) = self.rows.iter().position(|r| r.contains(x, y)) {
            return Hit::Pick(PickHit::Row(self.first + i));
        }
        Hit::Panel
    }
}
