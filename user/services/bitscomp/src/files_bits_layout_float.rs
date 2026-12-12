//! Wave 61: what floats only in the BitsOS look (design px): the copy card in the body's corner (Geteilt.dc.html:
//! right 24, bottom 54, 440 wide, padding 16 18, its parts 10 apart: the title, the bar 6, the figures, the buttons
//! 36 high at the right; a conflict asks inside it, in its style: the sentence, a choice 52 high each, the box "for
//! all"), and the path's completion under the address (Baum.dc.html: 4 in from the field, 3 below it, 360 wide,
//! padding 6, rows 30 two apart). The menus, the properties and the note are the Windows look's floats.

use crate::files_bits_look::CopyCard;
use crate::files_layout::{Metrics, R};
use crate::files_look::{Btn, Hit};
use crate::text::{Family, Weight};

pub const CARD_W: f32 = 440.0;
pub const CHOICE_H: f32 = 52.0;
const PAD_X: f32 = 18.0;
const PAD_Y: f32 = 16.0;
const GAP: f32 = 10.0;
const BUTTON_H: f32 = 36.0;
/// "Beide vergleichen"'s two lines, each as high as its picture (wave 63: 36 and 4 around it).
const COMPARE_H: f32 = 2.0 * 40.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub r: R,
    pub title: R,
    pub bar: R,
    pub figures: R,
    pub question: Option<R>,
    /// "Beide vergleichen": the two sides' lines.
    pub compare: Option<R>,
    pub choices: Vec<R>,
    pub for_all: Option<R>,
    pub lines: Vec<R>,
    pub buttons: Vec<(Btn, R)>,
}

pub fn card(c: &CopyCard, m: &Metrics, body: R) -> Card {
    let w = CARD_W.min(body.w - 48.0).max(0.0);
    let iw = w - 2.0 * PAD_X;
    let q = c.question.as_ref();
    let shown = q.map_or(0, |q| q.choices.iter().filter(|c| c.enabled).count());
    let mut h = PAD_Y + 20.0 + GAP + 6.0 + GAP + 20.0 + GAP + BUTTON_H + PAD_Y;
    if q.is_some() {
        h += 20.0 + GAP + shown as f32 * (CHOICE_H + 6.0) + 24.0 + GAP;
        if q.is_some_and(|q| q.compare.is_some()) {
            h += COMPARE_H + GAP;
        }
    }
    h += c.lines.len() as f32 * 20.0 + if c.lines.is_empty() { 0.0 } else { GAP };
    let (x, y) = (body.right() - 24.0 - w, body.bottom() - 54.0 - h);
    let x0 = x + PAD_X;
    let mut cy = y + PAD_Y;
    let next = |cy: &mut f32, hh: f32| {
        let r = R::new(x0, *cy, iw, hh);
        *cy += hh + GAP;
        r
    };
    let title = next(&mut cy, 20.0);
    let bar = next(&mut cy, 6.0);
    let figures = next(&mut cy, 20.0);
    let (question, compare, choices, for_all) = match q {
        Some(q) => {
            let text = next(&mut cy, 20.0);
            let compare = q.compare.as_ref().map(|_| next(&mut cy, COMPARE_H));
            let mut choices = Vec::new();
            for ch in &q.choices {
                if ch.enabled {
                    choices.push(R::new(x0, cy, iw, CHOICE_H));
                    cy += CHOICE_H + 6.0;
                } else {
                    choices.push(R::new(x0, cy, 0.0, 0.0));
                }
            }
            (Some(text), compare, choices, Some(next(&mut cy, 24.0)))
        }
        None => (None, None, Vec::new(), None),
    };
    let lines: Vec<R> = c
        .lines
        .iter()
        .map(|_| {
            let r = R::new(x0, cy, iw, 20.0);
            cy += 20.0;
            r
        })
        .collect();
    let f = m.font(Family::Ui, 13.0, Weight::Medium);
    let by = y + h - PAD_Y - BUTTON_H;
    let mut bx = x0 + iw;
    let mut buttons: Vec<(Btn, R)> = c
        .buttons
        .iter()
        .rev()
        .map(|(b, s)| {
            let bw = 12.0 + m.width(&f, s) + 12.0 + 2.0;
            bx -= bw;
            let r = R::new(bx, by, bw, BUTTON_H);
            bx -= 8.0;
            (*b, r)
        })
        .collect();
    buttons.reverse();
    Card { r: R::new(x, y, w, h), title, bar, figures, question, compare, choices, for_all, lines, buttons }
}

impl Card {
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.r.contains(x, y) {
            return None;
        }
        if let Some((b, _)) = self.buttons.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Button(*b));
        }
        if let Some(i) = self.choices.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Choice(i));
        }
        if self.for_all.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::ForAll);
        }
        Some(Hit::Panel)
    }
}

/// The completion's box under the address field `field` and its `n` rows.
pub fn complete(field: R, n: usize) -> (R, Vec<R>) {
    let (x, y) = (field.x + 4.0, field.bottom() + 3.0);
    let rows: Vec<R> = (0..n).map(|i| R::new(x + 6.0, y + 6.0 + i as f32 * 32.0, 360.0 - 12.0, 30.0)).collect();
    let h = 12.0 + n as f32 * 32.0 - 2.0;
    (R::new(x, y, 360.0, h), rows)
}
