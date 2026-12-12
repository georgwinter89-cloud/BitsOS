//! Wave 61: a pane of the BitsOS look and the information panel. A pane: its crumb bar in the split view (44,
//! panel2; the active one with the accent's 3 px line on top and "aktiv", the other dimmed to .86 with muted
//! crumbs: Geteilt.dc.html), its items (Symbole: the folder 76 and a picture's 104x78 frame with a JPEG's thumbnail
//! in it, the name 13 centred under it in up to two lines; Kompakt: the icon 18 and the name in a row of 34; Details: rows of 34 with the date, the size or a
//! folder's count and, alone, the rights in mono 12), its status line. A selected item is accent-soft with a 1 px
//! accent ring and its name 600; a hidden one slanted and muted; one being copied in faded with a dashed accent
//! frame and "wird kopiert".

use crate::files_bits_draw::{bar_field, crumbs, oblique};
use crate::files_bits_layout::{InfoBox, Layout};
use crate::files_bits_layout_panes::{Head, icon_cell};
use crate::files_bits_look::{BitsHit, BitsLook, InfoLook, ItemExtra, PaneLook};
use crate::files_bits_text as bw;
use crate::files_draw::Ink;
use crate::files_icons::{self as icons, Shape};
use crate::files_layout::R;
use crate::files_layout_body::Grid;
use crate::files_look::{Col, FieldLook, Hit, Ico, ItemLook, Mode};
use crate::text::{Family, Weight};
use crate::theme::{Rgba, alpha};

pub fn pane(ink: &mut Ink, look: &BitsLook, lay: &Layout, i: usize, hover: Option<Hit>) {
    let (Some(pb), Some(pl)) = (lay.panes.get(i), look.panes.get(i)) else { return };
    let t = ink.t;
    let active = i == look.active;
    // The inactive pane at .86 (Geteilt.dc.html): its colours mixed toward the ground.
    let dim = |c: Rgba| if active { c } else { alpha(c, 0.86) };
    let grid = pb.grid;
    match &pl.lines {
        Some((title, lines)) => {
            let f = ink.font(Family::Display, 18.0, Weight::SemiBold);
            ink.text(&f, R::new(grid.view.x + 20.0, grid.view.y + 18.0, grid.view.w - 40.0, 28.0), title, dim(t.text));
            let lf = ink.font(Family::Mono, 12.0, Weight::Regular);
            for (n, l) in lines.iter().enumerate() {
                ink.text(
                    &lf,
                    R::new(grid.view.x + 20.0, grid.view.y + 60.0 + n as f32 * 24.0, grid.view.w - 40.0, 20.0),
                    l,
                    dim(t.muted),
                );
            }
        }
        None => items(ink, pl, &grid, (look.split, look.step), hover, active),
    }
    if let Some((head, cols)) = &pb.head {
        ink.fill(R::new(pb.content.x, pb.content.y, pb.content.w, head.bottom() - pb.content.y), 0.0, t.bg);
        let lf = ink.m.label(10.0);
        for (h, r) in cols {
            let (s, right) = match h {
                Head::Col(Col::Name) => ("NAME", false),
                Head::Col(Col::Date) => ("GEÄNDERT", true),
                Head::Col(Col::Size) => ("GRÖSSE", true),
                Head::Col(Col::Type) => ("TYP", false),
                Head::Rights => ("RECHTE", false),
            };
            let col = if active && matches!(h, Head::Col(c) if hover == Some(Hit::Column(*c))) {
                t.text
            } else {
                dim(t.muted)
            };
            if right {
                ink.text_right(&lf, *r, s, col)
            } else {
                ink.text(&lf, *r, s, col);
            }
        }
    }
    if let Some(cb) = pb.crumb_bar {
        ink.fill(cb, 0.0, t.panel2);
        ink.hline(cb.x, cb.bottom() - 1.0, cb.w, t.line);
        match (&pl.edit, &pl.search) {
            (Some(f), _) => bar_field(ink, cb, bw::PATH, f, true),
            (None, Some(f)) => bar_field(ink, cb, bw::SEARCH, f, false),
            _ => crumbs(ink, &pl.crumbs, &lay.pane_crumbs[i], false, false, active, hover),
        }
        if active {
            ink.fill(R::new(pb.r.x, pb.r.y, pb.r.w, 3.0), 0.0, t.accent);
            if let Some(l) = lay.active_label {
                ink.text(&ink.m.label(10.0), l, &bw::ACTIVE.to_uppercase(), t.accent);
            }
        }
    }
    if let Some(s) = pb.status {
        ink.fill(s, 0.0, t.bg);
        ink.hline(s.x, s.y, s.w, t.line);
        let f = ink.font(Family::Ui, 12.0, Weight::Regular);
        ink.text(&f, R::new(s.x + 14.0, s.y, s.w - 28.0, s.h), &pl.status, dim(t.muted));
    }
}

