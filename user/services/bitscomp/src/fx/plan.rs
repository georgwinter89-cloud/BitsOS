//! WY-19: which still effects a frame shows, in the element order of `render::build_elements` (topmost first), and
//! where the animation set's plays go in it. All sizes are the design's board px (Main.dc.html) on the physical grid,
//! as the cached images draw them.

use super::{FxElement, Key, Kind};
use crate::animset::Part;
use crate::chrome_render::buehne::Buehne;
use crate::header::px_rect;
use crate::layout::{Place, Placement, Rect};
use crate::state::App;
use crate::theme::{Rgba, Shadow, alpha};
use crate::win::Window;

/// CSS `backdrop-filter: blur(16px) saturate(1.25)` of `.glass`.
const GLASS_BLUR: f32 = 16.0;
const GLASS_SATURATE: f32 = 1.25;

fn arr(r: Rect) -> [i32; 4] {
    [r.x, r.y, r.w, r.h]
}

/// The straight colour of an opaque premultiplied one.
pub fn rgb(c: Rgba) -> [f32; 3] {
    let a = c[3].max(1e-6);
    [c[0] / a, c[1] / a, c[2] / a]
}

/// The box shadow layer of a panel `b` (px, radius `r`): (dy, blur, spread) in px.
fn shadow(app: &mut App, key: Key, b: Rect, r: f32, (dy, blur, spread): (f32, f32, f32), color: Rgba, out: &mut Vec<FxElement>) {
    let sigma = (blur / 2.0).max(0.5);
    let reach = (spread + 3.0 * sigma).ceil() as i32 + 1;
    if reach <= 0 {
        return;
    }
    let dy_px = dy.round() as i32;
    let rect = [b.x - reach, b.y + dy_px - reach, b.w + 2 * reach, b.h + 2 * reach];
    let bx = [reach as f32 - spread, reach as f32 - spread, b.w as f32 + 2.0 * spread, b.h as f32 + 2.0 * spread];
    let hole = [reach as f32, (reach - dy_px) as f32, b.w as f32, b.h as f32];
    let radius = (r + spread).max(0.0);
    out.push(app.fx.element(key, rect, Kind::Shadow { bx, radius, sigma, color, hole, hole_radius: r }));
}

/// The two layers of a shadow token, with the soft accent glow if `glow`.
fn shadows(app: &mut App, name: &'static str, id: u64, b: Rect, r: f32, s: &Shadow, glow: bool, out: &mut Vec<FxElement>) {
    let t = app.theme.clone();
    let k = t.board as f32;
    for (i, l) in s.0.iter().enumerate() {
        let key = (name, id * 8 + i as u64);
        shadow(app, key, b, r, (l.dy * k, l.blur * k, l.spread * k), l.color, out);
    }
    if glow {
        // `hud::glow_soft`'s strength: the design's 22 % at theme.glow's default.
        let a = t.glow[3] / if t.dark { 0.18 } else { 0.14 } * 0.22;
        shadow(app, (name, id * 8 + 2), b, r, (0.0, 40.0 * k, 0.0), alpha(t.accent, a.min(0.5)), out);
    }
}

/// A glass panel at `rect` (logical): the blur under its image, its shadows under that.
pub fn panel(app: &mut App, name: &'static str, rect: Rect, radius: f32, s: &Shadow, glow: bool, out: &mut Vec<FxElement>) {
    panel_of(app, (name, 0), rect, radius, s, glow, out);
}

/// `panel` for one of several panels of the same name (wave 60: each file view window's menus and copy window):
/// `key.1` tells them apart (panel `n` uses the effect ids 16n to 16n + 10).
pub fn panel_of(app: &mut App, (name, n): Key, rect: Rect, radius: f32, s: &Shadow, glow: bool, out: &mut Vec<FxElement>) {
    glass_of(app, (name, n), rect, radius, out);
    let b = px_rect(rect, app.theme.scale);
    shadows(app, name, n * 2 + 1, b, radius, s, glow, out);
}

/// The glass of `panel_of` alone, for a panel the boards draw without a shadow (the file view's note card).
pub fn glass_of(app: &mut App, (name, n): Key, rect: Rect, radius: f32, out: &mut Vec<FxElement>) {
    let t = app.theme.clone();
    let b = px_rect(rect, t.scale);
    let sigma = GLASS_BLUR * t.board as f32;
    out.push(app.fx.element((name, n * 16), arr(b), Kind::Glass { radius, sigma, saturate: GLASS_SATURATE }));
}

/// The stage under the tiles (`wallpaper::elements`).
pub fn stage(app: &mut App, b: &Buehne) -> Vec<FxElement> {
    let mut out = Vec::new();
    let t = app.theme.clone();
    panel(app, "stage", b.stage, t.radius_card as f32 * t.board as f32, &t.shadow_lifted, true, &mut out);
    out
}

/// The right column's two frames.
pub fn column(app: &mut App, map: Rect, next: Rect) -> Vec<FxElement> {
    let mut out = Vec::new();
    let t = app.theme.clone();
    let r = t.radius_card as f32 * t.board as f32;
    panel(app, "map", map, r, &t.shadow_raised, false, &mut out);
    panel(app, "next", next, r, &t.shadow_raised, false, &mut out);
    out
}

/// CL-3b: the conversation's panel in the column.
pub fn chat(app: &mut App, r: Rect) -> Vec<FxElement> {
    let mut out = Vec::new();
    let t = app.theme.clone();
    panel(app, "chat", r, t.radius_card as f32 * t.board as f32, &t.shadow_raised, false, &mut out);
    out
}

/// The time strip.
pub fn strip(app: &mut App, r: Rect) -> Vec<FxElement> {
    let mut out = Vec::new();
    let t = app.theme.clone();
    panel(app, "strip", r, t.radius_card as f32 * t.board as f32, &t.shadow_raised, false, &mut out);
    out
}

