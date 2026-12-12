//! Wave 61: the BitsOS look's window content as one cached image (what floats is drawn on its own:
//! files_bits_draw_float), exactly the draft's sizes, radii and fonts (plan/spec/dateiansicht-bitsos/project) in
//! design v2's theme tokens, as the Windows look's (files_draw: its `Ink` draws both): #121a16 `bg`, #1b2520
//! `panel`, #0c120f `panel2`, #2b3731 `line`, #6b7a71 `line_strong`, #7fcfa0 `accent`, #1f3a2c `accent_soft`,
//! #a3b0a8 `muted`, #e3bd5f `warm`, the context colours. The scanlines are the global shader's over every window;
//! the window's frame and its 44 px header are bitscomp's deco.

use crate::canvas::Canvas;
use crate::files_bits_layout::{Address, Layout};
use crate::files_bits_look::{BitsHit, BitsLook, CrumbLook, Left, PlaceIco};
use crate::files_bits_text as bw;
use crate::files_draw::Ink;
use crate::files_icons::{self as icons, Shape};
use crate::files_layout::{Metrics, R};
use crate::files_look::{FieldLook, Hit, Ico};
use crate::text::{Family, Font, Weight};
use crate::theme::{Rgba, Theme, alpha};

/// Pixels to the right per pixel up of a hidden file's name (a face without an italic file: slanted).
pub const SLANT: f32 = 0.2;

pub fn draw(look: &BitsLook, lay: &Layout, t: &Theme, m: &Metrics, pics: &crate::files_thumbs::Pics, (w, h): (i32, i32)) -> Canvas {
    let mut c = Canvas::new(w, h);
    c.clear(t.bg);
    let mut ink = Ink::new(&mut c, t, m, (0.0, 0.0)).with(pics);
    let hover = look.hover;
    for i in 0..lay.panes.len() {
        crate::files_bits_draw_panes::pane(&mut ink, look, lay, i, hover);
    }
    if lay.panes.len() == 2 {
        let p = lay.panes[1].r;
        ink.vline(p.x - 1.0, p.y, p.h, t.line);
    }
    ink.fill(lay.areas.bar, 0.0, t.bg);
    bar(&mut ink, look, lay, hover);
    match (&look.left, lay.areas.left) {
        (Left::Places(rows), Some(l)) => places(&mut ink, rows, lay, l, look.split, hover),
        (Left::Tree(tl), Some(l)) => tree(&mut ink, tl, lay, l, hover),
        _ => {}
    }
    if let (Some(info), Some(ib)) = (&look.info, &lay.info) {
        crate::files_bits_draw_panes::info(&mut ink, info, ib, hover);
    }
    if let (Some(b), Some(bb)) = (&look.bar, &lay.bar) {
        status(&mut ink, b, bb);
    }
    if let Some(f) = lay.areas.foot {
        ink.fill(f, 0.0, t.bg);
        ink.hline(0.0, f.y, f.w, t.line);
        let lf = m.label(10.0);
        ink.text(&lf, R::new(18.0, f.y, f.w - 36.0, f.h), &bw::SPLIT_HINT.to_uppercase(), t.muted);
    }
    if let Some((x, y, fw, fh)) = look.frame {
        let r = R::new(x, y, fw, fh);
        ink.fill(r, 2.0, alpha(t.accent_soft, 0.6));
        ink.border(r, 2.0, t.accent);
    }
    if let Some(d) = &look.drag {
        let f = ink.font(Family::Ui, 13.0, Weight::Medium);
        let r = R::new(d.x + 14.0, d.y + 14.0, ink.width(&f, &d.text) + 24.0, 30.0);
        ink.fill(r, 10.0, t.panel);
        ink.border(r, 10.0, t.accent);
        ink.text(&f, R::new(r.x + 12.0, r.y, r.w - 24.0, r.h), &d.text, t.text);
    }
    c
}

/// A hidden file's name: muted and slanted (Baum.dc.html's `.hid`).
pub fn oblique(ink: &mut Ink, f: &Font, r: R, s: &str, col: Rgba) {
    let b = ink.b(r);
    let band = crate::layout::Rect {
        x: b.x.round() as i32,
        y: b.y.round() as i32,
        w: b.w.round() as i32,
        h: b.h.round() as i32,
    };
    ink.c.text_oblique(f, band, s, col, SLANT);
}

