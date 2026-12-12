//! A program window's laid-out parts drawn into one image of the window's content (so nothing the program sends
//! reaches past its window): the colours come from the theme by role, the type from the design's styles, the radii
//! from its tokens. Each run of items with one clip is drawn into a canvas of the clip's size and pasted, so a
//! scroll area's rows never reach over the parts around it.

use std::collections::HashMap;
use std::sync::Arc;

use progwin::{Icon, Role};

use crate::canvas::{Box2, Canvas, Glyph, glyph_into};
use crate::chrome_draw::Px;
use crate::icon_png::Argb;
use crate::layout::Rect;
use crate::page::Part;
use crate::page_confirm::Dialog;
use crate::pwin::lay::{Item, Laid, M, Paint, Pic};
use crate::theme::{Rgba, Theme};

/// What the image shows besides the layout: the part under the pointer, the field being edited, the confirm dialog
/// and its button under the pointer, the decoded pictures.
pub struct Look<'a> {
    pub laid: &'a Laid,
    pub hover: Option<Rect>,
    pub edit: Option<&'a crate::pwin::page::Editing>,
    pub dialog: Option<(&'a Dialog, Option<Part>)>,
    pub pics: &'a HashMap<String, Arc<Argb>>,
}

fn ink(t: &Theme, r: Role) -> Rgba {
    match r {
        Role::Plain => t.text,
        Role::Accent => t.accent,
        Role::Warn => t.danger,
        Role::Muted => t.muted,
    }
}

struct Pen<'a> {
    c: &'a mut Canvas,
    p: Px,
    t: &'a Theme,
    m: &'a M,
}

impl Pen<'_> {
    fn v(&self, board: f64) -> f32 {
        self.p.v((board * self.m.k) as f32)
    }

    fn small_r(&self) -> f32 {
        self.v((self.t.radius_card * crate::theme::RADIUS_SMALL / crate::theme::RADIUS_CARD) as f64)
    }
}

pub fn draw(l: &Look, t: &Theme, m: &M) -> Canvas {
    let content = l.laid.content;
    let main = Px::new(content, t.scale);
    let (w, h) = main.size();
    let mut c = Canvas::new(w, h);
    let items = &l.laid.items;
    let mut i = 0;
    while i < items.len() {
        let clip = items[i].clip;
        let end = items[i..].iter().position(|x| x.clip != clip).map_or(items.len(), |n| i + n);
        let px = Px::new(clip, t.scale);
        let (cw, ch) = px.size();
        let mut sub = Canvas::new(cw, ch);
        let mut pen = Pen { c: &mut sub, p: px, t, m };
        for it in &items[i..end] {
            one(&mut pen, it, l);
        }
        let at = main.r(clip);
        c.paste(&sub, at.x, at.y);
        i = end;
    }
    if let Some((d, hover)) = l.dialog {
        crate::page_confirm::draw(&mut c, &main, t, content, d, hover);
    }
    c
}

fn hovered(l: &Look, r: Rect) -> bool {
    l.hover.is_some_and(|h| r.contains((h.x + h.w / 2) as f64, (h.y + h.h / 2) as f64))
}

