//! Wave 60: the file view's floating panels, each an image of its own above the window's (so the glass shader
//! under it blurs the view, files_page): the context menu and its submenu (Ordner.dc.html: panel at 92 %, line
//! border and ring, radius 14, entries 34 high, the menu with HUD brackets), the copy window (Kopieren.dc.html:
//! radius 22, panel at 94 %, brackets, the choices, the box "for all", the buttons), its note card and the
//! properties panel in the copy window's style; and the card of one thing's properties they and the Details pane
//! share. Wave 63: "Anderes Programm wählen …" in the copy window's style.

use crate::canvas::{Box2, Canvas};
use crate::deco::hud;
use crate::files_draw::Ink;
use crate::files_icons::{self as icons, Shape};
use crate::files_layout::{Metrics, R};
use crate::files_layout_float::{CopyBox, MenuBox, PropsBox};
use crate::files_layout_pick::{ICON, PickBox};
use crate::files_look::{CardLook, CopyLook, Hit, Mark, MenuLook, PickHit, PickLook};
use crate::library::Icon;
use crate::text::{Family, Weight};
use crate::theme::{Theme, alpha};

/// "Beide vergleichen"'s picture in each card (design px).
const PREVIEW: (f32, f32) = (96.0, 72.0);

/// An image for a panel at `r` (design px), `margin` design px wider on each side (the brackets reach out).
pub fn canvas_for(r: R, margin: f32, m: &Metrics) -> (Canvas, f32, f32) {
    let k = m.geo.board as f32;
    let (w, h) = (((r.w + 2.0 * margin) * k).ceil() as i32, ((r.h + 2.0 * margin) * k).ceil() as i32);
    (Canvas::new(w, h), r.x - margin, r.y - margin)
}

/// A panel's frame: its glass fill, the line border and the 1 px ring outside it, the brackets when `hud`.
fn frame(ink: &mut Ink, r: R, radius: f32, fill: f32, hud_on: bool) {
    let t = ink.t;
    ink.fill(r, radius, alpha(t.panel, fill));
    ink.border(r, radius, t.line);
    ink.border(R::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), radius + 1.0, t.line);
    if hud_on {
        let b = ink.b(r);
        hud::brackets(ink.c, b, t);
    }
}

pub fn menu(look: &MenuLook, b: &MenuBox, level: usize, hover: Option<Hit>, t: &Theme, m: &Metrics) -> Canvas {
    let margin = hud::BRACKET_OUT;
    let (mut c, ox, oy) = canvas_for(b.r, margin, m);
    let mut ink = Ink::new(&mut c, t, m, (ox, oy));
    frame(&mut ink, b.r, 14.0, 0.92, level == 0);
    let key = m.font(Family::Mono, 11.0, Weight::Regular);
    for (i, (e, r)) in look.entries.iter().zip(&b.entries).enumerate() {
        let Some(text) = &e.text else {
            ink.fill(R::new(r.x + 6.0, r.y + 4.0, r.w - 12.0, 1.0), 0.0, t.line);
            continue;
        };
        if e.enabled && (e.open || hover == Some(Hit::Menu(level, i))) {
            ink.fill(*r, 8.0, t.accent_soft);
        }
        let x = r.x + 12.0;
        let col = if !e.enabled { t.line_strong } else if e.muted { t.muted } else { t.text };
        match (e.mark, e.icon, e.swatch) {
            (Mark::RadioOn, _, _) => ink.fill(R::new(x + 5.0, r.y + r.h / 2.0 - 4.0, 8.0, 8.0), 4.0, t.accent),
            (Mark::CheckOn, _, _) => ink.icon(Shape::Check, x, r.y + (r.h - 18.0) / 2.0, 18.0, 2.0, t.accent),
            (_, Some(ic), _) => {
                let ic_col = if !e.enabled { t.line_strong } else if e.strong { t.accent } else { t.text };
                ink.icon(icons::of_menu(ic), x, r.y + (r.h - 18.0) / 2.0, 18.0, 1.8, ic_col);
            }
            (_, None, Some(n)) => ink.fill(R::new(x, r.y + (r.h - 18.0) / 2.0, 18.0, 18.0), 5.0, t.kontext[(n as usize) % 3]),
            _ => {}
        }
        let has_slot = e.icon.is_some() || e.swatch.is_some() || e.mark != Mark::None;
        let tx = if has_slot { x + 18.0 + 12.0 } else { x };
        let f = m.font(Family::Ui, 14.0, if e.strong { Weight::SemiBold } else { Weight::Regular });
        let kw = if e.sub { 20.0 } else { m.width(&key, &e.key) + 12.0 };
        ink.text(&f, R::new(tx, r.y, r.right() - 12.0 - kw - tx, r.h), text, col);
        let right = R::new(r.x, r.y, r.w - 12.0, r.h);
        if e.sub {
            let sf = m.font(Family::Ui, 14.0, Weight::Regular);
            ink.text_right(&sf, right, "›", col);
        } else if !e.key.is_empty() {
            ink.text_right(&key, right, &e.key, t.muted);
        }
    }
    c
}

