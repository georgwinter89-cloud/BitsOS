//! Wave 60: one item of a folder in the file view's three views: a details row (Ordner.dc.html: 36 high, radius
//! 8, icon 20, the date and size in mono 12, the selected row accent-soft with a 1 px accent ring), a tile (Main's
//! tile look: icon 40, name 600, type and size under it) and a large icon (Kopieren.dc.html: 150 high, icon 72,
//! the name centred under it). A cut item is drawn faded, as Explorer does; the rename field replaces the name.
//! Wave 63: a JPEG's thumbnail takes the icon's square in the tiles and the large icons.

use crate::files_draw::Ink;
use crate::files_icons::{self as icons, Shape};
use crate::files_layout::R;
use crate::files_layout_body::COL_W;
use crate::files_look::{FieldLook, ItemLook, Items, Mode};
use crate::text::{Family, Weight};
use crate::theme::alpha;

pub fn item(ink: &mut Ink, it: &Items, item: &ItemLook, r: R, clip: R, hover: bool, rename: Option<&FieldLook>) {
    let t = ink.t;
    let fade = if item.cut { 0.5 } else { 1.0 };
    let radius = if it.mode == Mode::Details { 8.0 } else { 14.0 };
    if item.selected || item.target {
        ink.fill(r, radius, t.accent_soft);
        ink.border(r, radius, t.accent);
    } else if hover {
        ink.fill(r, radius, t.panel);
    } else if item.focus {
        ink.border(r, radius, t.line_strong);
    }
    let icon_col = alpha(icons::colour(t, item.icon), fade);
    let (text, muted) = (alpha(t.text, fade), alpha(t.muted, fade));
    match it.mode {
        Mode::Details => {
            let fixed: f32 = COL_W.iter().sum();
            let name_w = (r.w - 28.0 - fixed).max(0.0);
            let x = r.x + 14.0;
            ink.icon(Shape::Ico(item.icon), x, r.y + (r.h - 20.0) / 2.0, 20.0, 1.7, icon_col);
            let nx = x + 20.0 + 12.0;
            let name = R::new(nx, r.y, (x + name_w - nx - 8.0).max(0.0), r.h);
            let body = ink.font(Family::Ui, 14.0, Weight::Regular);
            field_or_name(ink, name, &body, &item.name, rename, text);
            let mono = ink.font(Family::Mono, 12.0, Weight::Regular);
            let mut cx = x + name_w;
            ink.text(&mono, R::new(cx, r.y, COL_W[0] - 8.0, r.h), &item.date, muted);
            cx += COL_W[0];
            ink.text(&body, R::new(cx, r.y, COL_W[1] - 8.0, r.h), &item.kind, muted);
            cx += COL_W[1];
            ink.text_right(&mono, R::new(cx, r.y, COL_W[2], r.h), &item.size, muted);
        }
        Mode::Tiles => {
            if !ink.picture(item.thumb, R::new(r.x + 14.0, r.y + (r.h - 40.0) / 2.0, 40.0, 40.0)) {
                ink.icon(Shape::Ico(item.icon), r.x + 14.0, r.y + (r.h - 40.0) / 2.0, 40.0, 1.5, icon_col);
            }
            let tx = r.x + 14.0 + 40.0 + 14.0;
            let tw = r.right() - 14.0 - tx;
            let name = ink.font(Family::Ui, 14.0, Weight::SemiBold);
            field_or_name(ink, R::new(tx, r.y + r.h / 2.0 - 20.0, tw, 20.0), &name, &item.name, rename, text);
            let small = ink.font(Family::Ui, 12.0, Weight::Regular);
            let sub = if item.size.is_empty() { item.kind.clone() } else { format!("{} · {}", item.kind, item.size) };
            ink.text(&small, R::new(tx, r.y + r.h / 2.0, tw, 18.0), &sub, muted);
        }
        Mode::Icons => {
            // The icon 72 and the name 20 high, 10 apart, centred in the cell.
            let top = r.y + (r.h - 72.0 - 10.0 - 20.0) / 2.0;
            // Wave 63: a JPEG's thumbnail in the icon's square (Explorer's large icons show the picture).
            if top + 72.0 > clip.y && !ink.picture(item.thumb, R::new(r.x + (r.w - 72.0) / 2.0, top, 72.0, 72.0)) {
                ink.icon(Shape::Ico(item.icon), r.x + (r.w - 72.0) / 2.0, top, 72.0, 1.2, icon_col);
            }
            let body = ink.font(Family::Ui, 14.0, Weight::Regular);
            let band = R::new(r.x + 8.0, top + 72.0 + 10.0, r.w - 16.0, 20.0);
            match rename {
                Some(f) => edit(ink, band, &body, f),
                None => ink.text_mid(&body, band, &item.name, text),
            }
        }
    }
}

fn field_or_name(ink: &mut Ink, r: R, f: &crate::text::Font, name: &str, rename: Option<&FieldLook>, col: crate::theme::Rgba) {
    match rename {
        Some(fl) => edit(ink, r, f, fl),
        None => {
            ink.text(f, r, name, col);
        }
    }
}

/// The rename field over the name: panel2 with an accent border, as the address line's edit mode.
fn edit(ink: &mut Ink, r: R, f: &crate::text::Font, fl: &FieldLook) {
    let t = ink.t;
    let box_ = R::new(r.x - 6.0, r.y + (r.h - 28.0).max(0.0) / 2.0, r.w + 12.0, 28.0_f32.min(r.h.max(24.0)));
    ink.fill(box_, 6.0, t.panel2);
    ink.border(box_, 6.0, t.accent);
    ink.field(f, R::new(r.x, box_.y, r.w, box_.h), fl, t.text);
}
