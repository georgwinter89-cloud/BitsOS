//! Wave 60: the file view's window content as one cached image (the menus, the copy window, the note and the
//! properties float over it in images of their own, files_draw_float, so their glass blurs the view under them).
//! Exactly the draft's sizes, radii and fonts (plan/spec/dateiansicht/project) in theme tokens only: the boards'
//! #121a16 is `bg`, #1b2520 `panel`, #0c120f `panel2`, #2b3731 `line`, #6b7a71 `line_strong`, #7fcfa0 `accent`,
//! #1f3a2c `accent_soft`, #a3b0a8 `muted`, #d9765b/#e3bd5f/#86afd9 the three context colours. The scanlines are
//! the global shader's, over every window.

use crate::canvas::{Box2, Canvas};
use crate::files_icons::{self as icons, Shape};
use crate::files_layout::{Layout, Metrics, R, tool_drops, tool_text};
use crate::files_layout_body::Body;
use crate::files_look::{Content, FieldLook, Hit, Ico, Items, Look, Mode, Tool};
use crate::text::{Family, Font, Weight};
use crate::theme::{Rgba, Theme, alpha};

/// Drawing in design px onto a canvas of physical px.
pub struct Ink<'a> {
    pub c: &'a mut Canvas,
    pub t: &'a Theme,
    pub m: &'a Metrics,
    /// Physical px per design px, and the canvas's origin in design px.
    pub k: f32,
    pub ox: f32,
    pub oy: f32,
    /// Wave 63: the thumbnails the look names (files_thumbs), by id.
    pub pics: &'a crate::files_thumbs::Pics,
}

/// The pictures of a drawing that shows none.
static NO_PICS: std::sync::LazyLock<crate::files_thumbs::Pics> = std::sync::LazyLock::new(Default::default);