/// The items on screen; `shape`: whether the pane is one of two, and the slider's step.
fn items(ink: &mut Ink, pl: &PaneLook, grid: &Grid, shape: (bool, usize), hover: Option<Hit>, active: bool) {
    let t = ink.t;
    let it = &pl.items;
    if it.items.is_empty() {
        let f = ink.font(Family::Ui, 14.0, Weight::Regular);
        ink.text_mid(&f, R::new(grid.view.x, grid.view.y + 24.0, grid.view.w, 24.0), &it.empty, t.muted);
        return;
    }
    for (n, (item, extra)) in it.items.iter().zip(&pl.extra).enumerate() {
        let i = it.first + n;
        let r = grid.cell(i, it.scroll);
        if !r.meets(&grid.view) {
            continue;
        }
        let rename = it.rename.as_ref().filter(|(k, _)| *k == i).map(|(_, f)| f);
        let hv = active && hover == Some(Hit::Item(i));
        let s = Item { mode: it.mode, paned: shape.0, step: shape.1, rights: pl.rights, hover: hv, active };
        one(ink, &s, item, extra, r, grid.view, rename);
    }
    // Kompakt scrolls sideways: a thin bar at the bottom while not every column fits (the boards draw none).
    if grid.flow == crate::files_layout_body::Flow::Columns
        && let Some(r) = grid.thumb(it.total, it.scroll)
    {
        ink.fill(r, 2.0, t.line_strong);
    }
}

/// How an item is drawn: its view, its pane's kind and step, the rights column, the pointer over it, its pane
/// active.
struct Item {
    mode: Mode,
    paned: bool,
    step: usize,
    rights: bool,
    hover: bool,
    active: bool,
}

