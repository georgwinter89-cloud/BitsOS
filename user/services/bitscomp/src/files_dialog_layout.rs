//! Wave 62: where the file dialog's own parts lie (design px in the window's whole content, as the view's): the
//! foot under the view in rows of the copy window's button height, the open dropdown as the view's menus lie,
//! the replace question as the copy window lies. No board has a file dialog; each control takes the nearest the
//! look has (plan/guides/dateidialog.md names them for Georg's look): the name field the search field's, the file
//! type a command bar list's, the buttons the copy window's, the question the "Endgültig löschen?" box.
//! Explorer's dialog keeps its buttons in a row of their own; KDE's has Öffnen beside the name, Abbrechen beside
//! the filter.

use crate::files_dialog::{Dialog, Method};
use crate::files_dialog_look::{DHit, DialogLook};
use crate::files_layout::{Metrics, R};
use crate::files_layout_float::{BUTTON_H, Floats, parts};
use crate::files_look::Btn;
use crate::files_wire::{Dec, Enc, Wire, WireError};
use crate::text::{Family, Weight};

pub const ROW_H: f32 = BUTTON_H;
const GAP: f32 = 10.0;
const PAD: f32 = 16.0;
const LABEL_W: f32 = 120.0;
/// Explorer's open dialog: the file type list beside the name.
const BESIDE_W: f32 = 320.0;
const BUTTON_MIN: f32 = 128.0;

/// One row of the foot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Name,
    /// The name with the file type beside it (Explorer's Öffnen).
    NameFilter,
    /// The name with the primary button at its right (KDE).
    NameAccept,
    Filter,
    /// The filter with Abbrechen at its right (KDE).
    FilterCancel,
    Choice(usize),
    /// Both buttons at the right.
    Buttons,
    /// Abbrechen alone at the right (KDE without a filter).
    Cancel,
}

impl Wire for Row {
    fn put(&self, e: &mut Enc) {
        let (tag, i): (u8, usize) = match *self {
            Row::Name => (0, 0),
            Row::NameFilter => (1, 0),
            Row::NameAccept => (2, 0),
            Row::Filter => (3, 0),
            Row::FilterCancel => (4, 0),
            Row::Choice(i) => (5, i),
            Row::Buttons => (6, 0),
            Row::Cancel => (7, 0),
        };
        tag.put(e);
        i.put(e);
    }
    fn get(d: &mut Dec) -> Result<Self, WireError> {
        Ok(match (u8::get(d)?, usize::get(d)?) {
            (0, _) => Row::Name,
            (1, _) => Row::NameFilter,
            (2, _) => Row::NameAccept,
            (3, _) => Row::Filter,
            (4, _) => Row::FilterCancel,
            (5, i) => Row::Choice(i),
            (6, _) => Row::Buttons,
            (7, _) => Row::Cancel,
            (n, _) => return Err(WireError(format!("no dialog row {n}"))),
        })
    }
}

/// The rows of a dialog in its look.
pub fn rows_of(bits: bool, d: &Dialog) -> Vec<Row> {
    let filter = d.lists_filters();
    let choices = (0..d.req.opts.choices.len()).map(Row::Choice);
    let mut out = Vec::new();
    if bits {
        out.push(Row::NameAccept);
        if filter {
            out.push(Row::FilterCancel);
        }
        out.extend(choices);
        if !filter {
            out.push(Row::Cancel);
        }
        return out;
    }
    match (d.req.method, filter) {
        (Method::OpenFile, true) => out.push(Row::NameFilter),
        (_, true) => out.extend([Row::Name, Row::Filter]),
        (_, false) => out.push(Row::Name),
    }
    out.extend(choices);
    out.push(Row::Buttons);
    out
}

/// The foot's height for `n` rows: a line, the padding, the rows.
pub fn foot_h(n: usize) -> f32 {
    1.0 + 2.0 * PAD + n as f32 * ROW_H + n.saturating_sub(1) as f32 * GAP
}

pub struct Foot {
    pub r: R,
    pub name_label: R,
    pub name: R,
    pub filter_label: Option<R>,
    pub filter: Option<R>,
    /// Each choice's label and control (a check box's box and its label in one).
    pub choices: Vec<(usize, R, R)>,
    pub accept: R,
    pub cancel: R,
    /// The open dropdown (`menus[0]`) and the question (`copy`), laid out as the view's floats.
    pub floats: Floats,
}

