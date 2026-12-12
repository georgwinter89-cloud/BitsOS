//! Wave 60: where everything of the file view lies, after the approved draft (plan/spec/dateiansicht/project,
//! boards of 1920x1080 design px). One pure function of the look, its size and the drawing numbers: the process
//! hit-tests with it, the compositor draws with it, so both always agree. Everything is design px in the content's
//! own frame (the window's frame and its 44 px header are bitscomp's deco); `Geo` turns them into pixels.

use crate::files_layout_body::{Body, body};
use crate::files_layout_float::{Floats, floats};
use crate::files_look::{Hit, Look, Mode, Tool};
use crate::files_wire::Geo;
use crate::text::{Families, Family, Font, Typeface, Weight};

/// The command bar, the address row and the status line (Main.dc.html).
pub const BAR_H: f32 = 52.0;
pub const ROW_H: f32 = 56.0;
pub const STATUS_H: f32 = 34.0;
pub const NAV_W: f32 = 264.0;
pub const DETAILS_W: f32 = 320.0;
const TOOL_H: f32 = 36.0;
const TOOL_PAD: f32 = 12.0;
const GAP: f32 = 4.0;
const ROUND_W: f32 = 40.0;
pub(crate) const FIELD_H: f32 = 38.0;
const SEARCH_W: f32 = 340.0;
const NAV_ROW: f32 = 32.0;

/// A rectangle in design px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w: w.max(0.0), h: h.max(0.0) }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    /// Whether two rectangles share any area.
    pub fn meets(&self, o: &R) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    /// The part of `self` inside `o`.
    pub fn within(&self, o: &R) -> R {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        R::new(x, y, self.right().min(o.right()) - x, self.bottom().min(o.bottom()) - y)
    }
}

/// The view's fonts at the drawing numbers, and text widths in design px.
pub struct Metrics {
    pub geo: Geo,
    fams: Families,
}

impl Metrics {
    pub fn new(geo: &Geo) -> Metrics {
        let tf = |s: &str, d| Typeface::by_name(s).unwrap_or(d);
        let d = Families::default();
        Metrics { fams: Families { display: tf(&geo.display, d.display), ui: tf(&geo.ui, d.ui), mono: tf(&geo.mono, d.mono) }, geo: geo.clone() }
    }

    /// A font at board px `px` (theme.font.size applied), drawn at physical pixels.
    pub fn font(&self, f: Family, px: f32, w: Weight) -> Font {
        Font::of(self.fams.get(f), px * self.geo.text_k, w, self.geo.board)
    }

    /// The boards' `.lbl`: JetBrains Mono 500, uppercase, 0.08 em.
    pub fn label(&self, px: f32) -> Font {
        self.font(Family::Mono, px, Weight::Medium).spaced(0.08)
    }

    pub fn width(&self, f: &Font, s: &str) -> f32 {
        f.width(s) as f32 / self.geo.board as f32
    }

    /// Design px per logical px.
    pub fn per_logical(&self) -> f32 {
        (self.geo.scale / self.geo.board) as f32
    }

    pub fn tool_font(&self) -> Font {
        self.font(Family::Ui, 13.0, Weight::Medium)
    }

    pub fn crumb_font(&self) -> Font {
        self.font(Family::Ui, 14.0, Weight::Regular)
    }
}

/// The command bar's text of a tool (icon-only tools have none).
pub fn tool_text(t: Tool) -> Option<&'static str> {
    match t {
        Tool::New => Some("Neu"),
        Tool::Sort => Some("Sortieren"),
        Tool::View => Some("Ansicht"),
        Tool::Details => Some("Details"),
        _ => None,
    }
}

/// Whether a tool opens a list (the chevron after its text).
pub fn tool_drops(t: Tool) -> bool {
    matches!(t, Tool::New | Tool::Sort | Tool::View)
}

pub struct Layout {
    pub w: f32,
    pub bar: R,
    pub tools: Vec<(Tool, R)>,
    pub seps: Vec<R>,
    /// Zurück, Vor, Eine Ebene höher, Aktualisieren.
    pub rounds: [(Hit, R); 4],
    pub address: R,
    /// Each crumb shown with its index in the look's crumbs; `cut`: leading crumbs left out (drawn as "…").
    pub crumbs: Vec<(usize, R)>,
    pub cut: bool,
    pub search: R,
    pub nav: R,
    pub nav_rows: Vec<R>,
    pub nav_seps: Vec<R>,
    pub body: Body,
    pub details: Option<R>,
    pub status: R,
    pub status_modes: Vec<(Mode, R)>,
    pub floats: Floats,
}

