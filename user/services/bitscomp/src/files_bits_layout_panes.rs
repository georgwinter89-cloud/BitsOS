//! Wave 61: the BitsOS look's panes (design px): a pane alone fills the body (Main.dc.html's icons with padding
//! 18/20, Baum.dc.html's details with its 34 px head 8 in from the edge); in the split view (Geteilt.dc.html) each
//! has its crumb bar (44), its content and its status line (34). The views' cells: Symbole 132 wide (108 in a
//! pane) at the slider's middle step, Kompakt (the shared mode Tiles) rows of 34 filling columns top to bottom and
//! scrolled sideways (Georg 28.11.), Details rows of 34
//! with the columns Name, Geändert, Größe and, alone, Rechte.

use crate::files_layout::R;
use crate::files_layout_body::{Flow, Grid};
use crate::files_look::{Col, Mode};

pub const CRUMB_BAR_H: f32 = 44.0;
pub const PANE_STATUS_H: f32 = 34.0;
pub const ROW_H: f32 = 34.0;
/// Baum.dc.html's details: `1fr 140px 120px 150px`, gap 12, padding 0 12; Geteilt.dc.html's: `1fr 130px 110px`.
pub const COLS_ALONE: [f32; 3] = [140.0, 120.0, 150.0];
pub const COLS_PANE: [f32; 2] = [130.0, 110.0];
pub const COL_GAP: f32 = 12.0;

/// The slider's steps as factors of the draft's icon size (step 3: the boards' 132 px items); the other four are
/// not drawn (the report asks Georg).
pub const STEPS: [f32; 5] = [0.5, 0.75, 1.0, 1.25, 1.5];

pub fn factor(step: usize) -> f32 {
    STEPS[step.clamp(1, STEPS.len()) - 1]
}

/// What a pane's content is laid out for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub mode: Mode,
    /// One of two panes (the split view's smaller cells, its crumb bar and status line).
    pub paned: bool,
    pub step: usize,
}

/// One column of the details' head: a sortable column of the engine's order, or the rights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Head {
    Col(Col),
    Rights,
}

/// A pane's parts.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneBox {
    pub r: R,
    pub crumb_bar: Option<R>,
    /// Where the items scroll (the details below their head).
    pub content: R,
    pub head: Option<(R, Vec<(Head, R)>)>,
    pub grid: Grid,
    pub status: Option<R>,
}

/// A line of an icon's name, and how many lines a name may take (Georg 28.11.: two, as Dolphin wraps them; the
/// boards draw one line of 20).
pub const NAME_LINE: f32 = 18.0;
pub const NAME_LINES: usize = 2;

/// The icon view's item: its size and the icon's (Main: 132 wide, folder 76, picture 104x78; a pane: 108, 60),
/// the name under the picture in two lines.
pub fn icon_cell(paned: bool, step: usize) -> (f32, f32, f32) {
    let k = factor(step);
    let name = NAME_LINE * NAME_LINES as f32;
    if paned {
        let icon = 60.0 * k;
        (48.0 + icon, 10.0 + icon + 6.0 + name + 10.0, icon)
    } else {
        let thumb_h = 78.0 * k;
        (28.0 + 104.0 * k, 10.0 + thumb_h + 8.0 + name + 10.0, 76.0 * k)
    }
}

/// A name under an icon in at most `NAME_LINES` lines of `max` design px (`width` measures a text), as Dolphin
/// wraps it: each line as long as fits, broken after the last space, `-`, `_` or `.` in it, a word too long for a
/// line by its characters; the last line keeps the rest (the drawing cuts it with an ellipsis).
pub fn name_lines(width: impl Fn(&str) -> f32, name: &str, max: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest: Vec<char> = name.chars().collect();
    while lines.len() + 1 < NAME_LINES && width(&rest.iter().collect::<String>()) > max {
        // The longest start that fits (one character at least, so a narrow cell still moves on).
        let mut n = 1;
        while n < rest.len() && width(&rest[..n + 1].iter().collect::<String>()) <= max {
            n += 1;
        }
        let cut = rest[..n].iter().rposition(|c| matches!(c, ' ' | '-' | '_' | '.')).map_or(n, |i| i + 1);
        let line: String = rest[..cut].iter().collect();
        lines.push(line.trim_end().to_string());
        rest.drain(..cut);
        while rest.first() == Some(&' ') {
            rest.remove(0);
        }
    }
    lines.push(rest.into_iter().collect());
    lines
}