/// The dialog's parts at its look's size: the foot fills the window's bottom.
pub fn layout(look: &DialogLook, m: &Metrics) -> Foot {
    let (w, h) = crate::files_layout::design_size(look.size, m);
    let fh = foot_h(look.rows.len());
    let r = R::new(0.0, (h - fh).max(0.0), w, fh);
    let field_h = if look.bits { crate::files_bits_layout::FIELD_H } else { crate::files_layout::FIELD_H };
    let bf = m.font(Family::Ui, 14.0, Weight::SemiBold);
    let bw = |s: &str| (m.width(&bf, s) + 40.0).max(BUTTON_MIN);
    let (aw, cw) = (bw(&look.accept.0), bw(&look.cancel));
    let right = w - PAD - 8.0;
    let x0 = PAD + 8.0;
    let lead = |row_y: f32, label: bool| {
        let lx = if label { x0 + LABEL_W } else { x0 };
        (R::new(x0, row_y, LABEL_W - 12.0, ROW_H), lx)
    };
    let field = |x: f32, y: f32, to: f32| R::new(x, y + (ROW_H - field_h) / 2.0, (to - x).max(0.0), field_h);
    let mut f = Foot {
        r,
        name_label: R::default(),
        name: R::default(),
        filter_label: None,
        filter: None,
        choices: Vec::new(),
        accept: R::default(),
        cancel: R::default(),
        floats: Floats::default(),
    };
    let mut y = r.y + 1.0 + PAD;
    for row in &look.rows {
        let (label, x) = lead(y, true);
        match *row {
            Row::Name => {
                f.name_label = label;
                f.name = field(x, y, right);
            }
            Row::NameFilter => {
                let fx = right - BESIDE_W;
                f.name_label = label;
                f.name = field(x, y, fx - GAP);
                f.filter = Some(field(fx, y, right));
            }
            Row::NameAccept => {
                f.accept = R::new(right - aw, y, aw, ROW_H);
                f.name_label = label;
                f.name = field(x, y, f.accept.x - GAP);
            }
            Row::Filter => {
                f.filter_label = Some(label);
                f.filter = Some(field(x, y, right));
            }
            Row::FilterCancel => {
                f.cancel = R::new(right - cw, y, cw, ROW_H);
                f.filter_label = Some(label);
                f.filter = Some(field(x, y, f.cancel.x - GAP));
            }
            Row::Choice(i) => f.choices.push((i, label, field(x, y, (x + BESIDE_W).min(right)))),
            Row::Buttons => {
                f.cancel = R::new(right - cw, y, cw, ROW_H);
                f.accept = R::new(f.cancel.x - GAP - aw, y, aw, ROW_H);
            }
            Row::Cancel => f.cancel = R::new(right - cw, y, cw, ROW_H),
        }
        y += ROW_H + GAP;
    }
    let menus: Vec<crate::files_look::MenuLook> = look.drop.iter().map(|(_, ml)| ml.clone()).collect();
    f.floats = parts(crate::files_layout_float::Shared { menus: &menus, note: None, props: None, pick: None }, look.ask.as_ref(), m, (w, h, 0.0));
    f
}

impl Foot {
    /// Where a control lies (the dropdown opens under it).
    pub fn control(&self, h: DHit) -> Option<R> {
        match h {
            DHit::Name => Some(self.name),
            DHit::Filter => self.filter,
            DHit::Choice(i) => self.choices.iter().find(|(c, _, _)| *c == i).map(|(_, _, r)| *r),
            DHit::Accept => Some(self.accept),
            DHit::Cancel => Some(self.cancel),
            DHit::Entry(_) | DHit::Yes | DHit::No | DHit::Panel => None,
        }
    }

    /// What lies at (x, y): the question first (modal: it takes every press), then the open dropdown, then the
    /// foot; None: the view's part above.
    pub fn hit(&self, x: f32, y: f32) -> Option<DHit> {
        if let Some(c) = &self.floats.copy {
            return Some(match c.buttons.iter().find(|(_, r)| r.contains(x, y)) {
                Some((Btn::Yes, _)) => DHit::Yes,
                Some(_) => DHit::No,
                None => DHit::Panel,
            });
        }
        if let Some(m) = self.floats.menus.first()
            && m.r.contains(x, y)
        {
            return Some(m.entries.iter().position(|e| e.contains(x, y)).map_or(DHit::Panel, DHit::Entry));
        }
        if !self.r.contains(x, y) {
            return None;
        }
        let parts = [(Some(self.name), DHit::Name), (self.filter, DHit::Filter), (Some(self.accept), DHit::Accept), (Some(self.cancel), DHit::Cancel)];
        if let Some((_, h)) = parts.iter().find(|(r, _)| r.is_some_and(|r| r.w > 0.0 && r.contains(x, y))) {
            return Some(*h);
        }
        let choice = self.choices.iter().find(|(_, l, c)| c.contains(x, y) || l.contains(x, y));
        Some(choice.map_or(DHit::Panel, |(i, _, _)| DHit::Choice(*i)))
    }
}

#[cfg(test)]
#[path = "files_dialog_layout_tests.rs"]
mod tests;