/// Item `item` in its cell `r` (clipped to `clip`).
fn one(ink: &mut Ink, s: &Item, item: &ItemLook, x: &ItemExtra, r: R, clip: R, rename: Option<&FieldLook>) {
    let t = ink.t;
    let (mode, hover, active) = (s.mode, s.hover, s.active);
    let fade = if item.cut || x.copying {
        0.55
    } else if active {
        1.0
    } else {
        0.86
    };
    let radius = if mode == Mode::Details || mode == Mode::Tiles { 8.0 } else { 12.0 };
    if item.selected || item.target {
        ink.fill(r, radius, alpha(t.accent_soft, fade));
        ink.border(r, radius, alpha(t.accent, fade));
    } else if hover {
        ink.fill(r, radius, t.panel);
    } else if item.focus && active {
        ink.border(r, radius, t.line_strong);
    }
    if x.copying {
        dashed(ink, r, t.accent);
    }
    let strong = item.selected;
    let name_col = alpha(if x.hidden { t.muted } else { t.text }, fade);
    let muted = alpha(t.muted, fade);
    let folder = item.icon == Ico::Folder;
    match mode {
        Mode::Details => {
            let cols = crate::files_bits_layout_panes::columns(r, s.paned, s.rights);
            let f = ink.font(Family::Ui, 13.0, if strong { Weight::SemiBold } else { Weight::Regular });
            let mono = ink.font(Family::Mono, 12.0, Weight::Regular);
            for (h, c) in cols {
                match h {
                    Head::Col(Col::Name) => name(ink, c, &f, item, x, rename, name_col),
                    Head::Col(Col::Date) => {
                        ink.text_right(&f_regular(ink), c, item.date.split(' ').next().unwrap_or(""), muted)
                    }
                    Head::Col(Col::Size) => {
                        ink.text_right(&f_regular(ink), c, if folder { &x.inside } else { &item.size }, muted)
                    }
                    Head::Col(Col::Type) => {}
                    Head::Rights => {
                        ink.text(&mono, c, &x.rights, muted);
                    }
                }
            }
        }
        Mode::Tiles => {
            ink.icon(
                Shape::Ico(item.icon),
                r.x + 10.0,
                r.y + (r.h - 18.0) / 2.0,
                18.0,
                1.8,
                alpha(colour(t, item.icon), fade),
            );
            let f = ink.font(Family::Ui, 13.0, if strong { Weight::SemiBold } else { Weight::Regular });
            name(ink, R::new(r.x + 10.0 + 18.0 + 10.0, r.y, r.w - 48.0, r.h), &f, item, x, rename, name_col);
        }
        Mode::Icons => {
            let (_, _, icon) = icon_cell(s.paned, s.step);
            let k = crate::files_bits_layout_panes::factor(s.step);
            let small = s.paned;
            let top = r.y + 10.0;
            let thumb = (!small).then(|| R::new(r.x + (r.w - 104.0 * k) / 2.0, top, 104.0 * k, 78.0 * k));
            let art_h = thumb.map_or(icon, |t| t.h);
            if top + art_h > clip.y {
                // Wave 63: a JPEG's thumbnail in the frame (or the pane's icon square), else the icon as before.
                let square = R::new(r.x + (r.w - icon) / 2.0, top, icon, icon);
                match (thumb, item.icon) {
                    (Some(tr), Ico::Image) if ink.has(item.thumb) => {
                        ink.fill(tr, 8.0, alpha(t.panel, fade));
                        ink.picture(item.thumb, R::new(tr.x + 3.0, tr.y + 3.0, tr.w - 6.0, tr.h - 6.0));
                        ink.border(tr, 8.0, alpha(t.line, fade));
                    }
                    (None, _) if ink.picture(item.thumb, square) => {}
                    (Some(tr), Ico::Image) => {
                        ink.fill(tr, 8.0, alpha(t.panel, fade));
                        ink.border(tr, 8.0, alpha(t.line, fade));
                        ink.icon(
                            Shape::Ico(Ico::Image),
                            tr.x + (tr.w - 34.0 * k) / 2.0,
                            tr.y + (tr.h - 34.0 * k) / 2.0,
                            34.0 * k,
                            1.6,
                            muted,
                        );
                    }
                    (Some(tr), _) => big_icon(
                        ink,
                        item.icon,
                        R::new(r.x + (r.w - icon) / 2.0, tr.y + (tr.h - icon) / 2.0, icon, icon),
                        fade,
                    ),
                    (None, _) => big_icon(ink, item.icon, R::new(r.x + (r.w - icon) / 2.0, top, icon, icon), fade),
                }
            }
            // Main's `.item` (padding 10 8, gap 8, 13 px) and Geteilt's `.ic` (padding 10 6, gap 6, 12 px).
            let (gap, pad, px) = if small { (6.0, 6.0, 12.0) } else { (8.0, 8.0, 13.0) };
            let f = ink.font(Family::Ui, px, if strong { Weight::SemiBold } else { Weight::Regular });
            // Georg 28.11.: the name in up to two lines as Dolphin wraps it, the rest cut with an ellipsis; a rename
            // edits it in one line at the first's place.
            let line = crate::files_bits_layout_panes::NAME_LINE;
            let n = crate::files_bits_layout_panes::NAME_LINES as f32;
            let band = R::new(r.x + pad, top + art_h + gap, r.w - 2.0 * pad, line * n);
            match rename {
                Some(fl) => edit(ink, R::new(band.x, band.y, band.w, line), &f, fl),
                None => {
                    let lines = crate::files_bits_layout_panes::name_lines(|s| ink.width(&f, s), &item.name, band.w);
                    for (i, l) in lines.iter().enumerate() {
                        let lr = R::new(band.x, band.y + i as f32 * line, band.w, line);
                        if x.hidden {
                            let at = R::new(lr.x + (lr.w - ink.width(&f, l).min(lr.w)) / 2.0, lr.y, lr.w, lr.h);
                            oblique(ink, &f, at, l, name_col);
                        } else {
                            ink.text_mid(&f, lr, l, name_col);
                        }
                    }
                }
            }
            if x.copying {
                let sf = ink.font(Family::Ui, 11.0, Weight::Regular);
                ink.text_mid(&sf, R::new(band.x, band.bottom(), band.w, 16.0), bw::COPYING, t.accent);
            }
        }
    }
}

fn f_regular(ink: &Ink) -> crate::text::Font {
    ink.font(Family::Ui, 13.0, Weight::Regular)
}

/// The name, the rename field over it, or a hidden file's name slanted.
fn name(
    ink: &mut Ink,
    r: R,
    f: &crate::text::Font,
    item: &ItemLook,
    x: &ItemExtra,
    rename: Option<&FieldLook>,
    col: Rgba,
) {
    match rename {
        Some(fl) => edit(ink, r, f, fl),
        None if x.hidden => oblique(ink, f, r, &item.name, col),
        None => {
            ink.text(f, r, &item.name, col);
        }
    }
}

/// The rename field (panel2, accent border, as the address as text).
fn edit(ink: &mut Ink, r: R, f: &crate::text::Font, fl: &FieldLook) {
    let t = ink.t;
    let b = R::new(r.x - 6.0, r.y + (r.h - 26.0).max(0.0) / 2.0, r.w + 12.0, 26.0_f32.min(r.h.max(22.0)));
    ink.fill(b, 6.0, t.panel2);
    ink.border(b, 6.0, t.accent);
    ink.field(f, R::new(r.x, b.y, r.w, b.h), fl, t.text);
}