/// The width of Kompakt's cells (not drawn on any board: Dolphin's compact view at the details' row height).
pub const COMPACT_W: f32 = 240.0;

/// The grid of `s` in the content `c`.
pub fn grid(s: Shape, c: R) -> (Grid, Option<R>) {
    let cols = |avail: f32, w: f32, gap: f32| (((avail + gap) / (w + gap)).floor() as usize).max(1);
    match s.mode {
        Mode::Details => {
            let head =
                if s.paned { R::new(c.x, c.y, c.w, 30.0) } else { R::new(c.x + 8.0, c.y + 8.0, c.w - 16.0, ROW_H) };
            let top = head.bottom();
            let g = Grid {
                view: R::new(c.x, top, c.w, c.bottom() - top),
                top,
                cols: 1,
                cell_w: (c.w - 16.0).max(0.0),
                cell_h: ROW_H,
                gap_x: 0.0,
                gap_y: 2.0,
                pad_x: 8.0,
                pad_bottom: 8.0,
                flow: Flow::Rows,
            };
            (g, Some(head))
        }
        Mode::Icons => {
            let (w, h, _) = icon_cell(s.paned, s.step);
            let (pad_x, pad_y, gap) = if s.paned { (14.0, 14.0, 4.0) } else { (20.0, 18.0, 6.0) };
            let n = cols((c.w - 2.0 * pad_x).max(0.0), w, gap);
            (
                Grid {
                    view: c,
                    top: c.y + pad_y,
                    cols: n,
                    cell_w: w,
                    cell_h: h,
                    gap_x: gap,
                    gap_y: gap,
                    pad_x,
                    pad_bottom: pad_y,
                    flow: Flow::Rows,
                },
                None,
            )
        }
        // Georg 28.11.: Kompakt fills its columns top to bottom and scrolls sideways, as Dolphin's compact view.
        Mode::Tiles => {
            let (pad_x, pad_y) = if s.paned { (14.0, 14.0) } else { (20.0, 18.0) };
            (
                Grid {
                    view: c,
                    top: c.y + pad_y,
                    cols: 1,
                    cell_w: COMPACT_W * factor(s.step),
                    cell_h: ROW_H,
                    gap_x: COL_GAP,
                    gap_y: 2.0,
                    pad_x,
                    pad_bottom: pad_y,
                    flow: Flow::Columns,
                },
                None,
            )
        }
    }
}

/// The details' columns in a row `r` (its padding 12 and gaps 12 as the boards' grid): Name, then the fixed ones.
pub fn columns(r: R, paned: bool, rights: bool) -> Vec<(Head, R)> {
    let fixed: Vec<(Head, f32)> = if paned || !rights {
        let w = if paned { COLS_PANE } else { [COLS_ALONE[0], COLS_ALONE[1]] };
        vec![(Head::Col(Col::Date), w[0]), (Head::Col(Col::Size), w[1])]
    } else {
        vec![
            (Head::Col(Col::Date), COLS_ALONE[0]),
            (Head::Col(Col::Size), COLS_ALONE[1]),
            (Head::Rights, COLS_ALONE[2]),
        ]
    };
    let sum: f32 = fixed.iter().map(|(_, w)| w + COL_GAP).sum();
    let name_w = (r.w - 24.0 - sum).max(0.0);
    let mut x = r.x + 12.0;
    let mut out = vec![(Head::Col(Col::Name), R::new(x, r.y, name_w, r.h))];
    x += name_w + COL_GAP;
    for (h, w) in fixed {
        out.push((h, R::new(x, r.y, w, r.h)));
        x += w + COL_GAP;
    }
    out
}

