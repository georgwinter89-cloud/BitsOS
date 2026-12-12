//! Drawing the chrome of `chrome` (Main.dc.html, WY-5): each bar is one image at output resolution, redrawn only
//! when what it shows changes (`chrome_render` keeps them). Sizes are the mock-up's CSS px.

pub mod buehne;
pub mod strip;

use crate::canvas::{Box2, Canvas, Glyph, glyph_into};
use crate::chrome::{Chrome, FAV_ICON, FAV_ICON_GAP, FAV_PAD, Part, fav_font};
use crate::fav_show::FavShow;
use crate::deco::hud::{self, Glass};
use crate::desk::Ring;
use crate::header::px_rect;
use crate::layout::Rect;
use crate::status::Block;
use crate::suggest::Row;
use crate::text::{Family, Font, Weight};
use crate::theme::{Style, Theme, alpha};

/// Logical rects to pixels of an image whose top left is `origin` (logical).
pub struct Px {
    s: f64,
    o: Rect,
}

impl Px {
    pub fn new(origin: Rect, s: f64) -> Px {
        Px { s, o: px_rect(origin, s) }
    }
    pub fn size(&self) -> (i32, i32) {
        (self.o.w, self.o.h)
    }
    pub fn r(&self, r: Rect) -> Rect {
        let p = px_rect(r, self.s);
        Rect { x: p.x - self.o.x, y: p.y - self.o.y, ..p }
    }
    pub fn b(&self, r: Rect) -> Box2 {
        Box2::of(self.r(r))
    }
    pub fn v(&self, l: f32) -> f32 {
        l * self.s as f32
    }
    pub fn line(&self) -> f32 {
        (self.s as f32).max(1.0)
    }
}

pub fn font(t: &Theme, px: f32, w: Weight) -> Font {
    t.font(Family::Ui, px, w)
}

/// The boards' uppercase mono label (`.lbl`: JetBrains Mono 500, 11 board px, 0.08 em) for the chrome's captions.
fn label(t: &Theme) -> Font {
    t.style(Style::Label)
}

#[derive(Clone, Debug, PartialEq)]
pub struct TopLook {
    pub chrome: Chrome,
    pub theme: u64,
    /// What the field shows: the selected tab's address or the text being edited.
    pub text: String,
    pub cursor: Option<String>,
    pub hover: Option<Part>,
    /// PK-L1b: the library is open (its button is lit).
    pub library: bool,
    /// The context chip slot (none until the context service, CX-6).
    pub context: Option<String>,
    /// Wave 70 (TB): the TV item as fritzd's state shows it, and whether its list is open.
    pub tv: Option<(crate::tv::Shown, bool)>,
}

