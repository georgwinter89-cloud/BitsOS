//! Where the continuous events are drawn in the chrome: the still look's places that leave room for motion
//! (`Part`). The geometry is the design's (Main.dc.html, board px), the same for every set; the set draws there, and
//! where it does not (no set plays, it has no program for the part's event, or its `parts` leave the part out), the
//! part shows design v2's still picture: the dot, ring and dash at rest, as Bewegung aus showed them (A-4). The map's
//! still sweep is the disc's own (`fx::plan::disc`), the ring's core the sprite's (`ring::draw`).

use super::Part;
use super::app::part;
use crate::chrome_render::buehne::Buehne;
use crate::fx::FxElement;
use crate::header::px_rect;
use crate::layout::Rect;
use crate::state::App;
use crate::theme::alpha;

/// How much a breathing dot grows at most (`.breathe`'s 1.12).
const BREATHE_MOST: f32 = 1.12;

/// A dot of radius `r` (plus `stroke`) around (`cx`, `cy`) on the pixel grid: the set's part, `u_rect` its still box
/// and the area room for its breath; else the dot at rest, `still` the accent's alpha.
fn dot(app: &mut App, p: Part, key: &'static str, (cx, cy): (f32, f32), r: f32, stroke: f32, still: f32) -> Option<FxElement> {
    let (cx, cy) = (cx.round(), cy.round());
    let reach = (r * BREATHE_MOST + stroke).ceil() as i32 + 2;
    let area = Rect { x: cx as i32 - reach, y: cy as i32 - reach, w: 2 * reach, h: 2 * reach };
    if let Some(e) = part(app, p, area, [cx - r, cy - r, 2.0 * r, 2.0 * r]) {
        return Some(e);
    }
    let color = alpha(app.theme.accent, still);
    Some(crate::fx::plan::dot(app, (key, 0), (cx, cy), r, stroke, color))
}

/// The mark's core in the header (absicht: `.breathe`); the header image leaves it out.
pub fn mark(app: &mut App, b: &Buehne, dy: f32) -> Option<FxElement> {
    let k = app.theme.board as f32;
    let m = px_rect(b.mark, app.theme.scale);
    dot(app, Part::Mark, "mark", (m.x as f32 + 13.0 * k, m.y as f32 + m.h as f32 / 2.0 + dy), 3.6 * k, 0.0, 0.95)
}

/// Claude's small ring in the Feld pill (absicht: `.breathe`).
pub fn feld(app: &mut App, r: Rect) -> Option<FxElement> {
    let k = app.theme.board as f32;
    let b = px_rect(r, app.theme.scale);
    dot(app, Part::Feld, "feld-ring", (b.x as f32 + 35.0 * k, b.y as f32 + b.h as f32 / 2.0), 9.0 * k, 2.4 * k, 0.95)
}

/// The dot before the headline (absicht: `.pulse`).
pub fn headline(app: &mut App, r: Rect) -> Option<FxElement> {
    let k = app.theme.board as f32;
    let b = px_rect(r, app.theme.scale);
    let (dx, dy, dr) = crate::chrome_draw::buehne::HEADLINE_DOT;
    dot(app, Part::Headline, "headline-dot", (b.x as f32 + dx * k, b.y as f32 + dy * k), dr * k, 0.0, 1.0)
}

/// Claude's ring at `rect` (logical, `dy` px down), its sprite `size` logical px across: the area is the ring's rect,
/// `u_rect` the sprite's square (the design's 48 px box) in its middle; else its dash at rest.
pub fn ring(app: &mut App, p: Part, rect: Rect, size: f32, dy: f32) -> Option<FxElement> {
    let b = px_rect(Rect { y: rect.y + dy.round() as i32, ..rect }, app.theme.scale);
    let s = size * app.theme.scale as f32;
    let (cx, cy) = (b.x as f32 + b.w as f32 / 2.0, b.y as f32 + b.h as f32 / 2.0);
    if let Some(e) = part(app, p, b, [cx - s / 2.0, cy - s / 2.0, s, s]) {
        return Some(e);
    }
    let key = if p == Part::RingSide { "ring-side" } else { "ring-top" };
    Some(crate::fx::plan::ring(app, (key, 0), b, s))
}

/// The map's disc in the right column (absicht: the radar's sweep over the still disc, which has the sweep at rest
/// where the set does not draw it).
pub fn map(app: &mut App, map: Rect) -> Option<FxElement> {
    let r = crate::fx::plan::disc_rect(app, map);
    part(app, Part::Map, Rect { x: r[0], y: r[1], w: r[2], h: r[3] }, r.map(|v| v as f32))
}
