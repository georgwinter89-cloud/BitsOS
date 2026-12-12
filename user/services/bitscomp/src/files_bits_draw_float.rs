//! Wave 61: the BitsOS look's own floats, each an image above the window's so the glass under it blurs the view
//! (files_bits_render): the copy card (Geteilt.dc.html: radius 14, an accent border, panel2 at .96, its title 600
//! with the copy icon, the bar 6 high, the figures 12 muted, the buttons bordered at the right; a conflict asks in
//! it in the same style) and the path's completion (Baum.dc.html: radius 12, a line border, panel2 at .98, rows of
//! 30 in mono 13, the highlighted accent-soft); wave 63: "Anderes Programm wählen …" in the card's style. The
//! menus, the properties and the note are the Windows look's.

use crate::canvas::Canvas;
use crate::files_bits_layout_float::Card;
use crate::files_bits_look::CopyCard;
use crate::files_draw::Ink;
use crate::files_draw_float::canvas_for;
use crate::files_icons::Shape;
use crate::files_layout::{Metrics, R};
use crate::files_layout_pick::{ICON, PickBox};
use crate::files_look::{Hit, PickHit, PickLook};
use crate::library::Icon;
use crate::text::{Family, Weight};
use crate::theme::{Theme, alpha};

/// "Beide vergleichen"'s picture before each side's line (design px wide; the line's height high).
const PREVIEW: (f32, f32) = (48.0, 36.0);

pub fn card(c: &CopyCard, b: &Card, hover: Option<Hit>, pics: &crate::files_thumbs::Pics, t: &Theme, m: &Metrics) -> Canvas {
    let (mut cv, ox, oy) = canvas_for(b.r, 1.0, m);
    let mut ink = Ink::new(&mut cv, t, m, (ox, oy)).with(pics);
    ink.fill(b.r, 14.0, alpha(t.panel2, 0.96));
    ink.border(b.r, 14.0, t.accent);
    ink.icon(Shape::Copy, b.title.x, b.title.y + 1.0, 18.0, 1.8, t.accent);
    let tf = m.font(Family::Ui, 14.0, Weight::SemiBold);
    ink.text(&tf, R::new(b.title.x + 28.0, b.title.y, b.title.w - 28.0, b.title.h), &c.title, t.text);
    ink.fill(b.bar, 3.0, t.panel);
    ink.fill(R::new(b.bar.x, b.bar.y, b.bar.w * c.fraction.clamp(0.0, 1.0), b.bar.h), 3.0, t.accent);
    let sf = m.font(Family::Ui, 12.0, Weight::Regular);
    ink.text(&sf, R::new(b.figures.x, b.figures.y, b.figures.w * 0.7, b.figures.h), &c.left, t.muted);
    ink.text_right(&sf, b.figures, &c.right, t.muted);
    if let (Some(q), Some(qr)) = (&c.question, b.question) {
        let f = m.font(Family::Ui, 13.0, Weight::Regular);
        let bold = m.font(Family::Ui, 13.0, Weight::SemiBold);
        let mut x = qr.x;
        for (s, strong) in &q.text {
            x += ink.text(if *strong { &bold } else { &f }, R::new(x, qr.y, qr.right() - x, qr.h), s, t.text);
        }
        // Each side's line, and (wave 63) its picture before it where it is a JPEG.
        if let (Some((to, from)), Some(cr)) = (&q.compare, b.compare) {
            let lh = cr.h / 2.0;
            for (n, (side, pic)) in [(to, q.pictures.0), (from, q.pictures.1)].into_iter().enumerate() {
                let line = format!(
                    "{}: {}",
                    side.title,
                    side.rows.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>().join(" · ")
                );
                let y = cr.y + n as f32 * lh;
                let shown = ink.picture(pic, R::new(cr.x, y + 2.0, PREVIEW.0, lh - 4.0));
                let tx = if shown { cr.x + PREVIEW.0 + 10.0 } else { cr.x };
                ink.text(&sf, R::new(tx, y, cr.right() - tx, lh), &line, t.muted);
            }
        }
        for (i, (ch, r)) in q.choices.iter().zip(&b.choices).enumerate() {
            if !ch.enabled || r.w <= 0.0 {
                continue;
            }
            let hv = hover == Some(Hit::Choice(i));
            if ch.on || hv {
                ink.fill(*r, 10.0, if ch.on { t.accent_soft } else { t.panel });
            }
            ink.border(*r, 10.0, if ch.on { t.accent } else { t.line });
            if c.focus == Some(Hit::Choice(i)) {
                ink.ring(*r, 10.0);
            }
            ink.text(&bold, R::new(r.x + 12.0, r.y + 6.0, r.w - 24.0, 20.0), &ch.title, t.text);
            ink.text(&sf, R::new(r.x + 12.0, r.y + 26.0, r.w - 24.0, 20.0), &ch.sub, t.muted);
        }
        if let Some(fa) = b.for_all {
            let bx = R::new(fa.x, fa.y + 4.0, 16.0, 16.0);
            ink.border(bx, 4.0, if q.for_all { t.accent } else { t.line_strong });
            if q.for_all {
                ink.icon(Shape::Check, bx.x, bx.y, 16.0, 2.4, t.accent);
            }
            if c.focus == Some(Hit::ForAll) {
                ink.ring(bx, 4.0);
            }
            ink.text(&f, R::new(fa.x + 26.0, fa.y, fa.w - 26.0, fa.h), crate::files_text::FOR_ALL, t.text);
        }
    }
    for (l, r) in c.lines.iter().zip(&b.lines) {
        ink.text(&sf, *r, l, t.muted);
    }
    let bf = m.font(Family::Ui, 13.0, Weight::Medium);
    for ((btn, r), (_, s)) in b.buttons.iter().zip(&c.buttons) {
        if hover == Some(Hit::Button(*btn)) {
            ink.fill(*r, 10.0, t.panel);
        }
        ink.border(*r, 10.0, t.line);
        if c.focus == Some(Hit::Button(*btn)) {
            ink.ring(*r, 10.0);
        }
        ink.text_mid(&bf, *r, s, t.text);
    }
    cv
}