pub fn copy(look: &CopyLook, b: &CopyBox, hover: Option<Hit>, pics: &crate::files_thumbs::Pics, t: &Theme, m: &Metrics) -> Canvas {
    let margin = hud::BRACKET_OUT;
    let (mut c, ox, oy) = canvas_for(b.r, margin, m);
    let mut ink = Ink::new(&mut c, t, m, (ox, oy)).with(pics);
    frame(&mut ink, b.r, 22.0, 0.94, true);
    let tr = b.title;
    ink.icon(Shape::Copy, tr.x, tr.y + 3.0, 22.0, 1.8, t.accent);
    let title = m.font(Family::Display, 22.0, Weight::SemiBold);
    let lf = m.label(11.0);
    let sw = m.width(&lf, &look.state.to_uppercase());
    ink.text(&title, R::new(tr.x + 34.0, tr.y, tr.w - 34.0 - sw - 12.0, tr.h), &look.title, t.text);
    ink.text_right(&lf, tr, &look.state.to_uppercase(), if look.waits { t.warm } else { t.accent });
    spans(&mut ink, b.from_to, &look.from_to, 14.0, false);
    ink.fill(b.bar, 5.0, t.panel2);
    ink.border(b.bar, 5.0, t.line);
    let fill = R::new(b.bar.x, b.bar.y, b.bar.w * look.fraction.clamp(0.0, 1.0), b.bar.h);
    if fill.w > 0.0 {
        ink.fill(fill, 5.0, if look.waits { t.warm } else { t.accent });
    }
    let mono = m.font(Family::Mono, 12.0, Weight::Regular);
    ink.text(&mono, b.figures, &look.left, t.muted);
    ink.text_right(&mono, b.figures, &look.right, t.muted);
    if let Some(s) = b.sep {
        ink.fill(s, 0.0, t.line);
    }
    if let (Some(q), Some(qr)) = (&look.question, b.question) {
        spans(&mut ink, qr, &q.text, 16.0, true);
        if let (Some((a, z)), Some((ar, zr))) = (&q.compare, b.compare) {
            // Wave 63: each side's picture at the card's right where it is a JPEG (the draft's preview).
            for (cl, r, pic) in [(a, ar, q.pictures.0), (z, zr, q.pictures.1)] {
                ink.fill(r, 14.0, t.panel2);
                ink.border(r, 14.0, t.line);
                let room = if ink.has(pic) { PREVIEW.0 + 12.0 } else { 0.0 };
                ink.picture(pic, R::new(r.right() - 14.0 - PREVIEW.0, r.y + 12.0, PREVIEW.0, PREVIEW.1.min(r.h - 24.0)));
                card(&mut ink, cl, R::new(r.x + 14.0, r.y + 12.0, r.w - 28.0 - room, r.h - 24.0), false);
            }
        }
        let tf = m.font(Family::Ui, 14.0, Weight::SemiBold);
        let sf = m.font(Family::Ui, 13.0, Weight::Regular);
        for (i, (ch, r)) in q.choices.iter().zip(&b.choices).enumerate() {
            let lit = ch.on || (ch.enabled && hover == Some(Hit::Choice(i)));
            ink.fill(*r, 14.0, if ch.on { t.accent_soft } else { t.panel });
            ink.border(*r, 14.0, if lit { t.accent } else { t.line });
            let ic = if !ch.enabled { t.line_strong } else if ch.on { t.accent } else { t.text };
            ink.icon(icons::of_choice(ch.icon), r.x + 16.0, r.y + (r.h - 22.0) / 2.0, 22.0, 1.8, ic);
            let tx = r.x + 16.0 + 22.0 + 14.0;
            let tw = r.right() - 16.0 - tx;
            ink.text(&tf, R::new(tx, r.y + 14.0, tw, 20.0), &ch.title, if ch.enabled { t.text } else { t.line_strong });
            ink.text(&sf, R::new(tx, r.y + 34.0, tw, 20.0), &ch.sub, t.muted);
            if look.focus == Some(Hit::Choice(i)) {
                ink.ring(*r, 14.0);
            }
        }
        if let Some(fr) = b.for_all {
            let bx = R::new(fr.x, fr.y + 1.0, 18.0, 18.0);
            if q.for_all {
                ink.fill(bx, 4.0, t.accent);
                ink.icon(Shape::Check, bx.x + 2.0, bx.y + 2.0, 14.0, 3.0, t.on_accent);
            } else {
                ink.fill(bx, 4.0, t.panel2);
                ink.border(bx, 4.0, if hover == Some(Hit::ForAll) { t.accent } else { t.line_strong });
            }
            if look.focus == Some(Hit::ForAll) {
                ink.ring(bx, 4.0);
            }
            let f = m.font(Family::Ui, 14.0, Weight::Regular);
            ink.text(&f, R::new(fr.x + 28.0, fr.y, fr.w - 28.0, fr.h), crate::files_text::FOR_ALL, t.muted);
        }
    }
    let lf = m.font(Family::Ui, 14.0, Weight::Regular);
    for (s, r) in look.lines.iter().zip(&b.lines) {
        ink.text(&lf, *r, s, t.text);
    }
    buttons(&mut ink, &b.buttons.iter().zip(&look.buttons).map(|((h, r), (_, s))| (Hit::Button(*h), *r, s.as_str())).collect::<Vec<_>>(), hover, look.focus);
    c
}