fn one(pen: &mut Pen, it: &Item, l: &Look) {
    let (t, m) = (pen.t, pen.m);
    let r = it.rect;
    let b = pen.p.b(r);
    let rr = pen.p.r(r);
    let hover = hovered(l, r);
    let line = pen.p.line();
    match &it.paint {
        Paint::Card(role) => {
            let rad = pen.v(t.radius_card as f64);
            pen.c.rrect(b, rad, if *role == Role::Muted { t.panel2 } else { t.panel });
            let edge = match role {
                Role::Accent => t.accent,
                Role::Warn => t.danger,
                _ => t.line,
            };
            pen.c.rrect_line(b, rad, line, edge);
        }
        Paint::Heading(text) => {
            pen.c.text_fit(&m.titel, rr, text, t.text);
        }
        Paint::Text(lines, role) => {
            for (n, s) in lines.iter().enumerate() {
                let band = Rect { y: r.y + n as i32 * m.l_text, h: m.l_text, ..r };
                pen.c.text_fit(&m.text, pen.p.r(band), s, ink(t, *role));
            }
        }
        Paint::Number { value, unit, label, role } => {
            let top = Rect { h: m.l_zahl, ..r };
            let x = pen.c.text_fit(&m.zahl, pen.p.r(top), value, ink(t, *role));
            let gap = pen.p.v(m.small as f32) as i32;
            let unit_band = pen.p.r(top);
            let unit_band = Rect { x: unit_band.x + x + gap, w: (unit_band.w - x - gap).max(0), ..unit_band };
            pen.c.text_fit(&m.klein, unit_band, unit, t.muted);
            if !label.is_empty() {
                pen.c.text_fit(&m.klein, pen.p.r(Rect { y: r.y + m.l_zahl, h: m.l_klein, ..r }), label, t.muted);
            }
        }
        Paint::Badge(text, role) => {
            let rad = b.h / 2.0;
            let (bg, fg) = match role {
                Role::Accent => (Some(t.accent_soft), t.accent),
                Role::Warn => (Some(t.danger_chip), t.danger),
                Role::Muted => (None, t.muted),
                Role::Plain => (Some(t.panel2), t.text),
            };
            if let Some(bg) = bg {
                pen.c.rrect(b, rad, bg);
            }
            pen.c.rrect_line(b, rad, line, if *role == Role::Plain || *role == Role::Muted { t.line } else { fg });
            pen.c.text_mid(&m.klein, rr, text, fg);
        }
        Paint::Button { text, role, enabled } => {
            let rad = pen.small_r();
            let lit = hover && *enabled;
            let (bg, edge, fg) = match role {
                Role::Accent if *enabled => (t.accent, t.accent, t.on_accent),
                Role::Warn if *enabled => (t.danger_chip, t.danger, t.danger),
                _ => (if lit { t.chip } else { t.panel2 }, if lit { t.accent } else { t.line }, if *enabled { ink(t, *role) } else { t.muted }),
            };
            pen.c.rrect(b, rad, bg);
            pen.c.rrect_line(b, rad, if lit { line * 2.0 } else { line }, edge);
            pen.c.text_mid(&m.text, rr, text, fg);
        }
        Paint::IconButton(icon, role) => {
            let rad = pen.small_r();
            pen.c.rrect(b, rad, if hover { t.chip } else { t.panel2 });
            pen.c.rrect_line(b, rad, line, if hover { t.accent } else { t.line });
            draw_icon(pen.c, *icon, b.inset(b.w * 0.25), ink(t, *role));
        }
        Paint::Toggle { label, on } => {
            let sw = Rect { x: r.x + r.w - m.field_h, y: r.y + (r.h - m.badge_h) / 2, w: m.field_h, h: m.badge_h };
            pen.c.text_fit(&m.text, pen.p.r(Rect { w: (r.w - m.field_h - m.small).max(0), ..r }), label, t.text);
            let s = pen.p.b(sw);
            let rad = s.h / 2.0;
            pen.c.rrect(s, rad, if *on { t.accent } else { t.panel2 });
            pen.c.rrect_line(s, rad, line, if *on || hover { t.accent } else { t.line_strong });
            let knob = s.h / 2.0 - pen.v(4.0);
            let cx = if *on { s.x + s.w - s.h / 2.0 } else { s.x + s.h / 2.0 };
            pen.c.disc(cx, s.y + s.h / 2.0, knob, if *on { t.on_accent } else { t.muted });
        }
        Paint::Field { label, text, hint } => {
            pen.c.text_fit(&m.klein, pen.p.r(Rect { h: m.l_klein, ..r }), label, t.muted);
            let bx = Rect { y: r.y + m.l_klein + m.small / 2, h: m.field_h, ..r };
            let fb = pen.p.b(bx);
            let rad = pen.small_r();
            let editing = l.edit.filter(|e| e.id == it.id);
            let text = editing.map_or(text.as_str(), |e| e.text.as_str());
            pen.c.rrect(fb, rad, t.panel2);
            pen.c.rrect_line(fb, rad, if editing.is_some() { line * 2.0 } else { line }, if editing.is_some() || hover { t.accent } else { t.line });
            let band = pen.p.r(Rect { x: bx.x + m.small * 2, w: (bx.w - m.small * 4).max(0), ..bx });
            if text.is_empty() && editing.is_none() {
                pen.c.text_fit(&m.text, band, hint, t.muted);
            } else {
                pen.c.text_fit(&m.text, band, text, t.text);
            }
            if let Some(e) = editing {
                let x = band.x + m.text.width(&e.before).min(band.w);
                let ch = m.text.height();
                pen.c.fill(x, band.y + (band.h - ch) / 2, line.round() as i32 + 1, ch, t.accent);
            }
        }
        Paint::Row { text, detail, badge, selected, .. } => {
            if *selected || hover {
                pen.c.rrect(b, pen.small_r(), if *selected { t.chip } else { t.panel2 });
            }
            let inner = Rect { x: r.x + m.small * 2, w: (r.w - m.small * 4).max(0), ..r };
            let badge_w = if badge.is_empty() { 0 } else { m.w(&m.klein, badge) + 3 * m.small };
            let words = Rect { w: (inner.w - badge_w).max(0), ..inner };
            if detail.is_empty() {
                pen.c.text_fit(&m.text, pen.p.r(words), text, t.text);
            } else {
                let top = (r.h - m.l_text - m.l_klein) / 2;
                pen.c.text_fit(&m.text, pen.p.r(Rect { y: r.y + top, h: m.l_text, ..words }), text, t.text);
                pen.c.text_fit(&m.klein, pen.p.r(Rect { y: r.y + top + m.l_text, h: m.l_klein, ..words }), detail, t.muted);
            }
            if !badge.is_empty() {
                let bb = Rect { x: inner.x + inner.w - badge_w + m.small, y: r.y + (r.h - m.badge_h) / 2, w: badge_w - m.small, h: m.badge_h };
                let bp = pen.p.b(bb);
                pen.c.rrect(bp, bp.h / 2.0, t.accent_soft);
                pen.c.text_mid(&m.klein, pen.p.r(bb), badge, t.accent);
            }
            let y = rr.y + rr.h - line.round() as i32;
            pen.c.fill(rr.x, y, rr.w, line.round() as i32, t.line);
        }
        Paint::Tab { text, chosen } | Paint::Side { text, chosen } => {
            let side = matches!(it.paint, Paint::Side { .. });
            let rad = if side { pen.small_r() } else { b.h / 2.0 };
            if *chosen || hover {
                pen.c.rrect(b, rad, if *chosen { t.accent_soft } else { t.panel2 });
            }
            let fg = if *chosen { t.accent } else if side { t.muted } else { t.text };
            if side {
                let band = pen.p.r(Rect { x: r.x + m.small * 2, w: (r.w - m.small * 4).max(0), ..r });
                pen.c.text_fit(&m.text, band, text, fg);
            } else {
                pen.c.text_mid(&m.text, rr, text, fg);
            }
        }
        Paint::Image { alt, pic } => match (pic, l.pics.get(&it.id)) {
            (Pic::Ready(..), Some(a)) => crate::library_draw::blit(pen.c, a, rr),
            _ => {
                pen.c.rrect(b, pen.small_r(), t.panel2);
                let words = if *pic == Pic::Failed { format!("Bild fehlt: {alt}") } else { alt.clone() };
                pen.c.text_mid(&m.klein, rr, &words, t.muted);
            }
        },
        Paint::Progress { permille, label } => {
            let bar = pen.p.b(Rect { h: m.bar_h, ..r });
            pen.c.rrect(bar, bar.h / 2.0, t.panel2);
            let done = Box2 { w: bar.w * (*permille).min(1000) as f32 / 1000.0, ..bar };
            if done.w > 0.0 {
                pen.c.rrect(done, bar.h / 2.0, t.accent);
            }
            if !label.is_empty() {
                pen.c.text_fit(&m.klein, pen.p.r(Rect { y: r.y + m.bar_h + m.small / 2, h: m.l_klein, ..r }), label, t.muted);
            }
        }
        Paint::Empty { title, lines } => {
            let inner = Rect { x: r.x + m.pad, y: r.y + m.pad, w: (r.w - 2 * m.pad).max(0), h: m.l_titel };
            pen.c.text_mid(&m.titel, pen.p.r(inner), title, t.text);
            for (n, s) in lines.iter().enumerate() {
                let band = Rect { y: inner.y + m.l_titel + n as i32 * m.l_text, h: m.l_text, ..inner };
                pen.c.text_mid(&m.text, pen.p.r(band), s, t.muted);
            }
        }
    }
}