/// Pane `r`'s parts.
pub fn pane(r: R, s: Shape, rights: bool) -> PaneBox {
    let (crumb_bar, status) = if s.paned {
        (Some(R::new(r.x, r.y, r.w, CRUMB_BAR_H)), Some(R::new(r.x, r.bottom() - PANE_STATUS_H, r.w, PANE_STATUS_H)))
    } else {
        (None, None)
    };
    let top = crumb_bar.map_or(r.y, |c| c.bottom());
    let bottom = status.map_or(r.bottom(), |s| s.y);
    let content = R::new(r.x, top, r.w, bottom - top);
    let (grid, head) = grid(s, content);
    let head = head.map(|h| (h, columns(h, s.paned, rights)));
    PaneBox { r, crumb_bar, content, head, grid, status }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boards' cells: Main's icon 132 wide (thumb 78 + name), a pane's 108; the boards' one name line of 20
    /// is two of 18 now (Georg 28.11.), so the cells are 16 higher than the boards' 126 and 106; Baum's columns
    /// 140, 120, 150 after the name; Geteilt's 130, 110.
    #[test]
    fn the_cells_and_columns_of_the_boards() {
        assert_eq!(icon_cell(false, 3), (132.0, 126.0 - 20.0 + 36.0, 76.0));
        assert_eq!(icon_cell(true, 3), (108.0, 106.0 - 20.0 + 36.0, 60.0));
        let alone = columns(R::new(0.0, 0.0, 1000.0, 34.0), false, true);
        let w: Vec<f32> = alone.iter().map(|(_, r)| r.w).collect();
        assert_eq!(&w[1..], &[140.0, 120.0, 150.0]);
        assert_eq!(alone[3].0, Head::Rights);
        assert_eq!(alone.last().unwrap().1.right(), 1000.0 - 12.0, "padding 12 at the right");
        let paned = columns(R::new(0.0, 0.0, 600.0, 30.0), true, true);
        assert_eq!(paned.iter().map(|(_, r)| r.w).skip(1).collect::<Vec<_>>(), [130.0, 110.0], "no rights in a pane");
    }

    /// Names wrap as Dolphin's do (Georg 28.11.): one line when it fits; at the last space, `-`, `_` or `.` that
    /// fits; a word without any by its characters; the second line keeps the whole rest
    #[test]
    fn names_wrap_onto_two_lines() {
        let w = |s: &str| s.chars().count() as f32 * 10.0;
        assert_eq!(name_lines(w, "Hafen.jpg", 100.0), ["Hafen.jpg"]);
        assert_eq!(name_lines(w, "Urlaub am Meer 2026.jpg", 100.0), ["Urlaub am", "Meer 2026.jpg"]);
        assert_eq!(name_lines(w, "Sonnenuntergang_Ostsee.png", 100.0), ["Sonnenunte", "rgang_Ostsee.png"], "no break in the part that fits");
        assert_eq!(name_lines(w, "abc_Sonnenuntergang.png", 100.0), ["abc_", "Sonnenuntergang.png"], "after the underscore");
        assert_eq!(name_lines(w, "Bericht-2026-final-wirklich.pdf", 100.0), ["Bericht-", "2026-final-wirklich.pdf"]);
        assert_eq!(name_lines(w, "abcdefghijklmnopqrstuvwxyz", 100.0), ["abcdefghij", "klmnopqrstuvwxyz"], "a word too long by its characters");
        assert_eq!(name_lines(w, "xy", 5.0), ["x", "y"], "a cell narrower than one character still moves on");
    }
}
