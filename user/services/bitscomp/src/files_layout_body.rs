//! Wave 60: the file view's content area in its views (design px): "Dieser PC" with the pinned folders and the
//! drives (Main.dc.html), the details list (Ordner.dc.html), the tiles (Main's tile look for files) and the large
//! icons (Kopieren.dc.html), and plain lines. A folder's items stand in a grid (one column for the details) that
//! scrolls; only the items on screen are in the look, so `Grid` also tells the process which ones those are.

use crate::files_layout::R;
use crate::files_look::{Col, Content, Hit, Items, Look, Mode};

/// The narrowest cells of the grids: the draft's at its window width (1334 px of content): six tiles of 201 px
/// (Main.dc.html's folders), seven large icons of 175 (Kopieren.dc.html), three drives of 415.
const TILE_MIN: f32 = 201.0;
const ICON_MIN: f32 = 175.0;
const DRIVE_MIN: f32 = 415.0;

/// The details list's columns after the name (Ordner.dc.html: `1fr 190px 170px 110px`).
pub const COL_W: [f32; 3] = [190.0, 170.0, 110.0];

/// How the items follow each other: row by row, scrolled up and down (every view of the Windows look, the
/// BitsOS look's Symbole and Details), or column by column, top to bottom, scrolled sideways (the BitsOS look's
/// Kompakt as Dolphin's compact view, Georg 28.11.).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Rows,
    Columns,
}

/// Items in rows of `cols` cells (or, flowing in columns, as many to a column as fit), scrolled by `scroll` along
/// the flow (down for rows, to the right for columns).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// Where the items scroll (clipped to it).
    pub view: R,
    /// The first row's top before scrolling.
    pub top: f32,
    pub cols: usize,
    pub cell_w: f32,
    pub cell_h: f32,
    pub gap_x: f32,
    pub gap_y: f32,
    pub pad_x: f32,
    /// Space under the last row.
    pub pad_bottom: f32,
    pub flow: Flow,
}

impl Grid {
    /// The grid of `mode` in the content area `main` (`total` items).
    pub fn of(mode: Mode, main: R) -> Grid {
        let fit = |pad: f32, min: f32, gap: f32, most: usize| columns((main.w - 2.0 * pad).max(0.0), min, gap, most);
        match mode {
            Mode::Details => {
                let head = main.y + 12.0 + 34.0 + 4.0;
                Grid { view: R::new(main.x, head, main.w, main.bottom() - head), top: head + 2.0, cols: 1, cell_w: (main.w - 40.0).max(0.0), cell_h: 36.0, gap_x: 0.0, gap_y: 2.0, pad_x: 20.0, pad_bottom: 12.0, flow: Flow::Rows }
            }
            // Main.dc.html's tiles: 6 columns at the board's width (202 px each), 12 apart.
            Mode::Tiles => {
                let (cols, w) = fit(32.0, TILE_MIN, 12.0, usize::MAX);
                Grid { view: main, top: main.y + 24.0, cols, cell_w: w, cell_h: 96.0, gap_x: 12.0, gap_y: 12.0, pad_x: 32.0, pad_bottom: 24.0, flow: Flow::Rows }
            }
            // Kopieren.dc.html: 7 columns at the board's width (176 px each), 8 apart.
            Mode::Icons => {
                let (cols, w) = fit(28.0, ICON_MIN, 8.0, usize::MAX);
                Grid { view: main, top: main.y + 20.0, cols, cell_w: w, cell_h: 150.0, gap_x: 8.0, gap_y: 8.0, pad_x: 28.0, pad_bottom: 20.0, flow: Flow::Rows }
            }
        }
    }

    /// The items one line along the flow holds: a row's cells, or a column's (as many as fit between the top and
    /// the bottom padding, one at least).
    pub fn per_line(&self) -> usize {
        match self.flow {
            Flow::Rows => self.cols.max(1),
            Flow::Columns => (((self.view.bottom() - self.pad_bottom - self.top + self.gap_y) / (self.cell_h + self.gap_y)).floor() as usize).max(1),
        }
    }

    /// One line's step along the flow: a row's height, a column's width.
    fn line_step(&self) -> f32 {
        match self.flow {
            Flow::Rows => self.cell_h + self.gap_y,
            Flow::Columns => self.cell_w + self.gap_x,
        }
    }

    /// Where the first line starts along the flow, unscrolled, and where the view ends.
    fn span(&self) -> (f32, f32, f32) {
        match self.flow {
            Flow::Rows => (self.top, self.view.y, self.view.bottom()),
            Flow::Columns => (self.view.x + self.pad_x, self.view.x, self.view.right()),
        }
    }