fn buttons(ink: &mut Ink, list: &[(Hit, R, &str)], hover: Option<Hit>, focus: Option<Hit>) {
    let t = ink.t;
    let f = ink.font(Family::Ui, 14.0, Weight::SemiBold);
    for (h, r, s) in list {
        if hover == Some(*h) {
            ink.fill(*r, 14.0, t.panel);
        }
        ink.border(*r, 14.0, t.line_strong);
        ink.text_mid(&f, *r, s, t.text);
        if focus == Some(*h) {
            ink.ring(*r, 14.0);
        }
    }
}

/// A line in parts (`von Bilder (D:\Bilder) nach USB-Stick (E:)`): the marked parts strong (600) in the
/// question, text-coloured in a plain line; the last part is cut to fit.
fn spans(ink: &mut Ink, r: R, parts: &[(String, bool)], px: f32, question: bool) {
    let t = ink.t;
    let mut x = r.x;
    for (s, strong) in parts {
        let w = if question && *strong { Weight::SemiBold } else { Weight::Regular };
        let f = ink.font(Family::Ui, px, w);
        let col = if question || *strong { t.text } else { t.muted };
        x += ink.text(&f, R::new(x, r.y, r.right() - x, r.h), s, col);
    }
}

/// "Anderes Programm wählen …" in Explorer's style (the copy window's frame, title and buttons): the search field
/// as the command bar's, the rows with the program's icon, the highlighted one accent-soft.
pub fn pick(look: &PickLook, b: &PickBox, hover: Option<Hit>, icons: &[Icon], t: &Theme, m: &Metrics) -> Canvas {
    let margin = hud::BRACKET_OUT;
    let (mut c, ox, oy) = canvas_for(b.r, margin, m);
    let mut ink = Ink::new(&mut c, t, m, (ox, oy));
    frame(&mut ink, b.r, 22.0, 0.94, true);
    let title = m.font(Family::Display, 22.0, Weight::SemiBold);
    ink.text(&title, b.title, &look.title, t.text);
    let lf = m.font(Family::Ui, 14.0, Weight::Regular);
    ink.text(&lf, b.line, &look.line, t.muted);
    let s = b.search;
    ink.fill(s, 12.0, t.panel);
    ink.border(s, 12.0, if look.search.focused { t.accent } else { t.line });
    ink.icon(Shape::Search, s.x + 14.0, s.y + (s.h - 16.0) / 2.0, 16.0, 1.8, t.muted);
    ink.search_text(&lf, R::new(s.x + 40.0, s.y, s.w - 54.0, s.h), &look.search, &look.placeholder);
    ink.border(b.list, 12.0, t.line);
    if look.rows.is_empty() {
        ink.text_mid(&lf, b.list, &look.empty, t.muted);
    }
    let sub = m.font(Family::Ui, 13.0, Weight::Regular);
    for (i, ((row, r), icon)) in look.rows.iter().zip(&b.rows).zip(icons).enumerate() {
        let n = look.first + i;
        let r = R::new(r.x + 4.0, r.y + 2.0, r.w - 8.0, r.h - 4.0);
        if look.hl == Some(n) {
            ink.fill(r, 10.0, t.accent_soft);
        } else if hover == Some(Hit::Pick(PickHit::Row(n))) {
            ink.fill(r, 10.0, t.panel);
        }
        ink.program_icon(icon, &row.name, R::new(r.x + 10.0, r.y + (r.h - ICON) / 2.0, ICON, ICON));
        let tx = r.x + 10.0 + ICON + 14.0;
        let w = ink.text(&lf, R::new(tx, r.y, r.right() - 12.0 - tx, r.h), &row.name, t.text);
        ink.text(&sub, R::new(tx + w + 12.0, r.y, r.right() - 12.0 - tx - w - 12.0, r.h), &row.sub, t.muted);
    }
    let list: Vec<(Hit, R, &str)> = b.buttons.iter().zip(&look.buttons).map(|((h, r), (_, s))| (Hit::Pick(PickHit::Button(*h)), *r, s.as_str())).collect();
    buttons(&mut ink, &list, hover, None);
    c
}

