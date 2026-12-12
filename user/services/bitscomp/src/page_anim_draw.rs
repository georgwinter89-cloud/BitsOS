//! AS-3: drawing the animation sets' cards into the settings page's image (`page_anim` lays them out). The picture
//! of a card is a small stand-in desktop (the background and a window where the preview's window stands): the
//! runner's preview is drawn over it live, outside this image, and takes it as its pictures. Nothing here moves.

use crate::canvas::Canvas;
use crate::layout::Rect;
use crate::page::{self, Part, Row};
use crate::page_anim::{self, CardBox, CardState, SetCard, Sets};
use crate::page_draw::{PageLook, Pen, button, pill};
use crate::text::Font;
use crate::theme::alpha;

/// The cards of row `i` (`row` at `rect`).
pub(crate) fn draw(c: &mut Canvas, pen: &Pen, small: &Font, l: &PageLook, i: usize, row: &Row, rect: Rect, s: &Sets) {
    let (cx, cy, avail, _) = page::control_place(row, rect.x, rect.y, rect.w, l.layout.narrow);
    let hover = |q: Part| l.live && l.hover == Some(q);
    for (k, (card, b)) in s.cards.iter().zip(page_anim::boxes(s, cx, cy, avail)).enumerate() {
        one(c, pen, small, card, &b, &|q| hover(q), (i, k), l.live);
    }
    if s.still {
        let at = page_anim::still_line(s, cx, cy, avail);
        c.text_fit(small, pen.p.r(at), page_anim::STILL, pen.t.muted);
    }
}

fn one(c: &mut Canvas, pen: &Pen, small: &Font, card: &SetCard, b: &CardBox, hover: &dyn Fn(Part) -> bool, (i, k): (usize, usize), live: bool) {
    let (p, t) = (pen.p, pen.t);
    let usable = card.state == CardState::Ready;
    let bb = p.b(b.card);
    if card.chosen {
        c.glow(bb, p.v(14.0), 6, t.glow_soft);
    }
    c.rrect(bb, p.v(14.0), t.panel2);
    c.rrect_line(bb, p.v(14.0), p.line(), if card.chosen { t.accent } else { t.line });
    if card.state != CardState::Missing {
        picture(c, pen, small, card, b.pic, hover(Part::SetLoop(i, k)) && usable);
    }
    c.text_fit(&t.font(crate::text::Family::Display, 17.0, crate::text::Weight::SemiBold), p.r(b.name), &card.name, t.text);
    if usable || card.state == CardState::Checking {
        let shown = usable && live;
        pill(c, pen, b.pick, if card.chosen { page_anim::PICKED } else { page_anim::PICK }, card.chosen, hover(Part::SetPick(i, k)), shown);
        c.text_fit(small, p.r(b.each), page_anim::EACH, t.muted);
        for (o, ((_, text), r)) in card.progs.iter().zip(&b.progs).enumerate() {
            if card.playing == Some(Some(o)) {
                pill(c, pen, *r, text, true, false, shown);
            } else {
                button(c, pen, *r, text, hover(Part::SetPlay(i, k, o)), shown);
            }
        }
    }
    if !usable {
        // Greyed: what is not usable offers nothing (its reason stays readable above the veil).
        c.rrect(bb, p.v(14.0), alpha(t.panel, 0.55));
    }
    let (line, bad) = page_anim::line(card);
    c.text_fit(small, p.r(b.line), &line, if bad { t.danger } else { t.muted });
}

/// The stand-in desktop in a card's picture, and what a click there does while nothing plays.
fn picture(c: &mut Canvas, pen: &Pen, small: &Font, card: &SetCard, r: Rect, hover: bool) {
    let (p, t) = (pen.p, pen.t);
    let pb = p.b(r);
    c.rrect(pb, p.v(8.0), t.bg);
    // The window of the preview's events stands at 22 % .. 78 % of the card (`App::anim_preview_element`); while
    // the set draws it (its picture cut from the frame before), it is not drawn here a second time.
    if !card.window_out {
        let win = Rect { x: r.x + r.w * 22 / 100, y: r.y + r.h * 22 / 100, w: r.w * 56 / 100, h: r.h * 56 / 100 };
        c.rrect(p.b(win), p.v(6.0), t.panel);
        c.rrect_line(p.b(win), p.v(6.0), p.line(), t.line);
    }
    c.rrect_line(pb, p.v(8.0), p.line(), if hover { t.accent } else { t.line });
    if card.playing.is_none() && card.state == CardState::Ready {
        let mid = Rect { y: r.y + r.h / 2 - 20, h: 22, ..r };
        c.text_mid(pen.font, p.r(mid), page_anim::PLAY, if hover { t.accent } else { t.text });
        c.text_mid(small, p.r(Rect { y: mid.y + 22, h: 18, ..mid }), page_anim::PLAY_SUB, t.muted);
    }
}