impl<'a> Ink<'a> {
    /// A drawing on `c` whose origin is (ox, oy) design px, without thumbnails.
    pub fn new(c: &'a mut Canvas, t: &'a Theme, m: &'a Metrics, (ox, oy): (f32, f32)) -> Ink<'a> {
        Ink { c, t, m, k: m.geo.board as f32, ox, oy, pics: &NO_PICS }
    }

    /// The same drawing with the look's thumbnails.
    pub fn with(self, pics: &'a crate::files_thumbs::Pics) -> Ink<'a> {
        Ink { pics, ..self }
    }

    /// Whether thumbnail `id` is there to draw.
    pub fn has(&self, id: Option<u64>) -> bool {
        id.is_some_and(|i| self.pics.contains_key(&i))
    }

    /// Thumbnail `id` as large as fits into `r`, centred, its sides' ratio kept; false when there is none to draw
    /// (the caller draws the icon instead).
    pub fn picture(&mut self, id: Option<u64>, r: R) -> bool {
        let Some(img) = id.and_then(|i| self.pics.get(&i)).cloned() else { return false };
        let f = (r.w / img.w as f32).min(r.h / img.h as f32) * self.k;
        let (w, h) = (img.w as f32 * f / self.k, img.h as f32 * f / self.k);
        let b = self.band(R::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h));
        crate::library_draw::blit(self.c, &img, b);
        true
    }

    pub fn b(&self, r: R) -> Box2 {
        Box2 { x: (r.x - self.ox) * self.k, y: (r.y - self.oy) * self.k, w: r.w * self.k, h: r.h * self.k }
    }
    fn band(&self, r: R) -> crate::layout::Rect {
        let b = self.b(r);
        crate::layout::Rect { x: b.x.round() as i32, y: b.y.round() as i32, w: b.w.round() as i32, h: b.h.round() as i32 }
    }
    pub fn fill(&mut self, r: R, rad: f32, col: Rgba) {
        let b = self.b(r);
        self.c.rrect(b, rad * self.k, col);
    }
    pub fn border(&mut self, r: R, rad: f32, col: Rgba) {
        let b = self.b(r);
        self.c.rrect_line(b, rad * self.k, self.k.max(1.0), col);
    }
    /// The boards' keyboard focus (`:focus-visible`: 2 px of the ground, then 2 px of the accent, outside `r`).
    pub fn ring(&mut self, r: R, rad: f32) {
        let t = self.t;
        for (d, col) in [(2.0, t.bg), (4.0, t.accent)] {
            let b = self.b(R::new(r.x - d, r.y - d, r.w + 2.0 * d, r.h + 2.0 * d));
            self.c.rrect_line(b, (rad + d) * self.k, 2.0 * self.k, col);
        }
    }
    pub fn hline(&mut self, x: f32, y: f32, w: f32, col: Rgba) {
        let b = self.b(R::new(x, y, w, 1.0));
        self.c.fill(b.x.round() as i32, b.y.round() as i32, b.w.round() as i32, self.k.round().max(1.0) as i32, col);
    }
    pub fn vline(&mut self, x: f32, y: f32, h: f32, col: Rgba) {
        let b = self.b(R::new(x, y, 1.0, h));
        self.c.fill(b.x.round() as i32, b.y.round() as i32, self.k.round().max(1.0) as i32, b.h.round() as i32, col);
    }
    /// Text cut to fit `r`, vertically centred in it; returns its width in design px.
    pub fn text(&mut self, f: &Font, r: R, s: &str, col: Rgba) -> f32 {
        let band = self.band(r);
        self.c.text_fit(f, band, s, col) as f32 / self.k
    }
    pub fn text_right(&mut self, f: &Font, r: R, s: &str, col: Rgba) {
        let band = self.band(r);
        self.c.text_right(f, band, s, col);
    }
    pub fn text_mid(&mut self, f: &Font, r: R, s: &str, col: Rgba) {
        let band = self.band(r);
        self.c.text_mid(f, band, s, col);
    }
    /// An icon of `size` design px at (x, y) centred vertically in `r`'s height when `r` is given.
    pub fn icon(&mut self, s: Shape, x: f32, y: f32, size: f32, sw: f32, col: Rgba) {
        let b = self.b(R::new(x, y, size, size));
        icons::draw(self.c, s, b, sw, col);
    }
    pub fn font(&self, f: Family, px: f32, w: Weight) -> Font {
        self.m.font(f, px, w)
    }
    pub fn width(&self, f: &Font, s: &str) -> f32 {
        self.m.width(f, s)
    }
    /// A text field's text with its selection and, when focused, the cursor line.
    /// A library program's icon in `r` (its picture, else the letter on its square: library_draw).
    pub fn program_icon(&mut self, icon: &crate::library::Icon, name: &str, r: R) {
        let letter = self.font(Family::Display, r.h * 0.55, Weight::SemiBold);
        let b = self.band(r);
        crate::library_draw::icon(self.c, icon, name, b, &letter, self.t);
    }

    /// A search field's text in `r`: the placeholder while it is empty and has no keys, else the text and cursor.
    pub fn search_text(&mut self, f: &Font, r: R, fl: &FieldLook, placeholder: &str) {
        let (text, muted) = (self.t.text, self.t.muted);
        if fl.text.is_empty() && !fl.focused {
            self.text(f, r, placeholder, muted);
        } else {
            self.field(f, r, fl, text);
        }
    }

    pub fn field(&mut self, f: &Font, r: R, fl: &FieldLook, col: Rgba) {
        let chars: Vec<char> = fl.text.chars().collect();
        let x_at = |ink: &Self, n: usize| ink.width(f, &chars[..n.min(chars.len())].iter().collect::<String>());
        if let Some((a, b)) = fl.sel.filter(|(a, b)| a != b) {
            let (a, b) = (a.min(b), a.max(b));
            let (xa, xb) = (x_at(self, a), x_at(self, b));
            let sel = R::new(r.x + xa, r.y + (r.h - 20.0) / 2.0, (xb - xa).min(r.w - xa), 20.0);
            let soft = self.t.accent_soft;
            self.fill(sel, 3.0, soft);
        }
        self.text(f, r, &fl.text, col);
        if fl.focused {
            let x = r.x + x_at(self, fl.cursor).min(r.w);
            let accent = self.t.accent;
            self.fill(R::new(x, r.y + (r.h - 18.0) / 2.0, 1.5, 18.0), 0.0, accent);
        }
    }
}

/// The window content of `look` (laid out as `lay`) at `w`x`h` physical px.
pub fn draw(look: &Look, lay: &Layout, t: &Theme, m: &Metrics, pics: &crate::files_thumbs::Pics, (w, h): (i32, i32)) -> Canvas {
    let mut c = Canvas::new(w, h);
    // Opaque, as bitscomp's other pages: the parts drawn after the content cover what of it scrolls under them.
    c.clear(t.bg);
    let mut ink = Ink::new(&mut c, t, m, (0.0, 0.0)).with(pics);
    let hover = look.hover;
    content(&mut ink, look, lay, hover);
    ink.fill(R::new(0.0, 0.0, lay.w, lay.nav.y + 1.0), 0.0, t.bg);
    ink.fill(lay.nav, 0.0, t.bg);
    ink.fill(lay.status, 0.0, t.bg);
    head(&mut ink, look, lay, hover);
    bars(&mut ink, look, lay, hover);
    nav(&mut ink, look, lay, hover);
    if let (Some(card), Some(r)) = (&look.details, lay.details) {
        ink.fill(r, 0.0, t.bg);
        ink.vline(r.x, r.y, r.h, t.line);
        crate::files_draw_float::card(&mut ink, card, R::new(r.x + 20.0, r.y + 20.0, r.w - 40.0, r.h - 40.0), true);
    }
    status(&mut ink, look, lay, hover);
    if let Some((x, y, fw, fh)) = look.frame {
        let r = R::new(x, y, fw, fh);
        ink.fill(r, 2.0, alpha(t.accent_soft, 0.6));
        ink.border(r, 2.0, t.accent);
    }
    if let Some(d) = &look.drag {
        let f = ink.font(Family::Ui, 13.0, Weight::Medium);
        let r = R::new(d.x + 14.0, d.y + 14.0, ink.width(&f, &d.text) + 24.0, 30.0);
        ink.fill(r, 10.0, t.panel);
        ink.border(r, 10.0, t.accent);
        ink.text(&f, R::new(r.x + 12.0, r.y, r.w - 24.0, r.h), &d.text, t.text);
    }
    c
}

fn bars(ink: &mut Ink, look: &Look, lay: &Layout, hover: Option<Hit>) {
    let t = ink.t;
    ink.hline(0.0, lay.bar.bottom() - 1.0, lay.w, t.line);
    let tf = ink.m.tool_font();
    let list = matches!(&look.content, Content::Items(i) if i.mode == Mode::Details);
    for (tool, r) in &lay.tools {
        let on = look.enabled.contains(tool);
        let new = *tool == Tool::New;
        let (fill, fg, icon_col) = if new {
            (Some(t.accent), t.on_accent, t.on_accent)
        } else if on {
            (hover.filter(|h| *h == Hit::Tool(*tool)).map(|_| t.panel), t.text, t.text)
        } else {
            (None, t.line_strong, t.line_strong)
        };
        if let Some(f) = fill {
            ink.fill(*r, 10.0, f);
        }
        let mut x = r.x + 12.0;
        let (size, sw) = if new { (16.0, 2.2) } else { (18.0, 1.8) };
        ink.icon(icons::of_tool(*tool, list), x, r.y + (r.h - size) / 2.0, size, sw, icon_col);
        x += size;
        if let Some(s) = tool_text(*tool) {
            x += 8.0;
            let f = if new { ink.font(Family::Ui, 13.0, Weight::SemiBold) } else { tf };
            x += ink.text(&f, R::new(x, r.y, r.right() - x, r.h), s, fg);
        }
        if tool_drops(*tool) {
            let chev = if new { t.on_accent } else { t.muted };
            ink.icon(Shape::Chevron, x + 8.0, r.y + (r.h - 10.0) / 2.0, 10.0, 3.8, chev);
        }
    }
    for s in &lay.seps {
        ink.fill(*s, 0.0, t.line);
    }
    let shapes = [Shape::Back, Shape::Forward, Shape::Up, Shape::Refresh];
    let able = [look.back, look.forward, look.up, true];
    for (i, (h, r)) in lay.rounds.iter().enumerate() {
        if able[i] && hover == Some(*h) {
            ink.fill(*r, 10.0, t.panel);
        }
        let col = if able[i] { t.text } else { t.line_strong };
        ink.icon(shapes[i], r.x + (r.w - 18.0) / 2.0, r.y + (r.h - 18.0) / 2.0, 18.0, 1.8, col);
    }
    address(ink, look, lay, hover);
    let s = lay.search;
    ink.fill(s, 12.0, t.panel);
    ink.border(s, 12.0, if look.search.focused { t.accent } else { t.line });
    ink.icon(Shape::Search, s.x + 14.0, s.y + (s.h - 16.0) / 2.0, 16.0, 1.8, t.muted);
    let f = ink.font(Family::Ui, 14.0, Weight::Regular);
    let tr = R::new(s.x + 40.0, s.y, s.w - 54.0, s.h);
    ink.search_text(&f, tr, &look.search, &look.placeholder);
    ink.hline(0.0, lay.nav.y, lay.w, t.line);
}

fn address(ink: &mut Ink, look: &Look, lay: &Layout, hover: Option<Hit>) {
    let t = ink.t;
    let a = lay.address;
    ink.fill(a, 12.0, t.panel2);
    if let Some(e) = &look.address.edit {
        // `box-shadow: 0 0 0 3px` accent at 16 %: a 3 px ring outside the field.
        let ring = ink.b(R::new(a.x - 3.0, a.y - 3.0, a.w + 6.0, a.h + 6.0));
        ink.c.rrect_line(ring, 15.0 * ink.k, 3.0 * ink.k, alpha(t.accent, 0.16));
        ink.border(a, 12.0, t.accent);
        let lf = ink.m.label(10.0);
        let lw = ink.text(&lf, R::new(a.x + 14.0, a.y, 60.0, a.h), "PFAD", t.accent);
        let f = ink.font(Family::Mono, 14.0, Weight::Regular);
        let x = a.x + 14.0 + lw + 10.0;
        ink.field(&f, R::new(x, a.y, a.right() - 14.0 - x, a.h), e, t.text);
        return;
    }
    ink.border(a, 12.0, if hover == Some(Hit::Address) { t.muted } else { t.line_strong });
    let f = ink.m.crumb_font();
    let mut x = a.x + 14.0;
    if let Some(i) = look.address.icon {
        let col = if matches!(i, Ico::Pc) { t.accent } else { icons::colour(t, i) };
        ink.icon(Shape::Ico(i), x, a.y + (a.h - 16.0) / 2.0, 16.0, 1.8, col);
        x += 16.0;
    }
    let sep = ink.width(&f, "›");
    let chevron = |ink: &mut Ink, x: f32| ink.text(&f, R::new(x + 10.0, a.y, sep + 1.0, a.h), "›", t.muted);
    if lay.cut {
        chevron(ink, x);
        x += sep + 20.0;
        let w = ink.text(&f, R::new(x, a.y, 40.0, a.h), "…", t.muted);
        x += w;
    }
    for (i, r) in &lay.crumbs {
        chevron(ink, x);
        if hover == Some(Hit::Crumb(*i)) {
            ink.fill(R::new(r.x - 6.0, r.y, r.w + 12.0, r.h), 6.0, t.panel);
        }
        ink.text(&f, R::new(r.x, a.y, r.w, a.h), &look.address.crumbs[*i], t.text);
        x = r.right();
    }
    chevron(ink, x);
}

fn nav(ink: &mut Ink, look: &Look, lay: &Layout, hover: Option<Hit>) {
    let t = ink.t;
    ink.vline(lay.nav.right() - 1.0, lay.nav.y, lay.nav.h, t.line);
    for s in &lay.nav_seps {
        ink.fill(*s, 0.0, t.line);
    }
    let pin = ink.font(Family::Ui, 13.0, Weight::Regular);
    for (i, (row, r)) in look.nav.iter().zip(&lay.nav_rows).enumerate() {
        if r.bottom() > lay.nav.bottom() {
            break;
        }
        if row.selected {
            ink.fill(*r, 8.0, t.accent_soft);
        } else if hover == Some(Hit::Nav(i)) {
            ink.fill(*r, 8.0, t.panel);
        }
        let mut x = r.x + if row.indent { 30.0 } else { 12.0 };
        if let Some(ic) = row.icon {
            let col = match ic {
                Ico::Pc if row.selected => t.accent,
                Ico::Pc => t.muted,
                _ => icons::colour(t, ic),
            };
            ink.icon(Shape::Ico(ic), x, r.y + (r.h - 18.0) / 2.0, 18.0, 1.8, col);
            x += 18.0 + 10.0;
        }
        let f = ink.font(Family::Ui, 13.0, if row.selected { Weight::SemiBold } else { Weight::Regular });
        let right = if row.pinned { 28.0 } else { 12.0 };
        ink.text(&f, R::new(x, r.y, r.right() - right - x, r.h), &row.text, if row.holds { t.accent } else { t.text });
        if row.pinned {
            ink.text_right(&pin, R::new(r.x, r.y, r.w - 12.0, r.h), "⌖", t.line_strong);
        }
    }
}

fn status(ink: &mut Ink, look: &Look, lay: &Layout, hover: Option<Hit>) {
    let t = ink.t;
    let s = lay.status;
    ink.fill(s, 0.0, t.bg);
    ink.hline(0.0, s.y, lay.w, t.line);
    let f = ink.font(Family::Ui, 12.0, Weight::Regular);
    let mut x = s.x + 18.0;
    x += ink.text(&f, R::new(x, s.y, s.w / 2.0, s.h), &look.status.count, t.muted);
    if !look.status.selection.is_empty() {
        x += 16.0;
        x += ink.text(&f, R::new(x, s.y, 20.0, s.h), "·", t.muted) + 16.0;
        ink.text(&f, R::new(x, s.y, s.right() - x - 200.0, s.h), &look.status.selection, t.text);
    }
    let lf = ink.m.label(10.0);
    for (i, (mode, r)) in lay.status_modes.iter().enumerate() {
        let on = look.status.mode == *mode || hover == Some(Hit::StatusView(*mode));
        let text = if *mode == Mode::Details { "DETAILS" } else { "KACHELN" };
        ink.text(&lf, *r, text, if on { t.text } else { t.muted });
        if i == 0 {
            ink.text(&lf, R::new(r.right(), r.y, 40.0, r.h), " · ", t.muted);
        }
    }
}

fn content(ink: &mut Ink, look: &Look, lay: &Layout, hover: Option<Hit>) {
    let t = ink.t;
    match (&look.content, &lay.body) {
        (Content::Pc { folders, drives, notes }, Body::Pc { labels, folders: fr, drives: dr, notes: nr }) => {
            let heads = [format!("Ordner · {}", folders.len()), format!("Laufwerke und Geräte · {}", drives.len())];
            let heads: Vec<&String> = [(!folders.is_empty(), &heads[0]), (!drives.is_empty(), &heads[1])].into_iter().filter(|(on, _)| *on).map(|(_, h)| h).collect();
            let lf = ink.m.label(11.0);
            for (l, s) in labels.iter().zip(heads) {
                ink.icon(Shape::Chevron, l.x, l.y + 1.0, 12.0, 3.8, t.muted);
                ink.text(&lf, R::new(l.x + 20.0, l.y, l.w - 20.0, l.h), &s.to_uppercase(), t.muted);
            }
            let name = ink.font(Family::Ui, 14.0, Weight::SemiBold);
            let small = ink.font(Family::Ui, 12.0, Weight::Regular);
            for (i, (f, r)) in folders.iter().zip(fr).enumerate() {
                tile(ink, *r, f.selected, hover == Some(Hit::Pinned(i)));
                ink.icon(Shape::Ico(f.icon), r.x + 14.0, r.y + (r.h - 40.0) / 2.0, 40.0, 1.5, icons::colour(t, f.icon));
                let tx = r.x + 14.0 + 40.0 + 14.0;
                ink.text(&name, R::new(tx, r.y + r.h / 2.0 - 20.0, r.right() - 14.0 - tx, 20.0), &f.name, t.text);
                ink.text(&small, R::new(tx, r.y + r.h / 2.0, r.right() - 14.0 - tx, 18.0), &f.sub, t.muted);
            }
            let dname = ink.font(Family::Ui, 15.0, Weight::SemiBold);
            for (i, (d, r)) in drives.iter().zip(dr).enumerate() {
                tile(ink, *r, d.selected, hover == Some(Hit::Drive(i)));
                let col = if d.icon == Ico::System { t.accent } else { t.text };
                ink.icon(Shape::Ico(d.icon), r.x + 18.0, r.y + (r.h - 52.0) / 2.0, 52.0, 1.4, col);
                let tx = r.x + 18.0 + 52.0 + 16.0;
                let tw = r.right() - 18.0 - tx;
                ink.text(&dname, R::new(tx, r.y + 18.0, tw, 20.0), &d.name, t.text);
                let bar = R::new(tx, r.y + 18.0 + 28.0, tw, 8.0);
                ink.fill(bar, 4.0, t.panel2);
                ink.border(bar, 4.0, t.line);
                if let Some(u) = d.used {
                    let fill = R::new(bar.x, bar.y, bar.w * u.clamp(0.0, 1.0), bar.h);
                    ink.fill(fill.within(&bar), 4.0, if d.low { t.warm } else { t.accent });
                }
                ink.text(&small, R::new(tx, bar.bottom() + 8.0, tw, 20.0), &d.caption, t.muted);
            }
            let f = ink.font(Family::Ui, 13.0, Weight::Regular);
            for (n, r) in notes.iter().zip(nr) {
                ink.text(&f, *r, n, t.muted);
            }
        }
        (Content::Items(it), Body::Items { main, grid, cells, .. }) => {
            if it.items.is_empty() {
                let f = ink.font(Family::Ui, 14.0, Weight::Regular);
                ink.text_mid(&f, R::new(main.x, grid.view.y + 24.0, main.w, 24.0), &it.empty, t.muted);
            }
            let clip = grid.view;
            for ((i, r), item) in cells.iter().zip(&it.items) {
                if !r.meets(&clip) {
                    continue;
                }
                let renaming = it.rename.as_ref().filter(|(n, _)| n == i).map(|(_, f)| f);
                crate::files_draw_items::item(ink, it, item, *r, clip, hover == Some(Hit::Item(*i)), renaming);
            }
            scrollbar(ink, it, grid);
        }
        (Content::Lines { title, lines }, Body::Lines { title: tr, lines: lr, .. }) => {
            let f = ink.font(Family::Display, 18.0, Weight::SemiBold);
            ink.text(&f, *tr, title, t.text);
            let lf = ink.font(Family::Mono, 12.0, Weight::Regular);
            for (s, r) in lines.iter().zip(lr) {
                ink.text(&lf, *r, s, t.muted);
            }
        }
        _ => {}
    }
}

/// The details list's column heads, over the rows scrolled under them (the sorted one marked ▴ or ▾).
fn head(ink: &mut Ink, look: &Look, lay: &Layout, hover: Option<Hit>) {
    let (Content::Items(it), Body::Items { head: Some((row, cols)), main, .. }) = (&look.content, &lay.body) else { return };
    let t = ink.t;
    ink.fill(R::new(main.x, main.y, main.w, row.bottom() + 4.0 - main.y), 0.0, t.bg);
    ink.hline(row.x, row.bottom() - 1.0, row.w, t.line);
    let lf = ink.m.label(11.0);
    let names = ["Name", "Änderungsdatum", "Typ", "Größe"];
    for (i, r) in cols.iter().enumerate() {
        let mark = if it.sort as usize == i { if it.descending { " ▾" } else { " ▴" } } else { "" };
        let s = format!("{}{mark}", names[i]).to_uppercase();
        let col = if hover == Some(Hit::Column(crate::files_look::Col::ALL[i])) { t.text } else { t.muted };
        if i == 3 {
            ink.text_right(&lf, *r, &s, col);
        } else {
            ink.text(&lf, *r, &s, col);
        }
    }
}

/// A tile of Main.dc.html: line border, panel at 70 %, radius 14; the border turns accent under the pointer, and
/// a selected tile is accent-soft as a selected row is.
fn tile(ink: &mut Ink, r: R, selected: bool, hover: bool) {
    let t = ink.t;
    ink.fill(r, 14.0, if selected { t.accent_soft } else { alpha(t.panel, 0.7) });
    ink.border(r, 14.0, if hover || selected { t.accent } else { t.line });
}

/// A thin bar at the content's right edge while not everything fits (not drawn on the boards: Explorer's own).
fn scrollbar(ink: &mut Ink, it: &Items, grid: &crate::files_layout_body::Grid) {
    if let Some(r) = grid.thumb(it.total, it.scroll) {
        let col = ink.t.line_strong;
        ink.fill(r, 2.0, col);
    }
}
