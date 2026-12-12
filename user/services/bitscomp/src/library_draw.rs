//! PK-L1b: the program library's look (DS rule "new look files"), paint layer `Library`: the screen below the top
//! bar dimmed, and a panel in the Feld board's Absicht look (Feld.dc.html: 1120x800 board px, radius 28, an accent
//! edge): the search line at its top (Bricolage Grotesque), the rows' uppercase mono labels, tiles of a 96 board px
//! icon (128 px at 2560x1440) with the name below (Figtree), the focus as the design's ring (2 px ground, 4 px
//! accent), the key hints at its foot. One state change on hover (the tile lifts with theme.motion on, no
//! animation). Two cached images: the panel (search, hints) and the scrolled tiles, so a focus
//! move redraws the tiles alone.

use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::element::solid::{SolidColorBuffer, SolidColorRenderElement};
use smithay::utils::{Physical, Point, Scale};

use crate::canvas::{Box2, Canvas};
use crate::chrome_draw::Px;
use crate::header::px_rect;
use crate::icon_png::Argb;
use crate::layout::Rect;
use crate::library::Icon;
use crate::library_view::{self as view, Button};
use crate::render::{CompElement, CompRenderer};
use crate::state::App;
use crate::text::{Family, Weight};
use crate::theme::{Motion, Style, Theme, alpha};

pub const PLACEHOLDER: &str = "Programm suchen …";
pub const ESC: &str = "Esc · Schließen";
pub const HINTS: [&str; 5] = ["↑ ↓ ← → wählen", "Tab nächste Reihe", "Enter starten", "Rechtsklick · Menütaste Menü", "Ziehen in die Favoritenleiste heftet an"];

#[derive(Clone, Debug, PartialEq)]
struct PanelLook {
    panel: Rect,
    search: Rect,
    hints: Rect,
    query: String,
    note: Option<String>,
    /// PK-L1c: the pad's Y focused the search field: it gets the focus ring.
    search_focus: bool,
    /// LIB-ADD: the head's buttons, the count of updates, which button has the keys' focus and the pointer.
    head: view::Head,
    count: Option<usize>,
    button: Option<Button>,
    hover_button: Option<Button>,
    theme: u64,
}