/// A `.tool` of the boards (36 high, radius 10): pressed accent-soft with its icon in the accent, under the
/// pointer the panel; its icon 18 and its text 13/500 8 apart, from 12 in (centred without text).
fn tool(ink: &mut Ink, r: R, shape: Shape, text: Option<&str>, pressed: bool, hover: bool, col: Rgba) {
    let t = ink.t;
    if pressed {
        ink.fill(r, 10.0, t.accent_soft);
    } else if hover {
        ink.fill(r, 10.0, t.panel);
    }
    let ic = if pressed { t.accent } else { col };
    match text {
        Some(s) => {
            ink.icon(shape, r.x + 12.0, r.y + (r.h - 18.0) / 2.0, 18.0, 1.8, ic);
            let f = ink.font(Family::Ui, 13.0, Weight::Medium);
            ink.text(&f, R::new(r.x + 12.0 + 18.0 + 8.0, r.y, r.w - 50.0, r.h), s, t.text);
        }
        None => ink.icon(shape, r.x + (r.w - 18.0) / 2.0, r.y + (r.h - 18.0) / 2.0, 18.0, 1.8, ic),
    }
}

fn bar(ink: &mut Ink, look: &BitsLook, lay: &Layout, hover: Option<Hit>) {
    let t = ink.t;
    let b = lay.areas.bar;
    ink.hline(0.0, b.bottom() - 1.0, b.w, t.line);
    tool(
        ink,
        lay.back,
        Shape::Back,
        None,
        false,
        look.back && hover == Some(Hit::Back),
        if look.back { t.text } else { t.line_strong },
    );
    tool(
        ink,
        lay.forward,
        Shape::Forward,
        None,
        false,
        look.forward && hover == Some(Hit::Forward),
        if look.forward { t.text } else { t.line_strong },
    );
    if let Some(a) = &lay.address {
        address(ink, look, a, hover);
    }
    if let Some((group, buttons)) = &lay.switch {
        ink.fill(*group, 12.0, t.panel2);
        ink.border(*group, 12.0, t.line);
        let shapes = [Shape::Grid, Shape::Compact, Shape::List];
        for (i, (mode, r)) in buttons.iter().enumerate() {
            let on = look.mode == *mode;
            let hv = hover == Some(Hit::Bits(BitsHit::View(*mode)));
            if on {
                ink.fill(*r, 10.0, t.accent_soft);
            } else if hv {
                ink.fill(*r, 10.0, t.panel);
            }
            ink.icon(
                shapes[i],
                r.x + (r.w - 16.0) / 2.0,
                r.y + (r.h - 16.0) / 2.0,
                16.0,
                1.8,
                if on { t.accent } else { t.muted },
            );
        }
    }
    if let Some(s) = lay.sep {
        ink.fill(s, 0.0, t.line);
    }
    let bh = |h: BitsHit| hover == Some(Hit::Bits(h));
    let split = if look.split { bw::UNSPLIT } else { bw::SPLIT };
    tool(ink, lay.split, Shape::Split, Some(split), look.split, bh(BitsHit::Split), t.text);
    if let Some(r) = lay.hidden {
        tool(ink, r, Shape::Eye, Some(bw::HIDDEN), true, bh(BitsHit::Hidden), t.text);
    }
    let searching = look.panes.get(look.active).is_some_and(|p| p.search.is_some());
    tool(ink, lay.search, Shape::Search, None, searching, bh(BitsHit::Search), t.text);
    tool(ink, lay.menu, Shape::Lines, None, false, bh(BitsHit::Menu), t.text);
}