    /// Item `i`'s cell at scroll `scroll`.
    pub fn cell(&self, i: usize, scroll: f32) -> R {
        let n = self.per_line();
        let (line, at) = (i / n, i % n);
        match self.flow {
            Flow::Rows => {
                let x = self.view.x + self.pad_x + at as f32 * (self.cell_w + self.gap_x);
                R::new(x, self.top + line as f32 * (self.cell_h + self.gap_y) - scroll, self.cell_w, self.cell_h)
            }
            Flow::Columns => {
                let x = self.view.x + self.pad_x + line as f32 * (self.cell_w + self.gap_x) - scroll;
                R::new(x, self.top + at as f32 * (self.cell_h + self.gap_y), self.cell_w, self.cell_h)
            }
        }
    }

    /// The length of `total` items along the flow, from the first line's start to past the last (the padding after
    /// it: the bottom padding of rows, the side padding of columns).
    pub fn extent(&self, total: usize) -> f32 {
        let lines = total.div_ceil(self.per_line());
        let (gap, after) = match self.flow {
            Flow::Rows => (self.gap_y, self.pad_bottom),
            Flow::Columns => (self.gap_x, self.pad_x),
        };
        (lines as f32 * self.line_step() - gap).max(0.0) + after
    }

    pub fn max_scroll(&self, total: usize) -> f32 {
        let (start, _, end) = self.span();
        (start + self.extent(total) - end).max(0.0)
    }

    /// The items at least partly on screen at `scroll`: (first, count).
    pub fn visible(&self, total: usize, scroll: f32) -> (usize, usize) {
        let (start, from, to) = self.span();
        let step = self.line_step();
        let first_line = ((from - start + scroll) / step).floor().max(0.0) as usize;
        let last_line = ((to - start + scroll) / step).floor().max(0.0) as usize;
        let n = self.per_line();
        let first = (first_line * n).min(total);
        (first, ((last_line + 1) * n).min(total) - first)
    }

    /// The scroll that shows item `i` whole, starting from `scroll`.
    pub fn reveal(&self, i: usize, scroll: f32, total: usize) -> f32 {
        let c = self.cell(i, scroll);
        let (start, from, to) = self.span();
        let (lo, hi) = match self.flow {
            Flow::Rows => (c.y, c.bottom()),
            Flow::Columns => (c.x, c.right()),
        };
        // Back: the line where the first line stands unscrolled (its padding before it kept).
        let s = if lo < from {
            scroll - (start - lo)
        } else if hi > to {
            scroll + (hi - to)
        } else {
            scroll
        };
        s.clamp(0.0, self.max_scroll(total))
    }

    /// The steps of the arrow keys: (Pfeil runter, Pfeil rechts) in items.
    pub fn steps(&self) -> (isize, isize) {
        let n = self.per_line() as isize;
        match self.flow {
            Flow::Rows => (n, 1),
            Flow::Columns => (1, n),
        }
    }

    /// The items a page key moves: the whole lines on screen, a line's items each.
    pub fn page(&self) -> isize {
        let (_, from, to) = self.span();
        let lines = (((to - from) / self.line_step()).floor() as isize).max(1);
        lines * self.per_line() as isize
    }

    /// What one step of the wheel scrolls: a row, or a third of a column sideways (a notch of three steps is a
    /// column, as Dolphin's compact view takes the wheel sideways).
    pub fn wheel_step(&self) -> f32 {
        match self.flow {
            Flow::Rows => self.line_step(),
            Flow::Columns => self.line_step() / 3.0,
        }
    }

    /// The scroll bar's thumb while not everything fits: 4 wide at the view's right edge for rows, at its bottom
    /// for columns, at least 24 long.
    pub fn thumb(&self, total: usize, scroll: f32) -> Option<R> {
        let max = self.max_scroll(total);
        if max <= 0.0 {
            return None;
        }
        let v = self.view;
        let at = (scroll / max).clamp(0.0, 1.0);
        Some(match self.flow {
            Flow::Rows => {
                let h = (v.h * v.h / (v.h + max)).max(24.0);
                R::new(v.right() - 7.0, v.y + (v.h - h) * at, 4.0, h)
            }
            Flow::Columns => {
                let w = (v.w * v.w / (v.w + max)).max(24.0);
                R::new(v.x + (v.w - w) * at, v.bottom() - 7.0, w, 4.0)
            }
        })
    }
}

pub enum Body {
    Pc { labels: Vec<R>, folders: Vec<R>, drives: Vec<R>, notes: Vec<R> },
    Items { main: R, grid: Grid, head: Option<(R, [R; 4])>, cells: Vec<(usize, R)> },
    Lines { main: R, title: R, lines: Vec<R> },
}

/// Grid columns that fit `min` wide cells, at most `most`.
fn columns(avail: f32, min: f32, gap: f32, most: usize) -> (usize, f32) {
    let cols = (((avail + gap) / (min + gap)).floor() as usize).clamp(1, most);
    (cols, ((avail - gap * (cols - 1) as f32) / cols as f32).max(0.0))
}