/// "Anderes Programm wählen …" in the card's style (radius 14, the accent border, panel2), the title 600, the field
/// and the rows as Dolphin's (radius 10, line borders), each row with the program's icon.
pub fn pick(look: &PickLook, b: &PickBox, hover: Option<Hit>, icons: &[Icon], t: &Theme, m: &Metrics) -> Canvas {
    let (mut cv, ox, oy) = canvas_for(b.r, 1.0, m);
    let mut ink = Ink::new(&mut cv, t, m, (ox, oy));
    ink.fill(b.r, 14.0, alpha(t.panel2, 0.98));
    ink.border(b.r, 14.0, t.accent);
    let tf = m.font(Family::Ui, 16.0, Weight::SemiBold);
    ink.text(&tf, b.title, &look.title, t.text);
    let f = m.font(Family::Ui, 13.0, Weight::Regular);
    ink.text(&f, b.line, &look.line, t.muted);
    let s = b.search;
    ink.fill(s, 10.0, t.panel);
    ink.border(s, 10.0, if look.search.focused { t.accent } else { t.line });
    ink.icon(Shape::Search, s.x + 12.0, s.y + (s.h - 16.0) / 2.0, 16.0, 1.8, t.muted);
    ink.search_text(&f, R::new(s.x + 38.0, s.y, s.w - 50.0, s.h), &look.search, &look.placeholder);
    ink.fill(b.list, 10.0, t.panel);
    ink.border(b.list, 10.0, t.line);
    if look.rows.is_empty() {
        ink.text_mid(&f, b.list, &look.empty, t.muted);
    }
    for (i, ((row, r), icon)) in look.rows.iter().zip(&b.rows).zip(icons).enumerate() {
        let n = look.first + i;
        let r = R::new(r.x + 4.0, r.y + 2.0, r.w - 8.0, r.h - 4.0);
        if look.hl == Some(n) {
            ink.fill(r, 8.0, t.accent_soft);
        } else if hover == Some(Hit::Pick(PickHit::Row(n))) {
            ink.fill(r, 8.0, t.panel2);
        }
        ink.program_icon(icon, &row.name, R::new(r.x + 8.0, r.y + (r.h - ICON) / 2.0, ICON, ICON));
        let tx = r.x + 8.0 + ICON + 12.0;
        let w = ink.text(&f, R::new(tx, r.y, r.right() - 10.0 - tx, r.h), &row.name, t.text);
        ink.text(&f, R::new(tx + w + 10.0, r.y, r.right() - 10.0 - tx - w - 10.0, r.h), &row.sub, t.muted);
    }
    let bf = m.font(Family::Ui, 13.0, Weight::Medium);
    for ((btn, r), (_, s)) in b.buttons.iter().zip(&look.buttons) {
        if hover == Some(Hit::Pick(PickHit::Button(*btn))) {
            ink.fill(*r, 10.0, t.panel);
        }
        ink.border(*r, 10.0, t.line);
        ink.text_mid(&bf, *r, s, t.text);
    }
    cv
}

pub fn complete(
    rows: &[String],
    hl: Option<usize>,
    b: &(R, Vec<R>),
    hover: Option<Hit>,
    t: &Theme,
    m: &Metrics,
) -> Canvas {
    let (r, boxes) = b;
    let (mut cv, ox, oy) = canvas_for(*r, 1.0, m);
    let mut ink = Ink::new(&mut cv, t, m, (ox, oy));
    ink.fill(*r, 12.0, alpha(t.panel2, 0.98));
    ink.border(*r, 12.0, t.line);
    let f = m.font(Family::Mono, 13.0, Weight::Regular);
    for (i, (s, q)) in rows.iter().zip(boxes).enumerate() {
        let on = hl == Some(i);
        if on {
            ink.fill(*q, 8.0, t.accent_soft);
        } else if hover == Some(Hit::Bits(crate::files_bits_look::BitsHit::Complete(i))) {
            ink.fill(*q, 8.0, t.panel);
        }
        ink.text(&f, R::new(q.x + 10.0, q.y, q.w - 20.0, q.h), s, t.text);
    }
    cv
}