/// The address (Main.dc.html: the field 40 high, radius 12, panel2, the crumbs and the hint; Baum.dc.html: as
/// text with an accent border, the label "PFAD", the path in mono 14 and "Esc zurück zur Leiste").
fn address(ink: &mut Ink, look: &BitsLook, a: &Address, hover: Option<Hit>) {
    let t = ink.t;
    let Some(p) = look.panes.get(look.active) else { return };
    ink.fill(a.r, 12.0, t.panel2);
    let lf = ink.m.label(10.0);
    if let Some((label, text, hint)) = a.edit {
        ink.border(a.r, 12.0, t.accent);
        let (word, hint_s, field) = match (&p.edit, &p.search) {
            (Some(f), _) => (bw::PATH, bw::PATH_HINT, f),
            (None, Some(f)) => (bw::SEARCH, bw::SEARCH_HINT, f),
            (None, None) => return,
        };
        ink.text(&lf, label, &word.to_uppercase(), t.accent);
        let mono = ink.font(Family::Mono, 14.0, Weight::Regular);
        let f = if p.edit.is_some() { mono } else { ink.font(Family::Ui, 14.0, Weight::Regular) };
        ink.field(&f, text, field, t.text);
        ink.text(&lf, hint, &hint_s.to_uppercase(), t.muted);
        return;
    }
    ink.border(a.r, 12.0, if hover == Some(Hit::Address) { t.line_strong } else { t.line });
    crumbs(ink, &p.crumbs, &a.crumbs, a.cut, true, true, hover);
    ink.text(&lf, a.hint, &bw::BAR_HINT.to_uppercase(), t.muted);
}

/// Crumbs (14 px, the last 600, `›` in line-strong between them; the icon 16, the home's in the accent);
/// `active`: in the text colour, else muted (the inactive pane, Geteilt.dc.html).
pub fn crumbs(
    ink: &mut Ink,
    list: &[CrumbLook],
    boxes: &[(usize, R)],
    cut: bool,
    trailing: bool,
    active: bool,
    hover: Option<Hit>,
) {
    let t = ink.t;
    let f = ink.font(Family::Ui, 14.0, Weight::Regular);
    let bold = ink.font(Family::Ui, 14.0, Weight::SemiBold);
    let sw = ink.width(&f, "›");
    let col = if active { t.text } else { t.muted };
    if cut && let Some((_, first)) = boxes.first() {
        let ew = ink.width(&f, "…");
        ink.text(&f, R::new(first.x - 4.0 - sw - ew, first.y, ew, first.h), "…", t.muted);
        ink.text(&f, R::new(first.x - 2.0 - sw, first.y, sw + 1.0, first.h), "›", t.line_strong);
    }
    for (i, r) in boxes {
        let Some(c) = list.get(*i) else { continue };
        if active && hover == Some(Hit::Bits(BitsHit::Crumb(*i))) {
            ink.fill(*r, 8.0, t.panel);
        }
        let mut x = r.x + 10.0;
        if let Some(ic) = c.icon {
            let ic_col = if !active {
                t.muted
            } else if ic == Ico::Home {
                t.accent
            } else {
                icons::colour(t, ic)
            };
            ink.icon(Shape::Ico(ic), x, r.y + (r.h - 16.0) / 2.0, 16.0, 1.8, ic_col);
            x += 24.0;
        }
        let last = *i + 1 == list.len();
        ink.text(if last { &bold } else { &f }, R::new(x, r.y, r.right() - 10.0 - x, r.h), &c.text, col);
        if !last || trailing {
            ink.text(&f, R::new(r.right() + 2.0, r.y, sw + 1.0, r.h), "›", t.line_strong);
        }
    }
}

/// A place's or a row's icon colour as the board draws it (the home and Downloads in the accent).
fn place_colour(t: &Theme, i: PlaceIco) -> Rgba {
    match i {
        PlaceIco::Ico(Ico::Home) => t.accent,
        PlaceIco::Ico(i) => icons::colour(t, i),
        PlaceIco::Root => t.muted,
    }
}