/// The layout of `look` at its own size and drawing numbers.
pub fn layout(look: &Look, m: &Metrics) -> Layout {
    let (w, h) = design_size(look.size, m);
    let bar = R::new(0.0, 0.0, w, BAR_H);
    let (tools, seps) = tools(m, w);
    let rounds = [Hit::Back, Hit::Forward, Hit::Up, Hit::Refresh];
    let ry = BAR_H + (ROW_H - TOOL_H) / 2.0;
    let rounds = std::array::from_fn(|i| (rounds[i], R::new(TOOL_PAD + i as f32 * (ROUND_W + GAP), ry, ROUND_W, TOOL_H)));
    let fy = BAR_H + (ROW_H - FIELD_H) / 2.0;
    let search = R::new(w - TOOL_PAD - SEARCH_W, fy, SEARCH_W, FIELD_H);
    let ax = rounds[3].1.right() + GAP + 8.0;
    let address = R::new(ax, fy, search.x - GAP - 8.0 - ax, FIELD_H);
    let (crumbs, cut) = crumbs(look, m, address);
    let top = BAR_H + ROW_H;
    let status = R::new(0.0, h - STATUS_H, w, STATUS_H);
    let nav = R::new(0.0, top, NAV_W.min(w), (status.y - top).max(0.0));
    let (nav_rows, nav_seps) = nav_rows(look, nav);
    let main = main_rect(w, h, look.details.is_some());
    let details = look.details.as_ref().map(|_| R::new(main.right(), main.y, w - main.right(), main.h));
    let status_modes = status_modes(m, status);
    let body = body(look, main);
    let floats = floats(look, m, w, h);
    Layout { w, bar, tools, seps, rounds, address, crumbs, cut, search, nav, nav_rows, nav_seps, body, details, status, status_modes, floats }
}

/// The content area (design px `w` x `h`): right of the navigation pane, between the address row and the status
/// line, left of the Details pane when it is shown.
pub fn main_rect(w: f32, h: f32, details: bool) -> R {
    let top = BAR_H + ROW_H;
    let right = if details { DETAILS_W.min((w - NAV_W).max(0.0)) } else { 0.0 };
    R::new(NAV_W + 1.0, top + 1.0, w - NAV_W - 1.0 - right, h - STATUS_H - top - 1.0)
}

/// A look's size in design px.
pub fn design_size(size: (i32, i32), m: &Metrics) -> (f32, f32) {
    let k = m.per_logical();
    (size.0 as f32 * k, size.1 as f32 * k)
}

/// The command bar: Neu | the five icon tools | Sortieren, Ansicht ... Details at the right.
fn tools(m: &Metrics, w: f32) -> (Vec<(Tool, R)>, Vec<R>) {
    let f = m.tool_font();
    let y = (BAR_H - TOOL_H) / 2.0;
    let width = |t: Tool| {
        let icon = if t == Tool::New { 16.0 } else { 18.0 };
        let text = tool_text(t).map_or(0.0, |s| 8.0 + m.width(&f, s));
        let chev = if tool_drops(t) { 8.0 + 10.0 } else { 0.0 };
        2.0 * TOOL_PAD + icon + text + chev
    };
    let mut out = Vec::new();
    let mut seps = Vec::new();
    let mut x = TOOL_PAD;
    let mut put = |t: Tool, x: &mut f32| {
        let tw = width(t);
        out.push((t, R::new(*x, y, tw, TOOL_H)));
        *x += tw + GAP;
    };
    put(Tool::New, &mut x);
    let mut sep = |x: &mut f32| {
        seps.push(R::new(*x + 6.0, (BAR_H - 24.0) / 2.0, 1.0, 24.0));
        *x += 13.0 + GAP;
    };
    sep(&mut x);
    for t in [Tool::Cut, Tool::Copy, Tool::Paste, Tool::Rename, Tool::Delete] {
        put(t, &mut x);
    }
    sep(&mut x);
    put(Tool::Sort, &mut x);
    put(Tool::View, &mut x);
    let dw = width(Tool::Details);
    out.push((Tool::Details, R::new((w - TOOL_PAD - dw).max(x), y, dw, TOOL_H)));
    (out, seps)
}