/// An icon button's picture in `b` (the canvas's own glyphs where it has them, else drawn here).
fn draw_icon(c: &mut Canvas, icon: Icon, b: Box2, fg: Rgba) {
    let s = b.w.min(b.h);
    let (x0, y0) = (b.x + (b.w - s) / 2.0, b.y + (b.h - s) / 2.0);
    let p = |fx: f32, fy: f32| (x0 + fx * s, y0 + fy * s);
    let th = (s / 10.0).max(1.2);
    match icon {
        Icon::Close => glyph_into(c, Glyph::Close, b, fg),
        Icon::Back => glyph_into(c, Glyph::Back, b, fg),
        Icon::Forward => glyph_into(c, Glyph::Forward, b, fg),
        Icon::Add => {
            c.line(p(0.5, 0.15), p(0.5, 0.85), th, fg);
            c.line(p(0.15, 0.5), p(0.85, 0.5), th, fg);
        }
        Icon::Remove => c.line(p(0.15, 0.5), p(0.85, 0.5), th, fg),
        Icon::Check => {
            c.line(p(0.15, 0.55), p(0.4, 0.8), th, fg);
            c.line(p(0.4, 0.8), p(0.85, 0.25), th, fg);
        }
        Icon::Search => {
            let (cx, cy) = p(0.42, 0.42);
            c.ring(cx, cy, s * 0.27, th, fg);
            c.line(p(0.62, 0.62), p(0.88, 0.88), th, fg);
        }
        Icon::Refresh => {
            let (cx, cy) = p(0.5, 0.5);
            let round = std::f32::consts::TAU * s * 0.33;
            c.arc(cx, cy, s * 0.33, th, Some((round * 0.75, round * 0.25, round * 0.1)), fg);
            c.line(p(0.72, 0.18), p(0.8, 0.36), th, fg);
        }
        Icon::Edit => {
            c.line(p(0.2, 0.8), p(0.78, 0.22), th * 1.6, fg);
            c.line(p(0.15, 0.88), p(0.32, 0.86), th, fg);
        }
        Icon::More => {
            for fx in [0.2, 0.5, 0.8] {
                let (cx, cy) = p(fx, 0.5);
                c.disc(cx, cy, s * 0.08, fg);
            }
        }
    }
}