pub fn note(lines: &[String], r: R, t: &Theme, m: &Metrics) -> Canvas {
    let (mut c, ox, oy) = canvas_for(r, 1.0, m);
    let mut ink = Ink::new(&mut c, t, m, (ox, oy));
    ink.fill(r, 14.0, alpha(t.panel, 0.8));
    ink.border(r, 14.0, t.line);
    ink.icon(Shape::Info, r.x + 16.0, r.y + 14.0, 16.0, 1.8, t.kontext[2]);
    let f = m.font(Family::Ui, 13.0, Weight::Regular);
    for (i, l) in lines.iter().enumerate() {
        ink.text(&f, R::new(r.x + 44.0, r.y + 12.0 + i as f32 * 20.0, r.w - 60.0, 20.0), l, t.muted);
    }
    c
}

pub fn props(look: &CardLook, b: &PropsBox, hover: Option<Hit>, t: &Theme, m: &Metrics) -> Canvas {
    let margin = hud::BRACKET_OUT;
    let (mut c, ox, oy) = canvas_for(b.r, margin, m);
    let mut ink = Ink::new(&mut c, t, m, (ox, oy));
    frame(&mut ink, b.r, 22.0, 0.94, true);
    let h = b.head;
    ink.icon(Shape::Ico(look.icon), h.x, h.y + 4.0, 40.0, 1.5, icons::colour(t, look.icon));
    let title = m.font(Family::Display, 22.0, Weight::SemiBold);
    ink.text(&title, R::new(h.x + 54.0, h.y, h.w - 54.0, 28.0), &look.title, t.text);
    let sf = m.font(Family::Ui, 13.0, Weight::Regular);
    ink.text(&sf, R::new(h.x + 54.0, h.y + 28.0, h.w - 54.0, 20.0), &look.sub, t.muted);
    let lf = m.label(11.0);
    let vf = m.font(Family::Ui, 14.0, Weight::Regular);
    for ((k, v), r) in look.rows.iter().zip(&b.rows) {
        ink.text(&lf, R::new(r.x, r.y, 150.0, r.h), &k.to_uppercase(), t.muted);
        ink.text(&vf, R::new(r.x + 160.0, r.y, r.w - 160.0, r.h), v, t.text);
    }
    buttons(&mut ink, &[(Hit::PropsClose, b.close, "Schließen")], hover, None);
    c
}

/// One thing's properties: its icon, name and the line under it, then the rows (label over value in the narrow
/// Details pane, label beside value in a compare card).
pub fn card(ink: &mut Ink, c: &CardLook, r: R, pane: bool) {
    let t = ink.t;
    let mut y = r.y;
    if pane {
        ink.icon(Shape::Ico(c.icon), r.x + (r.w - 72.0) / 2.0, y, 72.0, 1.2, icons::colour(t, c.icon));
        y += 72.0 + 16.0;
    }
    let tf = ink.font(Family::Display, 18.0, Weight::SemiBold);
    ink.text(&tf, R::new(r.x, y, r.w, 24.0), &c.title, t.text);
    y += 24.0;
    let sf = ink.font(Family::Ui, 13.0, Weight::Regular);
    if !c.sub.is_empty() {
        ink.text(&sf, R::new(r.x, y, r.w, 20.0), &c.sub, t.muted);
        y += 20.0;
    }
    y += 8.0;
    let lf = ink.m.label(10.0);
    for (k, v) in &c.rows {
        if pane {
            ink.text(&lf, R::new(r.x, y, r.w, 16.0), &k.to_uppercase(), t.muted);
            ink.text(&sf, R::new(r.x, y + 16.0, r.w, 20.0), v, t.text);
            y += 44.0;
        } else {
            ink.text(&lf, R::new(r.x, y, 110.0, 20.0), &k.to_uppercase(), t.muted);
            ink.text(&sf, R::new(r.x + 116.0, y, r.w - 116.0, 20.0), v, t.text);
            y += 20.0;
        }
        if y > r.bottom() {
            break;
        }
    }
}

/// The physical rectangle (relative to the content) an image made by `canvas_for(r, margin)` covers.
pub fn placed(r: R, margin: f32, m: &Metrics) -> Box2 {
    let k = m.geo.board as f32;
    Box2 { x: (r.x - margin) * k, y: (r.y - margin) * k, w: (r.w + 2.0 * margin) * k, h: (r.h + 2.0 * margin) * k }
}
