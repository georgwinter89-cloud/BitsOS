//! Wave 70 (TB): the TV item's look, the same in the classic top bar and the Bühne's header (both draw it with
//! `item` into their bar image), and the image over everything that shows either its open list of free times or
//! the grey item's tooltip (the state the box last confirmed). Sizes are board px (`Theme::bl`, `bfont`).

use crate::canvas::{Box2, Canvas};
use crate::chrome::logical_width;
use crate::chrome_draw::Px;
use crate::layout::Rect;
use crate::text::{Family, Font, Weight};
use crate::theme::{Theme, alpha};
use crate::tv::{self, Shown};

fn label_font(t: &Theme) -> Font {
    t.bfont(Family::Ui, 13.0, Weight::Medium)
}

/// The item's width for `label` (logical): padding, the icon and its gap, the label.
pub fn item_w(t: &Theme, label: &str) -> i32 {
    t.bl(12.0 + 20.0 + 8.0 + 14.0) + logical_width(&label_font(t), label, t.scale)
}

/// The item at `r` (logical) into a bar image `c` whose pixels `p` maps.
pub fn item(c: &mut Canvas, p: &Px, t: &Theme, r: Rect, s: &Shown, hover: bool, open: bool) {
    let kk = t.board as f32;
    let b = p.b(r);
    c.rrect(b, b.h / 4.0, if open { t.accent_soft } else { t.panel2 });
    c.rrect_line(
        b,
        b.h / 4.0,
        kk,
        if open {
            t.accent
        } else if hover {
            t.line_strong
        } else {
            t.line
        },
    );
    let (ink, under) = (if s.grey { t.muted } else { t.text }, if open { t.accent_soft } else { t.panel2 });
    let side = 20.0 * kk;
    let icon = Box2 { x: b.x + 12.0 * kk, y: b.y + (b.h - side) / 2.0, w: side, h: side };
    screen(c, icon, s.crossed, ink, under);
    let pr = p.r(r);
    let x = pr.x + (40.0 * kk) as i32;
    c.text_fit(&label_font(t), Rect { x, w: pr.x + pr.w - (14.0 * kk) as i32 - x, ..pr }, &s.label, ink);
}

/// A TV: the screen, its foot; crossed out while blocked (a line with a gap in the background's colour).
fn screen(c: &mut Canvas, b: Box2, crossed: bool, ink: crate::theme::Rgba, under: crate::theme::Rgba) {
    let p = |fx: f32, fy: f32| (b.x + fx * b.w, b.y + fy * b.h);
    let th = (b.w / 12.0).max(1.2);
    let (x0, y0) = p(0.08, 0.16);
    c.rrect_line(Box2 { x: x0, y: y0, w: 0.84 * b.w, h: 0.56 * b.h }, b.w * 0.08, th, ink);
    c.line(p(0.5, 0.72), p(0.5, 0.86), th, ink);
    c.line(p(0.3, 0.88), p(0.7, 0.88), th, ink);
    if crossed {
        c.line(p(0.1, 0.06), p(0.9, 0.94), th * 3.0, under);
        c.line(p(0.1, 0.06), p(0.9, 0.94), th, ink);
    }
}

/// What lies over everything for the item: its open list, or its tooltip.
#[derive(Clone, Debug, PartialEq)]
pub enum OverLook {
    /// The list's lines (logical) and the one under the pointer.
    List {
        rows: Vec<Rect>,
        hover: Option<usize>,
        theme: u64,
    },
    Tip {
        rect: Rect,
        text: String,
        theme: u64,
    },
}

impl OverLook {
    /// The image's place (logical).
    pub fn area(&self, t: &Theme) -> Rect {
        match self {
            OverLook::List { rows, .. } => {
                let (first, last) =
                    (rows.first().copied().unwrap_or_default(), rows.last().copied().unwrap_or_default());
                let m = t.bl(8.0);
                Rect { x: first.x - m, y: first.y - m, w: first.w + 2 * m, h: last.y + last.h - first.y + 2 * m }
            }
            OverLook::Tip { rect, .. } => *rect,
        }
    }
}

const TIP_W: f32 = 360.0;
const TIP_LINE: f32 = 20.0;
const TIP_PAD: f32 = 10.0;

fn tip_font(t: &Theme) -> Font {
    t.bfont(Family::Ui, 13.0, Weight::Regular)
}

fn tip_lines(t: &Theme, text: &str) -> Vec<String> {
    let max = ((TIP_W - 2.0 * 14.0) as f64 * t.board) as i32;
    crate::chrome_draw::wrap(&tip_font(t), text, max)
}

/// The tooltip's place under the item (logical), inside the output `w`.
pub fn tip_rect(item: Rect, text: &str, w: i32, t: &Theme) -> Rect {
    let tw = t.bl(TIP_W);
    let h = tip_lines(t, text).len() as i32 * t.bl(TIP_LINE) + 2 * t.bl(TIP_PAD);
    Rect { x: item.x.min(w - tw - t.bl(8.0)).max(0), y: item.y + item.h + t.bl(10.0), w: tw, h }
}

pub fn over(l: &OverLook, t: &Theme) -> Canvas {
    let area = l.area(t);
    let p = Px::new(area, t.scale);
    let (w, h) = p.size();
    let kk = t.board as f32;
    let mut c = Canvas::new(w, h);
    let all = Box2 { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
    c.rrect(all, 12.0 * kk, t.panel);
    c.rrect_line(all, 12.0 * kk, kk, alpha(t.accent, 0.5));
    match l {
        OverLook::List { rows, hover, .. } => {
            let f = label_font(t);
            for (i, r) in rows.iter().enumerate() {
                if *hover == Some(i) {
                    c.rrect(p.b(*r), 10.0 * kk, t.panel2);
                }
                let pr = p.r(*r);
                let x = pr.x + (14.0 * kk) as i32;
                c.text_fit(&f, Rect { x, w: pr.w - (28.0 * kk) as i32, ..pr }, &tv::free_label(tv::FREE[i]), t.text);
            }
        }
        OverLook::Tip { text, .. } => {
            let f = tip_font(t);
            let lh = (TIP_LINE * kk) as i32;
            for (i, line) in tip_lines(t, text).iter().enumerate() {
                let y = (TIP_PAD * kk) as i32 + i as i32 * lh;
                c.text_fit(&f, Rect { x: (14.0 * kk) as i32, y, w: w - (28.0 * kk) as i32, h: lh }, line, t.text);
            }
        }
    }
    c
}
