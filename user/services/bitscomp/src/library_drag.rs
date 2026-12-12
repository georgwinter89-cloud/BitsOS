//! A library tile dragged onto the favourites bar pins it at the drop place (Georg 27.11.). A left press on a tile
//! starts the program on its release while the pointer stayed within `theme.drag_threshold` (as a header's press,
//! `grab.rs`); further it becomes a drag that shows where the tile will land. Dropped on the bar it is pinned there
//! (`library_view::pin_at`), anywhere else nothing happens; Esc drops the drag. The pad pins by X and "Anheften".

use crate::address::Where;
use crate::chrome::{Chrome, FAV_GAP};
use crate::layout::Rect;
use crate::library_view as view;
use crate::state::App;

/// A left press on a tile, until its release.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    pub id: String,
    /// Where the press was (logical px).
    pub from: (f64, f64),
    /// The pointer went past the threshold: a drag, no start any more.
    pub moving: bool,
}

/// Where a tile dropped at `x` lands among the bar's items: before the first one whose middle lies right of `x`.
pub fn drop_index(items: &[Rect], x: f64) -> usize {
    items.iter().take_while(|r| r.x as f64 + r.w as f64 / 2.0 < x).count()
}

/// The bar's place under (x, y) as (index into the favourites, the marker's x), or None off the bar (or without one).
pub fn drop_at(c: &Chrome, x: f64, y: f64) -> Option<(usize, i32)> {
    let bar = c.favs.filter(|b| b.contains(x, y))?;
    let i = drop_index(&c.fav_items, x);
    // Between two items the marker sits in their gap, before the first and after the last half a gap off them; on an
    // empty bar where the first item would begin.
    let mark = match (i.checked_sub(1).and_then(|k| c.fav_items.get(k)), c.fav_items.get(i)) {
        (Some(l), Some(r)) => (l.x + l.w + r.x) / 2,
        (Some(l), None) => l.x + l.w + FAV_GAP / 2,
        (None, Some(r)) => r.x - FAV_GAP / 2,
        (None, None) => c.work.x.max(bar.x) + 16,
    };
    Some((i, mark))
}

/// The marker's width in logical px, centred on its x.
pub const MARK_W: i32 = 3;

impl App {
    /// A left press on tile `id`: the drag waits for the pointer to move or the button to come up.
    pub(crate) fn library_drag_press(&mut self, id: String) {
        self.lib.drag = Some(Drag { id, from: (self.pointer.x, self.pointer.y), moving: false });
    }

    /// Pointer motion while the overlay is open: past the threshold the press becomes a drag; a drag redraws.
    pub(crate) fn library_drag_motion(&mut self) {
        let (p, threshold) = (self.pointer, self.theme.drag_threshold);
        let Some(d) = self.lib.drag.as_mut() else { return };
        if !d.moving && (p.x - d.from.0).hypot(p.y - d.from.1) >= threshold {
            d.moving = true;
            eprintln!("bitscomp: library: dragging {}", d.id);
        }
        if d.moving {
            self.needs_frame = true;
        }
    }

    /// The left button came up: a click starts the tile, a drag pins it where it was dropped on the bar.
    pub(crate) fn library_drop(&mut self) {
        let Some(d) = self.lib.drag.take() else { return };
        if !d.moving {
            return self.library_start(&d.id, Where::Tab);
        }
        self.needs_frame = true;
        let Some((at, _)) = drop_at(&self.chrome(), self.pointer.x, self.pointer.y) else {
            eprintln!("bitscomp: library: drag of {} dropped off the favourites bar: nothing changes", d.id);
            return;
        };
        let list = view::pin_at(&self.library, &self.desk.favourites, &d.id, at);
        if list == self.desk.favourites {
            eprintln!("bitscomp: library: {} dropped at place {at} of the favourites: they stay as they are", d.id);
            return;
        }
        self.library_set_favourites(&d.id, false, list);
    }

    /// Esc (or the overlay closing) drops a drag without pinning.
    pub(crate) fn library_drag_cancel(&mut self, why: &str) {
        if let Some(d) = self.lib.drag.take() {
            eprintln!("bitscomp: library: drag of {} dropped ({why})", d.id);
            self.needs_frame = true;
        }
    }

    /// The drag to draw: the tile's id, the pointer, and the bar's marker x when it is over the bar.
    pub(crate) fn library_drag_shown(&self) -> Option<(String, (f64, f64), Option<i32>)> {
        let d = self.lib.drag.as_ref().filter(|d| d.moving)?;
        let at = (self.pointer.x, self.pointer.y);
        Some((d.id.clone(), at, drop_at(&self.chrome(), at.0, at.1).map(|(_, x)| x)))
    }
}

#[cfg(test)]
#[path = "library_drag_tests.rs"]
mod tests;