pub fn top(l: &TopLook, t: &Theme) -> Canvas {
    let c0 = &l.chrome;
    let p = Px::new(c0.top, t.scale);
    let (w, h) = p.size();
    let mut c = Canvas::new(w, h);
    // DS-2: glass over the wallpaper (the top bar is never over windows).
    c.clear(hud::glass(t, Glass::Bar));
    let bottom = p.r(Rect { y: c0.top.y + c0.top.h - 1, h: 1, ..c0.top });
    c.fill(0, bottom.y, w, bottom.h.max(1), t.line);
    // The mark: the mock-up's ring with a core, and "BitsOS".
    let m = p.r(c0.mark);
    let (mx, my) = (m.x as f32 + p.v(13.0), m.y as f32 + p.v(13.0));
    c.ring(mx, my, p.v(10.0), p.v(2.0), t.accent);
    c.disc(mx, my, p.v(4.0), t.accent);
    // The wordmark is set in the display face, as on the Main board.
    let brand = t.font(Family::Display, 18.0, Weight::SemiBold).spaced(-0.01);
    c.text_fit(&brand, Rect { x: m.x + p.v(34.0) as i32, w: m.w - p.v(34.0) as i32, ..m }, "BitsOS", t.text);
    // WY-5c: the folded workspace list's button, left of the mark.
    if let Some(r) = c0.ws_button {
        let b = p.b(r);
        let on = l.hover == Some(Part::WsButton);
        c.rrect(b, p.v(8.0), if on { t.chip } else { t.panel2 });
        c.rrect_line(b, p.v(8.0), p.line(), if on { t.muted } else { t.line });
        glyph_into(&mut c, Glyph::Workspaces, b.inset(p.v(5.0)), if on { t.text } else { t.muted });
    }
    // Back and forward: no tab history yet, so both are shown as not available.
    for (r, g, part) in [(c0.back, Glyph::Back, Part::Back), (c0.forward, Glyph::Forward, Part::Forward)] {
        let b = p.b(r);
        c.rrect(b, p.v(8.0), t.panel2);
        c.rrect_line(b, p.v(8.0), p.line(), if l.hover == Some(part) { t.muted } else { t.line });
        glyph_into(&mut c, g, b.inset(p.v(6.0)), t.muted);
    }
    // PK-L1b: the "Programme" button (the library), lit while it is open.
    let pb = p.b(c0.programs);
    c.rrect(pb, p.v(8.0), if l.library { t.accent_soft } else { t.panel2 });
    c.rrect_line(pb, p.v(8.0), p.line(), if l.library { t.accent } else if l.hover == Some(Part::Programs) { t.muted } else { t.line });
    glyph_into(&mut c, Glyph::Programs, pb.inset(p.v(6.0)), if l.library { t.accent } else { t.text });
    let a = p.b(c0.address);
    let top_mode = t.layout.address_top;
    let lit = top_mode || l.cursor.is_some() || l.hover == Some(Part::Address);
    if lit {
        c.rrect_line(a.inset(-p.v(3.0)), p.v(13.0), p.v(3.0), t.glow);
    }
    c.rrect(a, p.v(10.0), t.panel2);
    c.rrect_line(a, p.v(10.0), p.line(), if lit { t.accent } else { t.line });
    let ar = p.r(c0.address);
    let mut x = ar.x + p.v(14.0) as i32;
    let right = ar.x + ar.w - p.v(14.0) as i32;
    if let Some(ctx) = &l.context {
        let lab = label(t);
        x += c.text_fit(&lab, Rect { x, w: right - x, ..ar }, "KONTEXT", t.accent) + p.v(10.0) as i32;
        let chip = font(t, 13.0, Weight::Regular);
        let cw = chip.width(ctx) + p.v(20.0) as i32;
        let cb = Box2 { x: x as f32, y: ar.y as f32 + (ar.h as f32 - p.v(24.0)) / 2.0, w: cw as f32, h: p.v(24.0) };
        c.rrect(cb, cb.h / 2.0, t.chip);
        c.text_mid(&chip, Rect { x, w: cw, ..ar }, ctx, t.text);
        x += cw + p.v(10.0) as i32;
    }
    let f16 = font(t, 16.0, Weight::Regular);
    let hint = font(t, 12.0, Weight::Regular);
    let hint_text = "Alt+Enter: neuer Tab";
    let hint_w = if top_mode && hint.width(hint_text) * 3 < right - x { hint.width(hint_text) + p.v(10.0) as i32 } else { 0 };
    if hint_w > 0 {
        c.text_right(&hint, Rect { x, w: right - x, ..ar }, hint_text, t.muted);
    }
    let room = Rect { x, w: right - x - hint_w, ..ar };
    if l.text.is_empty() && l.cursor.is_none() {
        let ph = if top_mode { "Adresse, Suche oder eine Frage an Claude …" } else { "Suchen, öffnen oder Claude fragen …" };
        c.text_fit(&f16, room, ph, t.muted);
    } else {
        c.text_fit(&f16, room, &l.text, t.text);
    }
    if let Some(before) = &l.cursor {
        let cx = (x + f16.width(before)) as f32 + 1.0;
        c.line((cx, ar.y as f32 + p.v(10.0)), (cx, (ar.y + ar.h) as f32 - p.v(10.0)), p.v(1.5), t.accent);
    }
    if let (Some(r), Some((s, open))) = (c0.tv, &l.tv) {
        crate::tv_draw::item(&mut c, &p, t, r, s, l.hover == Some(Part::Tv), *open);
    }
    // The ring button: Claude's ring, small; it folds the sidebar in and out. The ring itself is its own sprite
    // over this image (`ring_sprite`), its motion the animation set's over that.
    let rb = p.r(c0.ring);
    if l.hover == Some(Part::Ring) {
        c.disc(rb.x as f32 + rb.w as f32 / 2.0, rb.y as f32 + rb.h as f32 / 2.0, rb.w as f32 / 2.0, t.chip);
    }
    c
}

