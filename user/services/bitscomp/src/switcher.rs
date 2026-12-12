//! Alt+Tab in a Windows room (answer 4 of 25.11.): the switch itself is the same as in a BitsOS room
//! (`switch_window`, the focus moves at once); a Windows room also shows its windows as a strip in Windows' style
//! while Alt is held: an icon and the title per window in Alt+Tab's order, the one switched to ringed in the accent,
//! its whole title above. The first Alt+Tab opens it, letting go of Alt ends it. A BitsOS room keeps its direct
//! switch without a strip (plan/spec/bitscomp.md). Geometry here (logical px, the board's sizes through `Theme::bl`),
//! drawing in `switcher_draw`.

use crate::layout::Rect;
use crate::room::RoomKind;
use crate::state::App;
use crate::theme::Theme;

pub const EMPTY: &str = "Keine Fenster in diesem Raum";
/// A window without a title or program name.
pub const UNNAMED: &str = "Fenster";

#[derive(Default)]
pub struct Switcher {
    pub open: bool,
    pub images: crate::switcher_draw::Images,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Geo {
    pub panel: Rect,
    /// The whole title of the window switched to.
    pub head: Rect,
    /// The cells shown: (index in the list, its rect); with more windows than fit, the run around the focused one.
    pub cells: Vec<(usize, Rect)>,
}

/// The strip for `n` windows of which `at` is focused, centred on `full`.
pub fn geo(full: Rect, n: usize, at: Option<usize>, t: &Theme) -> Geo {
    let b = |v: f32| t.bl(v);
    let (cell_w, cell_h, gap, pad, head_h) = (b(168.0), b(152.0), b(12.0), b(24.0), b(32.0));
    let fit = ((full.w - 2 * b(48.0) - 2 * pad + gap) / (cell_w + gap)).max(1) as usize;
    let shown = n.min(fit);
    let first = at.map_or(0, |a| a.saturating_sub(shown / 2).min(n - shown));
    let inner_w = if shown == 0 { b(480.0) } else { shown as i32 * cell_w + (shown as i32 - 1) * gap };
    let h = pad + head_h + b(16.0) + if shown == 0 { 0 } else { cell_h + pad };
    let panel = Rect { x: full.x + (full.w - inner_w - 2 * pad) / 2, y: full.y + (full.h - h) / 2, w: inner_w + 2 * pad, h };
    let head = Rect { x: panel.x + pad, y: panel.y + pad, w: inner_w, h: head_h };
    let top = head.y + head_h + b(16.0);
    let cells = (0..shown).map(|k| (first + k, Rect { x: head.x + k as i32 * (cell_w + gap), y: top, w: cell_w, h: cell_h })).collect();
    Geo { panel, head, cells }
}

impl App {
    /// Alt+Tab was pressed: a Windows room shows its strip (until Alt is let go).
    pub fn switcher_alt_tab(&mut self) {
        if self.room() == RoomKind::Windows && !self.switcher.open {
            self.switcher.open = true;
            self.needs_frame = true;
        }
    }

    /// The strip ends (Alt let go, a key without Alt, another workspace shown).
    pub fn switcher_end(&mut self, why: &str) {
        if self.switcher.open {
            self.switcher.open = false;
            self.needs_frame = true;
            eprintln!("bitscomp: Alt+Tab strip closed ({why})");
        }
    }

    /// Whether the strip is drawn: open, and the shown room is a Windows room.
    pub fn switcher_shown(&self) -> bool {
        self.switcher.open && self.room() == RoomKind::Windows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_focused_window_is_always_among_the_cells_and_all_lie_in_the_panel() {
        let t = crate::theme::test_theme();
        let full = Rect { x: 0, y: 0, w: 1280, h: 720 };
        for n in [0, 1, 3, 40] {
            for at in (0..n).map(Some).chain([None]) {
                let g = geo(full, n, at, t);
                let inside = |r: Rect, o: Rect| r.x >= o.x && r.y >= o.y && r.x + r.w <= o.x + o.w && r.y + r.h <= o.y + o.h;
                assert!(inside(g.panel, full), "{n} {at:?}: {:?}", g.panel);
                assert!(g.cells.iter().all(|(_, r)| inside(*r, g.panel)), "{n} {at:?}");
                assert!(g.cells.len() <= n && (n == 0) == g.cells.is_empty(), "{n}: {} cells", g.cells.len());
                if let Some(a) = at {
                    assert!(g.cells.iter().any(|(i, _)| *i == a), "{n}: {a} is shown");
                }
                let idx: Vec<usize> = g.cells.iter().map(|(i, _)| *i).collect();
                assert!(idx.windows(2).all(|w| w[1] == w[0] + 1) && idx.iter().all(|i| *i < n), "a run in the list's order: {idx:?}");
            }
        }
        assert!(geo(full, 40, Some(0), t).cells.len() < 40, "more windows than fit: a run of them");
    }
}