/// The board's colours of the items' icons: folders in the accent, a file muted, a video the accent too.
fn colour(t: &crate::theme::Theme, i: Ico) -> Rgba {
    match i {
        Ico::Folder | Ico::Video => t.accent,
        Ico::File | Ico::Doc | Ico::Program => t.muted,
        i => icons::colour(t, i),
    }
}

/// A large icon: a folder filled accent-soft with its 1 px accent outline (Main.dc.html's 76), else its shape.
fn big_icon(ink: &mut Ink, i: Ico, r: R, fade: f32) {
    let t = ink.t;
    if i == Ico::Folder {
        let b = ink.b(r);
        let u = b.w / 24.0;
        let p = |x: f32, y: f32| (b.x + x * u, b.y + y * u);
        let fill = alpha(t.accent_soft, fade);
        ink.c.poly(&[p(3.0, 7.0), p(21.0, 7.0), p(21.0, 18.0), p(20.0, 19.0), p(4.0, 19.0), p(3.0, 18.0)], fill);
        ink.c.poly(&[p(3.0, 6.0), p(4.0, 5.0), p(9.0, 5.0), p(11.0, 7.0), p(3.0, 7.0)], fill);
        ink.icon(Shape::Ico(Ico::Folder), r.x, r.y, r.w, 1.0, alpha(t.accent, fade));
    } else {
        ink.icon(Shape::Ico(i), r.x, r.y, r.w, 1.2, alpha(colour(t, i), fade));
    }
}

/// A 1 px dashed frame (Geteilt.dc.html's file being copied in): dashes of 4 on the straight edges.
fn dashed(ink: &mut Ink, r: R, col: Rgba) {
    let mut x = r.x + 12.0;
    while x + 4.0 < r.right() - 12.0 {
        ink.hline(x, r.y, 4.0, col);
        ink.hline(x, r.bottom() - 1.0, 4.0, col);
        x += 8.0;
    }
    let mut y = r.y + 12.0;
    while y + 4.0 < r.bottom() - 12.0 {
        ink.vline(r.x, y, 4.0, col);
        ink.vline(r.right() - 1.0, y, 4.0, col);
        y += 8.0;
    }
}

/// The information panel (Main.dc.html).
pub fn info(ink: &mut Ink, info: &InfoLook, b: &InfoBox, hover: Option<Hit>) {
    let t = ink.t;
    ink.fill(b.r, 0.0, t.bg);
    ink.vline(b.r.x, b.r.y, b.r.h, t.line);
    let lf = ink.m.label(11.0);
    ink.text(&lf, b.label, &bw::INFO.to_uppercase(), t.muted);
    let p = b.preview;
    ink.fill(p, 12.0, t.panel);
    ink.border(p, 12.0, t.line);
    // Wave 63: a JPEG's thumbnail in the preview; another picture keeps its icon in the frame.
    let shown = info.picture && ink.picture(info.thumb, R::new(p.x + 6.0, p.y + 6.0, p.w - 12.0, p.h - 12.0));
    if info.picture && !shown {
        ink.icon(Shape::Ico(Ico::Image), p.x + (p.w - 48.0) / 2.0, p.y + (p.h - 48.0) / 2.0, 48.0, 1.6, t.muted);
    } else if !info.picture {
        big_icon(ink, info.icon, R::new(p.x + (p.w - 96.0) / 2.0, p.y + (p.h - 96.0) / 2.0, 96.0, 96.0), 1.0);
    }
    let tf = ink.font(Family::Display, 17.0, Weight::SemiBold);
    ink.text(&tf, b.title, &info.title, t.text);
    let f = ink.font(Family::Ui, 13.0, Weight::Regular);
    let mono = ink.font(Family::Mono, 12.0, Weight::Regular);
    for (row, (kr, vr)) in info.rows.iter().zip(&b.rows) {
        ink.text(&f, *kr, &row.label, t.muted);
        ink.text(if row.mono { &mono } else { &f }, *vr, &row.value, t.text);
    }
    if let Some(o) = b.open_with {
        if hover == Some(Hit::Bits(BitsHit::OpenWith)) {
            ink.fill(o, 10.0, t.panel);
        }
        ink.border(o, 10.0, t.line);
        let bf = ink.font(Family::Ui, 13.0, Weight::Medium);
        ink.text_mid(&bf, o, bw::OPEN_WITH, t.text);
    }
    let nf = ink.font(Family::Ui, 12.0, Weight::Regular);
    let lines = crate::chrome_draw::wrap(&nf, &info.note, (b.note.w * ink.k) as i32);
    for (n, l) in lines.iter().enumerate() {
        ink.text(&nf, R::new(b.note.x, b.note.y + n as f32 * 20.0, b.note.w, 20.0), l, t.muted);
    }
}