/// Main's rows with their icons and the devices' bars; the split view's (Geteilt.dc.html) are names only.
fn places(
    ink: &mut Ink,
    rows: &[crate::files_bits_look::PlaceRow],
    lay: &Layout,
    l: R,
    split: bool,
    hover: Option<Hit>,
) {
    let t = ink.t;
    ink.fill(l, 0.0, t.bg);
    ink.vline(l.right() - 1.0, l.y, l.h, t.line);
    let lf = ink.m.label(11.0);
    for (i, (row, pb)) in rows.iter().zip(&lay.places).enumerate() {
        if let (Some(h), Some(hr)) = (&row.head, pb.head) {
            ink.text(&lf, hr, &h.to_uppercase(), t.muted);
        }
        let r = pb.r;
        if r.bottom() > l.bottom() {
            break;
        }
        if row.target {
            ink.fill(r, 8.0, t.accent_soft);
            ink.border(r, 8.0, t.accent);
        } else if row.selected {
            ink.fill(r, 8.0, t.accent_soft);
        } else if hover == Some(Hit::Bits(BitsHit::Place(i))) {
            ink.fill(r, 8.0, t.panel);
        }
        if row.other && !row.target {
            ink.border(r, 8.0, t.line);
        }
        let tx = if split {
            r.x + 10.0
        } else {
            let shape = match row.icon {
                PlaceIco::Ico(i) => Shape::Ico(i),
                PlaceIco::Root => Shape::Root,
            };
            let iy = if row.device.is_some() { r.y + 8.0 + 1.0 } else { r.y + (r.h - 18.0) / 2.0 };
            ink.icon(shape, r.x + 10.0, iy, 18.0, 1.8, place_colour(t, row.icon));
            r.x + 10.0 + 18.0 + 10.0
        };
        let f = ink.font(Family::Ui, 13.0, if row.selected { Weight::SemiBold } else { Weight::Regular });
        match row.device.as_ref().filter(|_| !split) {
            None => {
                let w = ink.text(&f, R::new(tx, r.y, r.right() - 10.0 - tx, r.h), &row.text, t.text);
                if !row.tail.is_empty() {
                    let mono = ink.font(Family::Mono, 12.0, Weight::Regular);
                    ink.text(&mono, R::new(tx + w + 4.0, r.y, 40.0, r.h), &row.tail, t.muted);
                }
            }
            Some(d) => {
                let right = if pb.eject.is_some() { r.right() - 10.0 - 28.0 - 10.0 } else { r.right() - 10.0 };
                let cw = (right - tx).max(0.0);
                ink.text(&f, R::new(tx, r.y + 8.0, cw, 20.0), &row.text, t.text);
                let bar = R::new(tx, r.y + 8.0 + 20.0 + 5.0, cw, 4.0);
                ink.fill(bar, 2.0, t.panel2);
                if let Some(u) = d.used {
                    ink.fill(
                        R::new(bar.x, bar.y, bar.w * u.clamp(0.0, 1.0), bar.h),
                        2.0,
                        if d.low { t.warm } else { t.accent },
                    );
                }
                let sf = ink.font(Family::Ui, 11.0, Weight::Regular);
                ink.text(&sf, R::new(tx, bar.bottom() + 5.0, cw, 20.0), &d.caption, t.muted);
                if let Some(e) = pb.eject {
                    if hover == Some(Hit::Bits(BitsHit::Eject(i))) {
                        ink.fill(e, 10.0, t.panel);
                    }
                    ink.icon(Shape::Eject, e.x + 7.0, e.y + 7.0, 14.0, 2.0, t.muted);
                }
            }
        }
    }
}