/// LIB-ADD: a search that found nothing: what it says and its link to "Programme hinzufügen".
#[derive(Clone, Debug, PartialEq)]
struct Empty {
    query: String,
    line: Rect,
    link: Rect,
    hint: Rect,
    focus: bool,
    hover: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Tile {
    rect: Rect,
    name: String,
    icon: Icon,
    focus: bool,
    hover: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct BodyLook {
    /// The image's place: the body with room for the focus ring around it.
    at: Rect,
    heads: Vec<(Rect, &'static str)>,
    tiles: Vec<Tile>,
    empty: Option<Empty>,
    lift: bool,
    theme: u64,
}

/// A tile being dragged: its icon under the pointer.
#[derive(Clone, Debug, PartialEq)]
struct DragLook {
    name: String,
    icon: Icon,
    theme: u64,
}

/// The dragged icon's side in logical px: about half a tile, so the bar under it stays readable.
const DRAG_ICON: i32 = 48;

#[derive(Default)]
pub struct Images {
    dim: Option<SolidColorBuffer>,
    /// The bar's marker while a tile is dragged over it, and the dragged icon.
    mark: Option<SolidColorBuffer>,
    drag: Option<(DragLook, MemoryRenderBuffer)>,
    panel: Option<(PanelLook, MemoryRenderBuffer)>,
    body: Option<(BodyLook, MemoryRenderBuffer)>,
}

fn label(t: &Theme) -> crate::text::Font {
    t.style(Style::Label)
}

fn draw_panel(l: &PanelLook, t: &Theme) -> Canvas {
    let p = Px::new(l.panel, t.scale);
    let (w, h) = p.size();
    let k = t.board as f32;
    let mut c = Canvas::new(w, h);
    let all = Box2 { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
    c.rrect(all, 28.0 * k, t.panel);
    c.rrect_line(all, 28.0 * k, k.max(1.0), alpha(t.accent, 0.4));
    // The search line: the text typed (or what to do), its caret, the Esc chip at the right.
    let s = p.r(l.search);
    c.fill(0, s.y + s.h - k.max(1.0) as i32, w, k.max(1.0) as i32, t.line);
    let big = t.bfont(Family::Display, 34.0, Weight::Medium);
    let esc_w = (label(t).width(ESC) as f32 + 28.0 * k) as i32;
    let esc = Rect { x: s.x + s.w - (20.0 * k) as i32 - esc_w, y: s.y + (s.h - (44.0 * k) as i32) / 2, w: esc_w, h: (44.0 * k) as i32 };
    let text = Rect { y: s.y, h: s.h, ..p.r(l.head.text) };
    if l.query.is_empty() {
        c.text_fit(&big, text, PLACEHOLDER, t.muted);
        c.fill(text.x, s.y + (s.h - (36.0 * k) as i32) / 2, (3.0 * k) as i32, (36.0 * k) as i32, t.accent);
    } else {
        let tw = c.text_fit(&big, text, &l.query, t.text);
        c.fill(text.x + tw + (4.0 * k) as i32, s.y + (s.h - (36.0 * k) as i32) / 2, (3.0 * k) as i32, (36.0 * k) as i32, t.accent);
    }
    if l.search_focus {
        let ring = Box2::of(s).inset(8.0 * k);
        c.rrect_line(ring, 20.0 * k, 4.0 * k, t.accent);
    }
    c.rrect_line(Box2::of(esc), 14.0 * k, k.max(1.0), t.line);
    c.text_mid(&label(t), esc, &Theme::label(Style::Label, ESC), t.muted);
    let on = |b: Button| (l.button == Some(b), l.hover_button == Some(b));
    let (focus, hover) = on(Button::Add);
    head_button(&mut c, &p, t, l.head.add, view::ADD, HeadLook { primary: true, focus, hover, count: None });
    if let Some(r) = l.head.updates {
        let (focus, hover) = on(Button::Updates);
        head_button(&mut c, &p, t, r, view::UPDATES, HeadLook { primary: false, focus, hover, count: l.count });
    }
    // The foot: the note (a failed start, a pin) or the key hints.
    let f = p.r(l.hints);
    match &l.note {
        Some(n) => c.text_mid(&t.bfont(Family::Ui, 15.0, Weight::Medium), f, n, t.accent),
        None => {
            let hints: Vec<String> = HINTS.iter().map(|h| Theme::label(Style::Label, h)).collect();
            c.text_mid(&label(t), f, &hints.join("    "), t.muted);
        }
    }
    c
}

/// How a button of the head shows: `primary` filled in the accent (the way to add programs), else a quiet outline
/// like the Esc chip; a count as a small accent badge; the keys' focus as the tiles' ring.
struct HeadLook {
    primary: bool,
    focus: bool,
    hover: bool,
    count: Option<usize>,
}

/// A button of the head or the empty search.
fn head_button(c: &mut Canvas, p: &Px, t: &Theme, r: Rect, text: &str, look: HeadLook) {
    let HeadLook { primary, focus, hover, count } = look;
    let k = t.board as f32;
    let b = p.b(r);
    let rad = 14.0 * k;
    if primary {
        c.rrect(b, rad, t.accent);
        if hover {
            c.rrect_line(b, rad, k.max(1.0), t.text);
        }
    } else {
        if hover {
            c.rrect(b, rad, t.panel2);
        }
        c.rrect_line(b, rad, k.max(1.0), if hover { t.accent } else { t.line });
    }
    let f = view::button_font(t);
    let col = if primary { t.on_accent } else { t.text };
    match count {
        None => c.text_mid(&f, p.r(r), text, col),
        Some(n) => {
            let (pad, bw, bh) = (t.bl(16.0), view::badge_w(t, n), t.bl(24.0));
            let label = Rect { x: r.x + pad, w: r.w - 2 * pad - bw - t.bl(8.0), ..r };
            c.text_mid(&f, p.r(label), text, col);
            let badge = Rect { x: r.x + r.w - pad - bw, y: r.y + (r.h - bh) / 2, w: bw, h: bh };
            let bb = p.b(badge);
            c.rrect(bb, bb.h / 2.0, t.accent);
            c.text_mid(&view::badge_font(t), p.r(badge), &n.to_string(), t.on_accent);
        }
    }
    if focus {
        let (g, a) = (2.0 * k, 4.0 * k);
        c.rrect_line(b.inset(-g), rad + g, g, t.bg);
        c.rrect_line(b.inset(-g - a), rad + g + a, a, t.accent);
    }
}

/// What a search that found nothing says, its link and the hint that the text goes along.
fn draw_empty(c: &mut Canvas, p: &Px, e: &Empty, t: &Theme) {
    let q: String = e.query.chars().take(40).collect();
    c.text_mid(&t.bfont(Family::Display, 26.0, Weight::Medium), p.r(e.line), &format!("Kein Programm passt zu „{q}“."), t.text);
    head_button(c, p, t, e.link, view::ADD_SEARCH, HeadLook { primary: true, focus: e.focus, hover: e.hover, count: None });
    c.text_mid(&t.bfont(Family::Ui, 15.0, Weight::Medium), p.r(e.hint), &format!("Dort wird gleich nach „{q}“ gesucht."), t.muted);
}

/// An icon scaled into `b`: a smaller copy (the favourites bar's) takes for each target pixel the mean of the
/// (premultiplied) source pixels it covers, so it keeps the icon's lines; a copy as large or larger the nearest pixel.
pub fn blit(c: &mut Canvas, a: &Argb, b: Rect) {
    if a.w == 0 || a.h == 0 || b.w <= 0 || b.h <= 0 {
        return;
    }
    // The source pixels target pixel `i` covers; a copy as large or larger takes the nearest one, as before.
    let span = |i: i32, src: u32, dst: i32| {
        let lo = (i as u64 * src as u64 / dst as u64) as u32;
        let hi = if dst as u32 >= src { lo + 1 } else { (((i + 1) as u64 * src as u64).div_ceil(dst as u64) as u32).clamp(lo + 1, src) };
        lo..hi
    };
    for y in 0..b.h {
        let ys = span(y, a.h, b.h);
        for x in 0..b.w {
            let xs = span(x, a.w, b.w);
            let (mut sum, mut n) = ([0u32; 4], 0u32);
            for sy in ys.clone() {
                for sx in xs.clone() {
                    let px = a.px[(sy * a.w + sx) as usize];
                    for (k, v) in sum.iter_mut().enumerate() {
                        *v += (px >> (24 - 8 * k)) & 255;
                    }
                    n += 1;
                }
            }
            let m = |k: usize| (sum[k] + n / 2) / n;
            if m(0) > 0 {
                c.put_cov(b.x + x, b.y + y, m(0) << 24 | m(1) << 16 | m(2) << 8 | m(3), 255);
            }
        }
    }
}

/// A program's icon in `b`: its image, else the fallback square with its letter (also while the image is read).
pub fn icon(c: &mut Canvas, icon: &Icon, name: &str, b: Rect, letter: &crate::text::Font, t: &Theme) {
    match icon {
        Icon::Image(_, a) => blit(c, a, b),
        Icon::Fallback(ch) => fallback(c, Box2::of(b), *ch, letter, t),
        Icon::Pending(_) => fallback(c, Box2::of(b), crate::library::letter(name), letter, t),
    }
}

fn draw_tile(c: &mut Canvas, p: &Px, tile: &Tile, lift: bool, t: &Theme) {
    let k = t.board as f32;
    let lifted = lift && tile.hover;
    let r = if lifted { Rect { y: tile.rect.y - t.bl(4.0), ..tile.rect } } else { tile.rect };
    let b = p.b(r);
    let rad = 18.0 * k;
    if lifted {
        crate::deco::hud::shadow(c, b, rad, &t.shadow_lifted, t);
    }
    if tile.hover || tile.focus || lifted {
        c.rrect(b, rad, t.panel2);
    }
    if tile.focus {
        let (g, a) = (2.0 * k, 4.0 * k);
        c.rrect_line(b.inset(-g), rad + g, g, t.bg);
        c.rrect_line(b.inset(-g - a), rad + g + a, a, t.accent);
    }
    let side = t.bl(96.0);
    let icon = Rect { x: r.x + (r.w - side) / 2, y: r.y + t.bl(10.0), w: side, h: side };
    self::icon(c, &tile.icon, &tile.name, p.r(icon), &t.bfont(Family::Display, 52.0, Weight::SemiBold), t);
    let name = Rect { x: r.x + t.bl(4.0), y: icon.y + icon.h + t.bl(8.0), w: r.w - t.bl(8.0), h: t.bl(24.0) };
    c.text_mid(&t.bfont(Family::Ui, 15.0, Weight::Medium), p.r(name), &tile.name, t.text);
}

/// The fallback icon: the name's first letter in `f` on an accent-coloured rounded square (plan/spec/program-library.md
/// section 5).
fn fallback(c: &mut Canvas, b: Box2, ch: char, f: &crate::text::Font, t: &Theme) {
    c.rrect(b, b.w * 0.22, t.accent);
    c.text_mid(f, Rect { x: b.x as i32, y: b.y as i32, w: b.w as i32, h: b.h as i32 }, &ch.to_string(), t.on_accent);
}

fn draw_body(l: &BodyLook, t: &Theme) -> Canvas {
    let p = Px::new(l.at, t.scale);
    let (w, h) = p.size();
    let mut c = Canvas::new(w, h);
    for (r, title) in &l.heads {
        c.text_fit(&label(t), p.r(*r), &Theme::label(Style::Label, title), t.muted);
    }
    for tile in &l.tiles {
        draw_tile(&mut c, &p, tile, l.lift, t);
    }
    if let Some(e) = &l.empty {
        draw_empty(&mut c, &p, e, t);
    }
    c
}

fn solid<R: CompRenderer>(buf: &mut SolidColorBuffer, r: Rect, s: f64, c: crate::theme::Rgba) -> CompElement<R> {
    buf.update((r.w, r.h), c);
    let p = px_rect(r, s);
    let loc: Point<i32, Physical> = Point::from((p.x, p.y));
    SolidColorRenderElement::from_buffer(buf, loc, Scale::from(s), 1.0, Kind::Unspecified).into()
}

/// The overlay's elements, topmost first; none while it is closed.
pub fn elements<R: CompRenderer>(app: &mut App, renderer: &mut R) -> Vec<CompElement<R>> {
    let mut out = Vec::new();
    if !app.lib.open {
        app.lib.images.panel = None;
        app.lib.images.body = None;
        return out;
    }
    let t = app.theme.clone();
    let s = t.scale;
    let tg = app.theme_gen;
    let g = app.library_geo();
    let (_, heads, placed) = app.library_tiles();
    let focus = app.lib.focus.clone();
    let tiles = placed
        .iter()
        .filter_map(|pl| {
            let e = app.library.entries.iter().find(|e| e.id == pl.id)?;
            Some(Tile {
                rect: pl.rect,
                name: crate::library::name_in(e, app.room()),
                icon: e.icon.clone(),
                focus: !app.lib.search_focus && app.lib.button.is_none() && focus.as_ref().is_some_and(|(r, id)| *r == pl.row && *id == pl.id),
                hover: app.lib.hover.as_ref().is_some_and(|(r, id)| *r == pl.row && *id == pl.id),
            })
        })
        .collect();
    let m = t.bl(10.0);
    let empty = app.library_empty().then(|| {
        let (line, link, hint) = view::empty(&g, &t);
        let b = Some(Button::AddSearch);
        Empty { query: app.lib.query.trim().to_string(), line, link, hint, focus: app.lib.button == b, hover: app.lib.hover_button == b }
    });
    let body = BodyLook { at: Rect { x: g.body.x - m, y: g.body.y - m, w: g.body.w + 2 * m, h: g.body.h + 2 * m }, heads, tiles, empty, lift: t.motion != Motion::Off, theme: tg };
    let (head, count) = (app.library_head(), app.library_updates_count());
    let panel = PanelLook {
        panel: g.panel,
        search: g.search,
        hints: g.hints,
        query: app.lib.query.clone(),
        note: app.lib.note.clone().or_else(|| app.passend_library_note()),
        search_focus: app.lib.search_focus,
        head,
        count,
        button: app.lib.button,
        hover_button: app.lib.hover_button,
        theme: tg,
    };
    // A dragged tile: its look, where it is, and the bar's marker (Georg 27.11.: the bar shows where it will land).
    let drag = app.library_drag_shown().and_then(|(id, at, mark)| {
        let e = app.library.entries.iter().find(|e| e.id == id)?;
        Some((DragLook { name: e.name.clone(), icon: e.icon.clone(), theme: tg }, at, mark))
    });
    let c = app.chrome();
    let im = &mut app.lib.images;
    if im.body.as_ref().is_none_or(|(l, _)| *l != body) {
        im.body = Some((body.clone(), draw_body(&body, &t).into_buffer()));
    }
    if im.panel.as_ref().is_none_or(|(l, _)| *l != panel) {
        im.panel = Some((panel.clone(), draw_panel(&panel, &t).into_buffer()));
    }
    for (r, buf) in [(body.at, &im.body.as_ref().unwrap().1), (panel.panel, &im.panel.as_ref().unwrap().1)] {
        let p = px_rect(r, s);
        out.extend(crate::deco::image(renderer, buf, r, (p.w, p.h), s));
    }
    let mut dimmed = g.dim;
    if let Some((look, at, mark)) = drag {
        // The drawn icon is kept while its look stays; a new look draws it again.
        let kept = im.drag.take().filter(|(l, _)| *l == look);
        let (_, buf) = im.drag.insert(kept.unwrap_or_else(|| (look.clone(), draw_drag(&look, &t).into_buffer())));
        let r = Rect { x: at.0 as i32 - DRAG_ICON / 2, y: at.1 as i32 - DRAG_ICON / 2, w: DRAG_ICON, h: DRAG_ICON };
        let p = px_rect(r, s);
        let mut top: Vec<CompElement<R>> = crate::deco::image_a(renderer, buf, r, (p.w, p.h), s, 0.85).into_iter().collect();
        // As high as a favourite, centred on the first one's row or, with none yet, on the bar.
        if let (Some(x), Some(row)) = (mark, c.fav_items.first().or(c.favs.as_ref())) {
            let m = im.mark.get_or_insert_with(|| SolidColorBuffer::new((1, 1), t.accent));
            let h = crate::chrome::FAV_ITEM_H;
            top.push(solid(m, Rect { x: x - crate::library_drag::MARK_W / 2, y: row.y + (row.h - h) / 2, w: crate::library_drag::MARK_W, h }, s, t.accent));
        }
        out.splice(0..0, top);
        // While dragging, the favourites bar is not dimmed: it is where the tile goes.
        if let Some(bar) = c.favs {
            dimmed = Rect { y: bar.y + bar.h, h: (g.dim.y + g.dim.h - bar.y - bar.h).max(1), ..g.dim };
        }
    } else {
        im.drag = None;
    }
    let dim = im.dim.get_or_insert_with(|| SolidColorBuffer::new((1, 1), t.bg));
    out.push(solid(dim, dimmed, s, alpha(t.bg, 0.62)));
    out
}

/// The dragged tile's icon (drawn a little transparent, so the bar shows through it).
fn draw_drag(l: &DragLook, t: &Theme) -> Canvas {
    let side = (DRAG_ICON as f64 * t.scale).round() as i32;
    let mut c = Canvas::new(side, side);
    let letter = t.font(Family::Display, 26.0, Weight::SemiBold);
    icon(&mut c, &l.icon, &l.name, Rect { x: 0, y: 0, w: side, h: side }, &letter, t);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_of_the_overlay_has_its_glyphs() {
        let t = Theme::default();
        let mut texts: Vec<&str> = vec![PLACEHOLDER, ESC, view::ADD, view::UPDATES, view::ADD_SEARCH, "Dort wird gleich nach „foot“ gesucht.", "0123456789", crate::library_ui::PINNED, crate::library_ui::UNPINNED, "„Brave“", "ließ sich nicht starten", "Kein Programm passt"];
        texts.extend(HINTS);
        let (big, ui, lab) = (t.bfont(Family::Display, 34.0, Weight::Medium), t.bfont(Family::Ui, 15.0, Weight::Medium), label(&t));
        for s in [PLACEHOLDER, "wri", "Kein Programm passt zu „wri“."] {
            assert!(s.chars().all(|c| c == ' ' || big.draws(c)), "{s}");
        }
        for s in &texts {
            assert!(s.chars().all(|c| c == ' ' || ui.draws(c)), "{s}");
        }
        for s in [ESC].iter().chain(HINTS.iter()) {
            assert!(Theme::label(Style::Label, s).chars().all(|c| c == ' ' || lab.draws(c)), "{s}");
        }
        // The foot's hints, with the Menu key and the drag, still fit the panel's foot at 2560x1440.
        let g = view::geo(Rect { x: 0, y: 0, w: 2048, h: 1152 }, 56, &t);
        let line: Vec<String> = HINTS.iter().map(|h| Theme::label(Style::Label, h)).collect();
        let w = lab.width(&line.join("    "));
        assert!(w <= (g.hints.w as f64 * t.scale) as i32, "the hints are {w} px, the foot {}", g.hints.w);
        let note = format!("„Brave“ {}", crate::library_ui::PINNED);
        assert!(ui.width(&note) <= (g.hints.w as f64 * t.scale) as i32, "the pin note fits the foot");
    }

    /// A smaller copy of an icon averages the pixels each target pixel covers (premultiplied); one as large or larger
    /// takes the nearest
    #[test]
    fn a_small_icon_is_the_mean_of_its_pixels() {
        let a = Argb { w: 2, h: 2, px: vec![0xff00_00ff, 0xffff_ffff, 0x0000_0000, 0x8080_8080] };
        let mut c = Canvas::new(3, 3);
        blit(&mut c, &a, Rect { x: 1, y: 1, w: 1, h: 1 });
        // (ff+ff+0+80)/4, (0+ff+0+80)/4, (0+ff+0+80)/4, (ff+ff+0+80)/4, rounded.
        assert_eq!(c.pixel(1, 1), 0xa060_60a0);
        assert_eq!(c.pixel(0, 0), 0, "nothing outside the box");
        let mut same = Canvas::new(2, 2);
        blit(&mut same, &a, Rect { x: 0, y: 0, w: 2, h: 2 });
        assert_eq!((same.pixel(0, 0), same.pixel(1, 0), same.pixel(1, 1)), (0xff00_00ff, 0xffff_ffff, 0x8080_8080));
        let mut big = Canvas::new(3, 3);
        blit(&mut big, &a, Rect { x: 0, y: 0, w: 3, h: 3 });
        assert_eq!((big.pixel(0, 0), big.pixel(1, 0), big.pixel(2, 2)), (0xff00_00ff, 0xff00_00ff, 0x8080_8080), "larger: the nearest pixel");
    }

    #[test]
    fn the_panel_and_a_fallback_tile_draw_in_both_modes() {
        for dark in [true, false] {
            let mut t = Theme::default();
            t.dark = dark;
            let g = view::geo(Rect { x: 0, y: 0, w: 2560, h: 1440 }, 60, &t);
            let head = view::head(&g, &t, Some(3));
            let panel = PanelLook { panel: g.panel, search: g.search, hints: g.hints, query: "wri".into(), note: None, search_focus: true, head, count: Some(3), button: Some(Button::Add), hover_button: Some(Button::Updates), theme: 0 };
            let c = draw_panel(&panel, &t);
            assert!(c.w > 0 && c.pixel(c.w / 2, c.h / 2) != 0, "the panel is filled");
            let tile = Tile { rect: Rect { x: 40, y: 140, w: 108, h: 112 }, name: "Writer".into(), icon: Icon::Fallback('W'), focus: true, hover: true };
            let body = BodyLook { at: Rect { x: 20, y: 120, w: 400, h: 300 }, heads: vec![(Rect { x: 30, y: 120, w: 300, h: 20 }, "Favoriten")], tiles: vec![tile], empty: None, lift: true, theme: 0 };
            let b = draw_body(&body, &t);
            let p = Px::new(body.at, t.scale);
            let centre = p.r(Rect { x: 40 + 54, y: 140 + 8 + 36, w: 1, h: 1 });
            assert_ne!(b.pixel(centre.x, centre.y), 0, "the fallback square is drawn");
            // LIB-ADD: the add button is filled with the accent; the empty search draws its link the same way.
            let pp = Px::new(panel.panel, t.scale);
            let inner = pp.r(Rect { x: head.add.x + 6, y: head.add.y + head.add.h / 2, w: 1, h: 1 });
            assert_eq!(c.pixel(inner.x, inner.y), crate::canvas::pack(t.accent), "the add button is in the accent");
            let (line, link, hint) = view::empty(&g, &t);
            let e = Empty { query: "zzz".into(), line, link, hint, focus: true, hover: false };
            let body = BodyLook { at: g.body, heads: vec![], tiles: vec![], empty: Some(e), lift: true, theme: 0 };
            let b = draw_body(&body, &t);
            let pb = Px::new(body.at, t.scale);
            let inner = pb.r(Rect { x: link.x + 6, y: link.y + link.h / 2, w: 1, h: 1 });
            assert_eq!(b.pixel(inner.x, inner.y), crate::canvas::pack(t.accent), "the empty search's link is drawn");
        }
    }
}