/// Claude's ring as a small image of its own (DS-2): `rect` is its button (logical), `box_px` the mock-up's box.
#[derive(Clone, Debug, PartialEq)]
pub struct RingLook {
    pub rect: Rect,
    pub ring: Ring,
    /// The core at rest (false where an animation set draws the ring: its dash and core are the set's).
    pub core: bool,
    /// The mock-up box in logical px (the top bar's 40 * 48/44 * 0.9, the sidebar's 44 * 48/44 * 0.92).
    pub size: f32,
    pub theme: u64,
}

pub fn ring_sprite(l: &RingLook, t: &Theme) -> Canvas {
    let p = Px::new(l.rect, t.scale);
    let (w, h) = p.size();
    let mut c = Canvas::new(w, h);
    crate::ring::draw(&mut c, w as f32 / 2.0, h as f32 / 2.0, p.v(l.size), l.ring, l.core, t);
    c
}

/// The top bar ring's mock-up box (logical px).
pub const TOP_RING: f32 = 40.0 * 48.0 / 44.0 * 0.9;
/// The sidebar ring's box and its place in the sidebar.
pub const SIDE_RING: f32 = 44.0 * 48.0 / 44.0 * 0.92;
pub fn side_ring_rect(side: Rect) -> Rect {
    Rect { x: side.x + 16, y: side.y + 18, w: 44, h: 44 }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FavLook {
    pub chrome: Chrome,
    pub theme: u64,
    pub items: Vec<FavShow>,
    pub hover: Option<usize>,
}

pub fn favs(l: &FavLook, t: &Theme) -> Canvas {
    let bar = l.chrome.favs.unwrap_or_default();
    let p = Px::new(bar, t.scale);
    let (w, h) = p.size();
    let mut c = Canvas::new(w, h);
    c.clear(hud::glass(t, Glass::Bar));
    let line = p.r(Rect { y: bar.y + bar.h - 1, h: 1, ..bar });
    c.fill(0, line.y, w, line.h.max(1), t.line);
    let f = fav_font(t);
    for (i, (r, a)) in l.chrome.fav_items.iter().zip(&l.items).enumerate() {
        let on = l.hover == Some(i);
        if on {
            c.rrect(p.b(*r), p.v(6.0), t.chip);
        }
        let text = match &a.icon {
            Some(icon) => {
                let ib = p.r(Rect { x: r.x + FAV_PAD, y: r.y + (r.h - FAV_ICON) / 2, w: FAV_ICON, h: FAV_ICON });
                crate::library_draw::icon(&mut c, icon, &a.label, ib, &t.font(Family::Display, 11.0, Weight::SemiBold), t);
                let x = r.x + FAV_PAD + FAV_ICON + FAV_ICON_GAP;
                Rect { x, w: r.x + r.w - FAV_PAD - x, ..*r }
            }
            None => *r,
        };
        c.text_mid(&f, p.r(text), &a.label, if on { t.text } else { t.muted });
    }
    c
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListLook {
    pub chrome: Chrome,
    pub theme: u64,
    /// Name and "2 Kacheln · 3 Tabs" per workspace.
    pub entries: Vec<(String, String)>,
    /// Wave 53: each workspace's kind, one per entry (a Windows room's entry carries the mark before its name).
    pub kinds: Vec<crate::room::RoomKind>,
    /// WY-12: the minimised windows' names (title, else program), oldest first.
    pub minimized: Vec<String>,
    pub active: usize,
    pub hover: Option<Part>,
    /// A (12.11.): which workspaces may close (their entry shows the x on hover).
    pub closable: Vec<bool>,
    /// DESK-LEFT: the "+N" list is open.
    pub more_open: bool,
    /// DESK-LEFT: the start page is shown (Startseite is lit).
    pub home_lit: bool,
}

pub fn list(l: &ListLook, t: &Theme) -> Canvas {
    let c0 = &l.chrome;
    let p = Px::new(c0.list, t.scale);
    let (w, h) = p.size();
    let mut c = Canvas::new(w, h);
    list_head(&mut c, &p, t, l, h);
    let pen = ListPen { p: &p, t, name_on: font(t, 15.0, Weight::SemiBold), name: font(t, 15.0, Weight::Medium), sub: font(t, 12.0, Weight::Regular) };
    for (i, r) in c0.ws_items.iter().take(c0.ws_shown()).enumerate() {
        let Some(entry) = l.entries.get(i) else { break };
        ws_entry(&mut c, &pen, l, i, *r, entry);
    }
    if c0.ws_new.y + c0.ws_new.h <= c0.list_end() {
        let b = p.b(c0.ws_new);
        if l.hover == Some(Part::WsNew) {
            c.rrect(b, p.v(10.0), t.panel2);
        }
        dashed(&mut c, b, p.v(10.0), p.line(), t, if l.hover == Some(Part::WsNew) { t.panel2 } else { t.panel });
        let r = p.r(Rect { x: c0.ws_new.x + 12, w: c0.ws_new.w - 24, ..c0.ws_new });
        c.text_fit(&font(t, 14.0, Weight::Regular), r, "+ Neuer Arbeitsraum", t.muted);
    }
    minimised(&mut c, &pen, l);
    home(&mut c, &p, t, l);
    c
}

/// What the list's entries are drawn with: the scale, the theme and the entries' fonts (the active workspace's
/// name, a name, the line under it).
struct ListPen<'a> {
    p: &'a Px,
    t: &'a Theme,
    name_on: Font,
    name: Font,
    sub: Font,
}

/// The list's glass, its edge, "ARBEITSRÄUME" and the fold button.
fn list_head(c: &mut Canvas, p: &Px, t: &Theme, l: &ListLook, h: i32) {
    let c0 = &l.chrome;
    // Glass when docked over the wallpaper; revealed over the tiles it is the same colour, solid.
    c.clear(hud::glass(t, Glass::Bar));
    let edge = p.r(Rect { x: c0.list.x + c0.list.w - 1, w: 1, ..c0.list });
    c.fill(edge.x, 0, edge.w.max(1), h, t.line);
    c.text_fit(&label(t), p.r(c0.ws_title), "ARBEITSRÄUME", t.muted);
    // WY-5c: the fold button at the list's top edge; on a list revealed over the tiles it pins the list.
    let fb = p.b(c0.ws_fold);
    let on = l.hover == Some(Part::WsFold);
    if on {
        c.rrect(fb, p.v(8.0), t.panel2);
    }
    let g = if c0.list_docked { Glyph::Fold } else { Glyph::Pin };
    glyph_into(c, g, fb.inset(p.v(4.0)), if on { t.text } else { t.muted });
}

/// Workspace `i`'s entry at `r`: lit when active, its x while the pointer is on a closable one, its name and
/// (when tall enough) its counts.
fn ws_entry(c: &mut Canvas, pen: &ListPen, l: &ListLook, i: usize, r: Rect, (n, s): &(String, String)) {
    let (p, t, c0) = (pen.p, pen.t, &l.chrome);
    let b = p.b(r);
    let active = i == l.active;
    if active {
        c.rrect(b, p.v(10.0), t.chip);
        c.rrect_line(b, p.v(10.0), p.line(), t.accent);
    } else if l.hover == Some(Part::Ws(i)) {
        c.rrect(b, p.v(10.0), t.panel2);
    }
    let on_x = l.hover == Some(Part::WsClose(i));
    let x_rect = c0.ws_close.get(i).filter(|_| (on_x || l.hover == Some(Part::Ws(i))) && l.closable.get(i) == Some(&true));
    if let Some(x) = x_rect {
        let xb = p.b(*x);
        if on_x {
            c.rrect(xb, p.v(6.0), t.panel2);
        }
        crate::chrome_draw::buehne::close_x(c, xb.x + xb.w / 2.0, xb.y + xb.h / 2.0, p.v(5.0), p.v(1.6), if on_x { t.text } else { t.muted });
    }
    let r = &if x_rect.is_some() { Rect { w: r.w - 32, ..r } } else { r };
    let inner = p.r(Rect { x: r.x + 12, w: r.w - 24, ..*r });
    let windows = l.kinds[i] == crate::room::RoomKind::Windows;
    let name_line = if r.h >= crate::chrome::WS_FULL { Rect { y: inner.y + p.v(10.0) as i32, h: p.v(20.0) as i32, ..inner } } else { inner };
    let name_band = if windows { room_mark(c, p, t, name_line) } else { name_line };
    c.text_fit(if active { &pen.name_on } else { &pen.name }, name_band, n, t.text);
    if r.h >= crate::chrome::WS_FULL {
        c.text_fit(&pen.sub, Rect { y: name_line.y + name_line.h + p.v(2.0) as i32, h: p.v(16.0) as i32, ..inner }, s, t.muted);
    }
}

/// Wave 53: a Windows room's mark at the start of its name's line, in the accent; the band left for the name.
fn room_mark(c: &mut Canvas, p: &Px, t: &Theme, line: Rect) -> Rect {
    let side = p.v(16.0);
    let b = Box2 { x: line.x as f32, y: line.y as f32 + (line.h as f32 - side) / 2.0, w: side, h: side };
    glyph_into(c, Glyph::Windows, b, t.accent);
    let skip = (side + p.v(8.0)) as i32;
    Rect { x: line.x + skip, w: (line.w - skip).max(1), ..line }
}

/// "MINIMIERT", an entry per minimised window that fits (with its x while the pointer is on it), and "+N weitere".
fn minimised(c: &mut Canvas, pen: &ListPen, l: &ListLook) {
    let (p, t, c0, name) = (pen.p, pen.t, &l.chrome, &pen.name);
    if !c0.min_items.is_empty() || c0.min_more.is_some() {
        c.text_fit(&label(t), p.r(c0.min_title), "MINIMIERT", t.muted);
    }
    for (i, (r, n)) in c0.min_items.iter().zip(&l.minimized).enumerate() {
        let b = p.b(*r);
        let on_x = l.hover == Some(Part::MinClose(i));
        let on = on_x || l.hover == Some(Part::Min(i));
        if on {
            c.rrect(b, p.v(10.0), t.panel2);
        }
        let ib = Box2 { x: b.x + p.v(8.0), y: b.y + (b.h - p.v(18.0)) / 2.0, w: p.v(18.0), h: p.v(18.0) };
        glyph_into(c, Glyph::Restore, ib, t.muted);
        let tx = r.x + 34;
        // DESK-LEFT: the x at the entry's right end while the pointer is on the entry (as a workspace entry's).
        let x = c0.min_close.get(i).filter(|_| on);
        let end = x.map_or(r.x + r.w - 8, |x| x.x - 4);
        c.text_fit(name, p.r(Rect { x: tx, w: end - tx, ..*r }), n, t.text);
        if let Some(x) = x {
            let xb = p.b(*x);
            if on_x {
                c.rrect(xb, p.v(6.0), t.panel2);
            }
            crate::chrome_draw::buehne::close_x(c, xb.x + xb.w / 2.0, xb.y + xb.h / 2.0, p.v(5.0), p.v(1.6), if on_x { t.text } else { t.muted });
        }
    }
    // DESK-LEFT: "+N weitere" opens the list of every minimised window beside the window list.
    if let Some(r) = c0.min_more {
        let b = p.b(r);
        let n = l.minimized.len().saturating_sub(c0.min_items.len());
        if l.more_open {
            c.rrect(b, p.v(10.0), t.chip);
            c.rrect_line(b, p.v(10.0), p.line(), t.accent);
        } else if l.hover == Some(Part::MinMore) {
            c.rrect(b, p.v(10.0), t.panel2);
        }
        let tx = r.x + 34;
        c.text_fit(name, p.r(Rect { x: r.x + 10, w: 22, ..r }), &format!("+{n}"), t.muted);
        c.text_fit(name, p.r(Rect { x: tx, w: r.x + r.w - 8 - tx, ..r }), if n == 1 { "weiteres Fenster" } else { "weitere Fenster" }, t.text);
    }
}

/// "Startseite" at the list's foot; DESK-LEFT: lit while the start page is shown, as the active workspace's entry
/// (and the Bühne's button).
fn home(c: &mut Canvas, p: &Px, t: &Theme, l: &ListLook) {
    let hb = p.r(l.chrome.home);
    if l.home_lit {
        c.rrect(Box2::of(hb), p.v(10.0), t.chip);
        c.rrect_line(Box2::of(hb), p.v(10.0), p.line(), t.accent);
    } else if l.hover == Some(Part::Home) {
        c.rrect(Box2::of(hb), p.v(10.0), t.panel2);
    }
    let icon = Box2 { x: hb.x as f32 + p.v(8.0), y: hb.y as f32 + (hb.h as f32 - p.v(20.0)) / 2.0, w: p.v(20.0), h: p.v(20.0) };
    glyph_into(c, Glyph::Home, icon, if l.home_lit { t.text } else { t.muted });
    let tx = hb.x + p.v(34.0) as i32;
    c.text_fit(&font(t, 14.0, Weight::Regular), Rect { x: tx, w: hb.x + hb.w - tx, ..hb }, "Startseite", if l.home_lit { t.text } else { t.muted });
}

/// A dashed border: the full line, then gaps painted over its straight parts in the colour below (`under`).
fn dashed(c: &mut Canvas, b: Box2, r: f32, w: f32, t: &Theme, under: crate::theme::Rgba) {
    c.rrect_line(b, r, w, t.line);
    let step = (4.0 * w).round().max(3.0) as i32;
    let (x0, x1) = ((b.x + r) as i32, (b.x + b.w - r) as i32);
    let (y0, y1) = ((b.y + r) as i32, (b.y + b.h - r) as i32);
    let lw = w.ceil() as i32;
    for x in (x0..x1).step_by(2 * step as usize) {
        c.fill(x + step, b.y as i32, step.min(x1 - x - step).max(0), lw, under);
        c.fill(x + step, (b.y + b.h) as i32 - lw, step.min(x1 - x - step).max(0), lw, under);
    }
    for y in (y0..y1).step_by(2 * step as usize) {
        c.fill(b.x as i32, y + step, lw, step.min(y1 - y - step).max(0), under);
        c.fill((b.x + b.w) as i32 - lw, y + step, lw, step.min(y1 - y - step).max(0), under);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SideLook {
    pub rect: Rect,
    pub theme: u64,
    pub name: String,
    pub ring: Ring,
    /// Revealed over the tiles: solid glass.
    pub solid: bool,
    /// CL-3b: the state line when the assistant drives it ("ANTWORTET" has no ring of its own).
    pub word: &'static str,
    /// "geht an <Anbieter>" and the running tool's line.
    pub notice: Option<String>,
    pub tool: Option<String>,
    /// The conversation (None: no assistant in this session, the old note).
    pub conv: Option<crate::assist_layout::Look>,
    /// The model list right of the name.
    pub menu: Option<crate::assist_menu_app::MenuLook>,
}

/// The line the sidebar shows when no assistant is part of the session (the test back ends): no made-up chat.
pub fn side_note(name: &str) -> String {
    format!("Hier sprichst du bald mit {name}.")
}

pub fn side(l: &SideLook, t: &Theme) -> Canvas {
    let p = Px::new(l.rect, t.scale);
    let (w, h) = p.size();
    let mut c = Canvas::new(w, h);
    c.clear(hud::glass(t, Glass::Bar));
    c.fill(0, 0, p.line().round() as i32, h, t.line);
    let r = l.rect;
    // The ring is its own sprite over this image (`ring_sprite` at `side_ring_rect`).
    let tx = r.x + 16 + 44 + 12;
    c.text_fit(&font(t, 16.0, Weight::SemiBold), p.r(Rect { x: tx, y: r.y + 20, w: r.w - (tx - r.x) - 16, h: 22 }), &l.name, t.text);
    let state = label(t);
    let waits = l.ring == Ring::Waiting && l.conv.is_some();
    c.text_fit(&state, p.r(Rect { x: tx, y: r.y + 42, w: r.w - (tx - r.x) - 16, h: 16 }), l.word, if waits { t.warm } else { t.accent });
    if let Some(conv) = &l.conv {
        let notice = Rect { x: tx, y: r.y + 58, w: r.w - (tx - r.x) - 16, h: 16 };
        let tool = Rect { x: r.x + 16, y: r.y + 74, w: r.w - 32, h: 17 };
        crate::assist_draw::head_lines(&mut c, &p, t, notice, tool, l.notice.as_deref(), l.tool.as_deref());
        crate::assist_draw::conversation(&mut c, &p, t, conv);
        if let Some(m) = &l.menu {
            crate::assist_menu_draw::draw(&mut c, &p, t, m);
        }
        return c;
    }
    let note = Rect { x: r.x + 16, y: r.y + 18 + 44 + 14, w: r.w - 32, h: 0 };
    let f = font(t, 14.0, Weight::Regular);
    let lines = wrap(&f, &side_note(&l.name), p.r(note).w - p.v(28.0) as i32);
    let lh = p.v(21.0) as i32;
    let nb = p.r(Rect { h: 24, ..note });
    let bh = lines.len() as i32 * lh + p.v(24.0) as i32;
    // The Randnotiz card (Main.dc.html's aside): raised shadow, accent-soft glass, accent edge, HUD brackets.
    let card = Box2 { h: bh as f32, ..Box2::of(nb) };
    hud::shadow(&mut c, card, p.v(12.0), &t.shadow_raised, t);
    c.rrect(card, p.v(12.0), alpha(t.accent_soft, 0.75));
    c.rrect_line(card, p.v(12.0), p.line(), alpha(t.accent, 0.35));
    hud::brackets(&mut c, card, t);
    for (i, line) in lines.iter().enumerate() {
        c.text(&f, nb.x + p.v(14.0) as i32, nb.y + p.v(12.0) as i32 + i as i32 * lh + (lh - f.height()) / 2, line, t.text);
    }
    c
}

/// Words of `s` in lines of at most `max` pixels.
pub fn wrap(f: &Font, s: &str, max: i32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in s.split_whitespace() {
        match out.last_mut() {
            Some(l) if f.width(&format!("{l} {word}")) <= max => {
                l.push(' ');
                l.push_str(word);
            }
            _ => out.push(word.to_string()),
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusLook {
    pub rect: Rect,
    pub theme: u64,
    pub blocks: Vec<Block>,
    pub clock: String,
    /// MC-9b: "Claude darf: installieren bis 08:00" while a grant runs.
    pub grant: Option<String>,
}

/// Logical pixels above the status bar its image covers, for the glow lines going up.
pub const STATUS_GLOW: i32 = 4;

pub fn status(l: &StatusLook, t: &Theme) -> Canvas {
    let area = Rect { y: l.rect.y - STATUS_GLOW, h: l.rect.h + STATUS_GLOW, ..l.rect };
    let p = Px::new(area, t.scale);
    let (w, h) = p.size();
    let mut c = Canvas::new(w, h);
    let bar = p.r(l.rect);
    c.fill(0, bar.y, w, h - bar.y, hud::glass(t, Glass::Bar));
    let line = p.line().round() as i32;
    c.fill(0, bar.y, w, line, t.accent);
    for (i, a) in [t.glow, t.glow_soft].into_iter().enumerate() {
        c.fill(0, bar.y - line * (i as i32 + 1), w, line, a);
    }
    let label = font(t, 13.0, Weight::Regular);
    let value = font(t, 13.0, Weight::Medium);
    let mut x = bar.x + p.v(16.0) as i32;
    let right = bar.x + bar.w - p.v(16.0) as i32;
    let mut clock_w = label.width(&l.clock);
    if let Some(g) = &l.grant {
        // A chip in the "waiting for Georg" colour left of the clock: visible while the grant runs.
        let gw = value.width(g).min((right - x) / 2).max(0);
        let chip = Rect { x: right - clock_w - p.v(22.0) as i32 - gw - p.v(20.0) as i32, w: gw + p.v(20.0) as i32, ..bar };
        let b = crate::canvas::Box2 { x: chip.x as f32, y: chip.y as f32 + p.v(5.0), w: chip.w as f32, h: chip.h as f32 - p.v(10.0) };
        c.rrect(b, p.v(8.0), alpha(t.warm, 0.22));
        c.rrect_line(b, p.v(8.0), p.line(), t.warm);
        c.text_mid(&value, chip, g, t.text);
        clock_w += chip.w + p.v(22.0) as i32;
    }
    for b in &l.blocks {
        let need = label.width(&b.label) + p.v(5.0) as i32 + value.width(&b.value);
        if x + need > right - clock_w - p.v(22.0) as i32 {
            break;
        }
        x += c.text_fit(&label, Rect { x, w: need, ..bar }, &b.label, t.muted) + p.v(5.0) as i32;
        x += c.text_fit(&value, Rect { x, w: need, ..bar }, &b.value, t.text) + p.v(22.0) as i32;
    }
    let cw = label.width(&l.clock);
    c.text_right(&label, Rect { x: right - cw, w: cw, ..bar }, &l.clock, t.text);
    c
}

#[derive(Clone, Debug, PartialEq)]
pub struct SuggestLook {
    pub frame: Rect,
    pub rows: Vec<(Option<Rect>, Rect)>,
    pub items: Vec<Row>,
    pub pick: Option<usize>,
    pub hover: Option<usize>,
    pub theme: u64,
}

pub fn suggest(l: &SuggestLook, t: &Theme) -> Canvas {
    let p = Px::new(l.frame, t.scale);
    let (w, h) = p.size();
    let mut c = Canvas::new(w, h);
    let all = Box2 { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
    c.rrect(all, p.v(12.0), t.panel);
    let head = label(t);
    let (name, addr) = (font(t, 15.0, Weight::Regular), font(t, 12.0, Weight::Regular));
    for (i, ((hd, r), row)) in l.rows.iter().zip(&l.items).enumerate() {
        if let Some(hr) = hd {
            c.text_fit(&head, p.r(Rect { x: hr.x + 14, y: hr.y + 8, w: hr.w - 28, h: hr.h - 8 }), &Theme::label(Style::Label, row.group), t.muted);
        }
        let rr = p.r(*r);
        if l.pick == Some(i) || l.hover == Some(i) {
            c.fill(rr.x, rr.y, rr.w, rr.h, t.chip);
        }
        let inner = p.r(Rect { x: r.x + 14, w: r.w - 28, ..*r });
        let aw = addr.width(&row.addr).min(inner.w / 2);
        c.text_fit(&name, Rect { w: inner.w - aw - p.v(10.0) as i32, ..inner }, &row.name, t.text);
        c.text_right(&addr, inner, &row.addr, t.muted);
    }
    c.rrect_line(all, p.v(12.0), p.line(), t.line);
    c
}

/// A short notice under the address bar ("Webseiten kann BitsOS noch nicht öffnen: …").
pub fn notice(text: &str, rect: Rect, t: &Theme) -> Canvas {
    let p = Px::new(rect, t.scale);
    let (w, h) = p.size();
    let mut c = Canvas::new(w, h);
    let b = Box2 { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
    c.rrect(b, p.v(8.0), t.panel2);
    c.rrect_line(b, p.v(8.0), p.line(), t.accent);
    c.text_mid(&font(t, 13.0, Weight::Regular), Rect { x: p.v(12.0) as i32, y: 0, w: w - p.v(24.0) as i32, h }, text, t.text);
    c
}