fn tree(ink: &mut Ink, tl: &crate::files_bits_look::TreeLook, lay: &Layout, l: R, hover: Option<Hit>) {
    let t = ink.t;
    let Some(tb) = &lay.tree else { return };
    ink.fill(l, 0.0, t.bg);
    let f = ink.font(Family::Ui, 13.0, Weight::Regular);
    let bold = ink.font(Family::Ui, 13.0, Weight::SemiBold);
    let mono = ink.font(Family::Mono, 13.0, Weight::Regular);
    let tag = ink.font(Family::Mono, 10.0, Weight::Regular);
    let twist = ink.font(Family::Ui, 10.0, Weight::Regular);
    for (i, (row, r)) in tl.rows.iter().zip(&tb.rows).enumerate() {
        if !r.meets(&tb.view) {
            continue;
        }
        if row.selected {
            ink.fill(*r, 6.0, t.accent_soft);
        } else if hover == Some(Hit::Bits(BitsHit::Tree(i))) || hover == Some(Hit::Bits(BitsHit::Twist(i))) {
            ink.fill(*r, 6.0, t.panel);
        }
        let tw = crate::files_bits_layout::twist(*r, row.depth);
        ink.text_mid(&twist, tw, if row.open { "▾" } else { "›" }, t.line_strong);
        let x = tw.right() + 6.0;
        let col = if row.grey { t.muted } else { t.text };
        let mut right = r.right() - 8.0;
        if let Some((s, accent)) = &row.tag {
            let chip = crate::files_bits_layout::tree_tag(*r, ink.width(&tag, s));
            ink.border(chip, 6.0, if *accent { t.accent } else { t.line });
            ink.text_mid(&tag, chip, s, if *accent { t.accent } else { t.muted });
            right = chip.x - 6.0;
        }
        let face = if i == 0 {
            &mono
        } else if row.selected {
            &bold
        } else {
            &f
        };
        ink.text(face, R::new(x, r.y, (right - x).max(0.0), r.h), &row.name, col);
    }
    // The rows scroll under the label and the note.
    ink.fill(R::new(l.x, l.y, l.w - 1.0, tb.view.y - l.y), 0.0, t.bg);
    ink.fill(R::new(l.x, tb.view.bottom(), l.w - 1.0, l.bottom() - tb.view.bottom()), 0.0, t.bg);
    ink.vline(l.right() - 1.0, l.y, l.h, t.line);
    let lf = ink.m.label(11.0);
    ink.text(&lf, tb.label, &bw::FOLDERS.to_uppercase(), t.muted);
    let nf = ink.font(Family::Ui, 12.0, Weight::Regular);
    ink.text(&nf, tb.note, bw::TREE_NOTE, t.muted);
}

/// The status line (38 high, 12 px muted): the count and the selection, the free space and the slider, or the
/// keys' hint (Baum.dc.html).
fn status(ink: &mut Ink, b: &crate::files_bits_look::BarLook, bb: &crate::files_bits_layout::BarBox) {
    let t = ink.t;
    let s = bb.r;
    ink.fill(s, 0.0, t.bg);
    ink.hline(0.0, s.y, s.w, t.line);
    let f = ink.font(Family::Ui, 12.0, Weight::Regular);
    let line = if b.selection.is_empty() { b.count.clone() } else { format!("{} · {}", b.count, b.selection) };
    ink.text(&f, R::new(s.x + 18.0, s.y, (bb.free.x.min(bb.hint.x) - 16.0 - s.x - 18.0).max(0.0), s.h), &line, t.muted);
    let lf = ink.m.label(10.0);
    match (b.slider, bb.slider) {
        (Some(step), Some((label, track))) => {
            ink.text(&f, bb.free, &b.free, t.muted);
            ink.text(&lf, label, &bw::SIZE.to_uppercase(), t.muted);
            slider(ink, track, step);
        }
        _ => {
            ink.text(&lf, bb.hint, &bw::KEYS_HINT.to_uppercase(), t.muted);
        }
    }
}

/// The range input in the accent (accent-color #7fcfa0): the track 4 high, filled to the thumb, the thumb 16.
fn slider(ink: &mut Ink, track: R, step: usize) {
    let t = ink.t;
    let n = crate::files_bits::SLIDER_MAX as f32;
    let x = track.x + 8.0 + (track.w - 16.0) * (step as f32 - 1.0) / (n - 1.0);
    let y = track.y + track.h / 2.0;
    ink.fill(R::new(track.x, y - 2.0, track.w, 4.0), 2.0, t.line_strong);
    ink.fill(R::new(track.x, y - 2.0, x - track.x, 4.0), 2.0, t.accent);
    ink.fill(R::new(x - 8.0, y - 8.0, 16.0, 16.0), 8.0, t.accent);
}

/// A text field drawn in a crumb bar (the split view's path or search being typed).
pub fn bar_field(ink: &mut Ink, r: R, word: &str, field: &FieldLook, mono: bool) {
    let t = ink.t;
    let lf = ink.m.label(10.0);
    let lw = ink.text(&lf, R::new(r.x + 10.0, r.y, 80.0, r.h), &word.to_uppercase(), t.accent);
    let f =
        if mono { ink.font(Family::Mono, 14.0, Weight::Regular) } else { ink.font(Family::Ui, 14.0, Weight::Regular) };
    ink.field(&f, R::new(r.x + 10.0 + lw + 10.0, r.y, (r.w - lw - 30.0).max(0.0), r.h), field, t.text);
}