/// The crumbs inside the address field: icon, then `› crumb` each and a last `›`. Leading crumbs that do not fit
/// are left out (an ellipsis stands for them), as Explorer does.
fn crumbs(look: &Look, m: &Metrics, field: R) -> (Vec<(usize, R)>, bool) {
    if look.address.edit.is_some() {
        return (Vec::new(), false);
    }
    let f = m.crumb_font();
    let sep = m.width(&f, "›") + 2.0 * 10.0;
    let start = field.x + 14.0 + if look.address.icon.is_some() { 16.0 } else { 0.0 };
    let room = field.right() - 14.0 - start - sep;
    let widths: Vec<f32> = look.address.crumbs.iter().map(|c| m.width(&f, c)).collect();
    let mut from = 0;
    let ell = m.width(&f, "…") + sep;
    let need = |from: usize| widths[from..].iter().map(|w| w + sep).sum::<f32>() + if from > 0 { ell } else { 0.0 };
    while from + 1 < widths.len() && need(from) > room {
        from += 1;
    }
    let mut x = start + if from > 0 { ell } else { 0.0 } + sep;
    let mut out = Vec::new();
    for (i, cw) in widths.iter().enumerate().skip(from) {
        let cw = cw.min((field.right() - 14.0 - sep - x).max(0.0));
        out.push((i, R::new(x, field.y + 4.0, cw, field.h - 8.0)));
        x += cw + sep;
    }
    (out, from > 0)
}

/// The navigation pane's rows (32 high, 2 apart) and its separators (1 px, 8 above and below).
fn nav_rows(look: &Look, nav: R) -> (Vec<R>, Vec<R>) {
    let mut y = nav.y + 14.0;
    let mut rows = Vec::new();
    let mut seps = Vec::new();
    for r in &look.nav {
        if r.sep {
            seps.push(R::new(nav.x + 10.0 + 6.0, y + 8.0, nav.w - 32.0, 1.0));
            y += 17.0 + 2.0;
        }
        rows.push(R::new(nav.x + 10.0, y, nav.w - 20.0, NAV_ROW));
        y += NAV_ROW + 2.0;
    }
    (rows, seps)
}

/// The status line's two switches at its right: "Details · Kacheln".
fn status_modes(m: &Metrics, s: R) -> Vec<(Mode, R)> {
    let f = m.label(10.0);
    let dot = m.width(&f, " · ");
    let (dw, kw) = (m.width(&f, "DETAILS"), m.width(&f, "KACHELN"));
    let x = s.right() - 18.0 - kw - dot - dw;
    vec![(Mode::Details, R::new(x, s.y, dw, s.h)), (Mode::Tiles, R::new(x + dw + dot, s.y, kw, s.h))]
}

impl Layout {
    /// What lies at (x, y): the floating panels first (the copy window, the properties, the menus), then the
    /// window's parts.
    pub fn hit(&self, look: &Look, x: f32, y: f32) -> Option<Hit> {
        if let Some(h) = self.floats.hit(x, y) {
            return Some(h);
        }
        if look.dim {
            return Some(Hit::Panel);
        }
        if let Some((t, _)) = self.tools.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::Tool(*t));
        }
        if let Some((h, _)) = self.rounds.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(*h);
        }
        if self.address.contains(x, y) {
            return Some(self.crumbs.iter().find(|(_, r)| r.contains(x, y)).map_or(Hit::Address, |(i, _)| Hit::Crumb(*i)));
        }
        if self.search.contains(x, y) {
            return Some(Hit::Search);
        }
        if self.nav.contains(x, y) {
            return self.nav_rows.iter().position(|r| r.contains(x, y)).map(Hit::Nav);
        }
        if let Some((m, _)) = self.status_modes.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(Hit::StatusView(*m));
        }
        if self.details.is_some_and(|d| d.contains(x, y)) {
            return Some(Hit::Panel);
        }
        self.body.hit(x, y)
    }
}

#[cfg(test)]
#[path = "files_layout_tests.rs"]
mod tests;