pub fn body(look: &Look, main: R) -> Body {
    match &look.content {
        Content::Pc { folders, drives, notes } => pc(main, folders.len(), drives.len(), notes.len()),
        Content::Items(it) => items(it, main),
        Content::Lines { lines, .. } => {
            let title = R::new(main.x + 32.0, main.y + 24.0, main.w - 64.0, 28.0);
            let lines = (0..lines.len()).map(|i| R::new(title.x, title.bottom() + 14.0 + i as f32 * 24.0, title.w, 20.0)).collect();
            Body::Lines { main, title, lines }
        }
    }
}

/// "Dieser PC": padding 24/32, sections 14 apart; folder tiles 96 high in up to six columns, drive tiles 100 high
/// (18 + name 20 + 8 + bar 8 + 8 + caption 20 + 18) in up to three; the notes 6 below them. An empty section is
/// left out ("Start" has no drives).
fn pc(main: R, folders: usize, drives: usize, notes: usize) -> Body {
    let (x0, avail) = (main.x + 32.0, main.w - 64.0);
    let mut y = main.y + 24.0;
    let mut labels = Vec::new();
    let mut section = |n: usize, min: f32, most: usize, h: f32, y: &mut f32| {
        if n == 0 {
            return Vec::new();
        }
        if !labels.is_empty() {
            *y += 14.0 + 14.0;
        }
        labels.push(R::new(x0, *y, avail, 14.0));
        *y += 14.0 + 14.0;
        let (cols, w) = columns(avail, min, 12.0, most);
        let out: Vec<R> = (0..n).map(|i| R::new(x0 + (i % cols) as f32 * (w + 12.0), *y + (i / cols) as f32 * (h + 12.0), w, h)).collect();
        *y += n.div_ceil(cols) as f32 * (h + 12.0) - 12.0;
        out
    };
    let folders = section(folders, TILE_MIN, 6, 96.0, &mut y);
    let drives = section(drives, DRIVE_MIN, 3, 100.0, &mut y);
    let notes = (0..notes).map(|i| R::new(x0, y + 14.0 + 6.0 + i as f32 * 22.0, avail.min(900.0), 20.0)).collect();
    Body::Pc { labels, folders, drives, notes }
}

fn items(it: &Items, main: R) -> Body {
    let grid = Grid::of(it.mode, main);
    let head = (it.mode == Mode::Details).then(|| {
        let row = R::new(main.x + 20.0, main.y + 12.0, main.w - 40.0, 34.0);
        let fixed: f32 = COL_W.iter().sum();
        let name_w = (row.w - 28.0 - fixed).max(0.0);
        let mut x = row.x + 14.0;
        let cols = std::array::from_fn(|i| {
            let w = if i == 0 { name_w } else { COL_W[i - 1] };
            let r = R::new(x, row.y, w, row.h);
            x += w;
            r
        });
        (row, cols)
    });
    let cells = (0..it.items.len()).map(|n| (it.first + n, grid.cell(it.first + n, it.scroll))).collect();
    Body::Items { main, grid, head, cells }
}

impl Body {
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        match self {
            Body::Pc { folders, drives, .. } => {
                if let Some(i) = folders.iter().position(|r| r.contains(x, y)) {
                    return Some(Hit::Pinned(i));
                }
                drives.iter().position(|r| r.contains(x, y)).map(Hit::Drive).or(Some(Hit::Empty))
            }
            Body::Items { main, grid, head, cells } => {
                if !main.contains(x, y) {
                    return None;
                }
                if let Some((_, cols)) = head
                    && let Some(i) = cols.iter().position(|r| r.contains(x, y))
                {
                    return Some(Hit::Column(Col::ALL[i]));
                }
                if !grid.view.contains(x, y) {
                    return Some(Hit::Empty);
                }
                Some(cells.iter().find(|(_, r)| r.contains(x, y)).map_or(Hit::Empty, |(i, _)| Hit::Item(*i)))
            }
            Body::Lines { main, .. } => main.contains(x, y).then_some(Hit::Empty),
        }
    }

    /// The items whose cells meet the frame `f` (the selection frame drawn on the empty area).
    pub fn framed(&self, f: &R) -> Vec<usize> {
        match self {
            Body::Items { cells, grid, .. } => cells.iter().filter(|(_, r)| r.within(&grid.view).meets(f)).map(|(i, _)| *i).collect(),
            _ => Vec::new(),
        }
    }

    pub fn cell_of(&self, item: usize) -> Option<R> {
        match self {
            Body::Items { cells, .. } => cells.iter().find(|(i, _)| *i == item).map(|(_, r)| *r),
            _ => None,
        }
    }
}