/// The Feld pill.
pub fn feld(app: &mut App, r: Rect) -> Vec<FxElement> {
    let mut out = Vec::new();
    let t = app.theme.clone();
    let h = px_rect(r, t.scale).h as f32 / 2.0;
    panel(app, "feld", r, h, &t.shadow_lifted, true, &mut out);
    out
}

/// A classic bar: glass with square corners (a revealed one over live windows too).
pub fn bar(app: &mut App, name: &'static str, r: Rect) -> Option<FxElement> {
    let t = app.theme.clone();
    let kind = Kind::Glass { radius: 0.0, sigma: GLASS_BLUR * t.board as f32, saturate: GLASS_SATURATE };
    Some(app.fx.element((name, 0), arr(px_rect(r, t.scale)), kind))
}

/// The soft shadow under a window's content (over the windows below it): lifted when focused or floating.
pub fn window(app: &mut App, p: &Placement<Window>) -> Vec<FxElement> {
    let mut out = Vec::new();
    if p.fullscreen {
        return out;
    }
    let t = app.theme.clone();
    let id = p.win.surface().map_or(0, |s| {
        use smithay::reexports::wayland_server::Resource;
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        s.id().hash(&mut h);
        h.finish() >> 4
    });
    let lifted = p.focused || matches!(p.place, Place::Floating { .. });
    let s = if lifted { t.shadow_lifted } else { t.shadow_raised };
    let b = px_rect(p.frame, t.scale);
    let r = t.radius as f32 * t.scale as f32;
    shadows(app, "window", id, b, r, &s, false, &mut out);
    out
}

/// The headline's text glow (Main.dc.html's `text-shadow`): the halo of the image pushed just before it.
pub fn halo(app: &mut App, name: &'static str, r: Rect) -> Option<FxElement> {
    let t = app.theme.clone();
    let sigma = 18.0 * t.board as f32;
    let b = px_rect(r, t.scale);
    let reach = (3.0 * sigma).ceil() as i32;
    let rect = [b.x - reach, b.y - reach, b.w + 2 * reach, b.h + 2 * reach];
    let gain = (t.glow[3] * 2.5).min(1.0);
    Some(app.fx.element((name, 0), rect, Kind::Halo { sigma, gain }))
}

/// The map's disc in the right column (Main.dc.html's "Übersicht": 232 px at 100, 66): output px.
pub fn disc_rect(app: &App, map: Rect) -> [i32; 4] {
    let k = app.theme.board as f32;
    let m = px_rect(map, app.theme.scale);
    let size = (232.0 * k).round() as i32;
    [m.x + (100.0 * k).round() as i32, m.y + (66.0 * k).round() as i32, size, size]
}

/// The map's still disc; its sweep at rest unless the set's ambient draws the part `map` over it.
pub fn disc(app: &mut App, map: Rect) -> Option<FxElement> {
    let t = app.theme.clone();
    let accent = rgb(t.accent);
    let ground = if t.dark { [0.0282, 0.0424, 0.0353, 0.6] } else { alpha(t.panel, 0.6) };
    let rect = disc_rect(app, map);
    let sweep = if crate::animset::app::drawer(app, Part::Map).is_some() { 0.0 } else { 1.0 };
    Some(app.fx.element(("radar", 0), rect, Kind::Disc { accent, ground, sweep }))
}

/// A dot around (`cx`, `cy`) at rest (`animset::parts`: where no set draws it).
pub fn dot(app: &mut App, key: Key, (cx, cy): (f32, f32), r: f32, stroke: f32, color: Rgba) -> FxElement {
    let reach = (r + stroke).ceil() as i32 + 2;
    let rect = [cx.round() as i32 - reach, cy.round() as i32 - reach, 2 * reach, 2 * reach];
    app.fx.element(key, rect, Kind::Dot { r, stroke, color, glow: 0.0 })
}

/// Claude's ring at rest (`animset::parts::ring`: where no set draws it): its dash at its start, with its stroke
/// glow, over the sprite of the outer ring and the core; `b` its place (output px), `size` the 48 px box (px).
pub fn ring(app: &mut App, key: Key, b: crate::layout::Rect, size: f32) -> FxElement {
    let t = app.theme.clone();
    let ring = app.desk.ring;
    let k = size / 48.0;
    let (on, off, _) = crate::ring::spec(ring);
    let color = if ring == crate::desk::Ring::Waiting { t.warm } else { t.claude };
    let glow = 2.5 * k * (t.glow[3] / 0.18).min(2.0);
    let kind = Kind::Ring { r: 17.0 * k, width: 3.0 * k, on: on * k, off: off * k, color, glow };
    app.fx.element(key, arr(b), kind)
}

/// The ground's layers under every bar and window, over the wallpaper (Georg, 5.11.): the scanlines, and the set's
/// ambient (part `ground`; absicht's beam). Not under a fullscreen window nor while the boot scene is up.
pub fn ground(app: &mut App, full_screen: bool) -> Vec<FxElement> {
    let mut out = Vec::new();
    let t = app.theme.clone();
    if full_screen || app.boot_shown() {
        return out;
    }
    let (w, h) = crate::chrome_render::wallpaper::output_px(app);
    let k = t.board as f32;
    if t.dark && t.scanlines {
        let p = (3.0 * k).round().max(2.0);
        let color = alpha(t.text, 0.028 * p / 3.0);
        out.push(app.fx.element(("scan", 0), [0, 0, w, h], Kind::Scan { period: p, color }));
    }
    out.extend(crate::animset::app::part(app, Part::Ground, Rect { x: 0, y: 0, w, h }, [0.0, 0.0, w as f32, h as f32]));
    out
}
