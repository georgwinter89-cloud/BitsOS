//! Wave 60: a file view window's elements, topmost first: each floating panel's image over its glass and shadows
//! (the submenu, the menu, the properties, the copy window, its note), then the window's content image, dimmed
//! while the copy window waits for an answer (Kopieren.dc.html: opacity .55). Each image is drawn again only when
//! what it shows changes; the pointer over a menu redraws that menu alone. Wave 61: the BitsOS look's windows are
//! put together the same way (`files_compose`), with their own panels and drawings (files_bits_render).

use crate::canvas::Canvas;
use crate::deco::{hud, image_a};
use crate::files_draw_float as fl;
use crate::files_layout::{Layout, Metrics, R, layout};
use crate::files_look::{CardLook, CopyLook, Hit, Look, MenuLook, PickLook};
use crate::library::Icon;
use crate::files_page::Cached;
use crate::header::px_rect;
use crate::layout::Rect;
use crate::render::{CompElement, CompRenderer};
use crate::state::App;

/// One floating panel and what it shows.
#[derive(Clone, Debug, PartialEq)]
enum Float {
    Menu(usize, MenuLook, Option<Hit>),
    Props(CardLook, Option<Hit>),
    Copy(Box<CopyLook>, Option<Hit>),
    Note(Vec<String>),
    /// Wave 63: "Anderes Programm wählen …" with its rows' icons.
    Pick(Box<PickLook>, Option<Hit>, Vec<Icon>),
}

/// A look's window images: the content's and each floating panel's (by its slot), each with what it was drawn from.
pub struct Cache<F, M> {
    main: Cached<(M, (i32, i32), u64)>,
    floats: Vec<Cached<(F, R, u64)>>,
}

impl<F, M> Default for Cache<F, M> {
    fn default() -> Self {
        Cache { main: None, floats: Vec::new() }
    }
}

#[derive(Default)]
pub struct Images {
    win: Cache<Float, Box<Look>>,
    /// Wave 61: a window of the BitsOS look keeps its images here (dropped with the window like these).
    pub bits: Cache<crate::files_bits_render::Float, Box<crate::files_bits_look::BitsLook>>,
    /// Wave 62: a file dialog's foot and panels.
    pub dialog: Cache<crate::files_dialog_draw::DFloat, Box<crate::files_dialog_look::DialogLook>>,
}

/// The effect names of the five panels (each window's own by its pid, `fx::plan::panel_of`).
pub const NAMES: [&str; 5] = ["files.submenu", "files.menu", "files.props", "files.copy", "files.note"];
const COPY: usize = 3;
pub const NOTE: usize = 4;
/// "Anderes Programm wählen …"'s slot and effect name in both looks (after the BitsOS look's completion, 5).
pub const PICK: usize = 6;
pub const PICK_NAME: &str = "files.pick";

/// One floating panel of a look: its image's slot and effect name, what it shows, where (design px), its radius,
/// its brackets, its shadow's glow, and whether it is glass alone (Kopieren.dc.html's note: no shadow).
pub struct Panel<F> {
    pub slot: usize,
    pub name: &'static str,
    pub what: F,
    pub r: R,
    pub radius: f32,
    pub hud: bool,
    pub glow: bool,
    pub glass: bool,
}

/// What a look's window is drawn from: whose window (`pid`), where (`c`, logical px), the look's numbers, its
/// panels topmost first, its content (the image's key) and whether the content is dimmed (a question waits).
pub struct Window<'a, F, M> {
    pub pid: u32,
    pub c: Rect,
    pub m: &'a Metrics,
    pub panels: Vec<Panel<F>>,
    pub main: M,
    pub dim: bool,
}

fn is_float(h: Hit) -> bool {
    matches!(h, Hit::Menu(..) | Hit::Choice(_) | Hit::ForAll | Hit::Button(_) | Hit::PropsClose | Hit::Panel | Hit::Pick(_))
}

/// The look without what floats (the content image's key).
fn main_part(l: &Look) -> Look {
    Look { menus: Vec::new(), props: None, copy: None, note: None, pick: None, hover: l.hover.filter(|h| !is_float(*h)), ..l.clone() }
}

/// "Anderes Programm wählen …"'s panel of either look, topmost: it is modal.
pub fn pick_panel<F>(what: F, r: R) -> Panel<F> {
    Panel { slot: PICK, name: PICK_NAME, what, r, radius: 22.0, hud: true, glow: true, glass: false }
}

/// The floating panels topmost first.
fn floats(l: &Look, lay: &Layout, icons: Vec<Icon>) -> Vec<Panel<Float>> {
    let hover = l.hover;
    let mut out = Vec::new();
    if let (Some(p), Some(b)) = (&l.pick, &lay.floats.pick) {
        out.push(pick_panel(Float::Pick(Box::new(p.clone()), hover.filter(|h| matches!(h, Hit::Pick(_))), icons), b.r));
    }
    let panel = |slot: usize, what, r, radius, hud| Panel { slot, name: NAMES[slot], what, r, radius, hud, glow: slot == COPY, glass: slot == NOTE };
    for (level, (m, b)) in l.menus.iter().zip(&lay.floats.menus).enumerate().rev() {
        let hv = hover.filter(|h| matches!(h, Hit::Menu(lv, _) if *lv == level));
        out.push(panel(if level == 1 { 0 } else { 1 }, Float::Menu(level, m.clone(), hv), b.r, 14.0, level == 0));
    }
    if let (Some(p), Some(b)) = (&l.props, &lay.floats.props) {
        out.push(panel(2, Float::Props(p.clone(), hover.filter(|h| *h == Hit::PropsClose)), b.r, 22.0, true));
    }
    if let (Some(c), Some(b)) = (&l.copy, &lay.floats.copy) {
        let hv = hover.filter(|h| matches!(h, Hit::Choice(_) | Hit::ForAll | Hit::Button(_)));
        out.push(panel(COPY, Float::Copy(Box::new(c.clone()), hv), b.r, 22.0, true));
    }
    if let Some((r, lines)) = &lay.floats.note {
        out.push(panel(NOTE, Float::Note(lines.clone()), *r, 14.0, false));
    }
    out
}

impl App {
    /// File view `pid`'s window content at `c` (logical px); a file dialog's foot and panels under and over its
    /// view (wave 62: the view's look is as high as the process left it above the foot).
    pub fn files_elements<R2: CompRenderer>(&mut self, renderer: &mut R2, pid: u32, c: Rect) -> Vec<CompElement<R2>> {
        let Some(dl) = self.files_dialog_look(pid) else { return self.files_view_elements(renderer, pid, c) };
        let view_h = self.files.conns.get(&pid).and_then(|k| k.look.as_ref().map(|l| l.size.1).or(k.bits.as_ref().map(|l| l.size.1))).unwrap_or(c.h).min(c.h);
        let mut out = self.files_dialog_elements(renderer, pid, c, view_h, dl);
        out.extend(self.files_view_elements(renderer, pid, Rect { h: view_h, ..c }));
        out
    }

    fn files_view_elements<R2: CompRenderer>(&mut self, renderer: &mut R2, pid: u32, c: Rect) -> Vec<CompElement<R2>> {
        let t = self.theme.clone();
        if let Some(look) = self.files_bits_look(pid) {
            return self.files_bits_elements(renderer, pid, c, look);
        }
        let Some(look) = self.files_look(pid) else {
            // The process has not sent its first look yet: the window's ground alone.
            let mut one = Canvas::new(1, 1);
            one.clear(t.bg);
            let buf = one.into_buffer();
            return image_a(renderer, &buf, c, (1, 1), t.scale, 1.0).into_iter().collect();
        };
        let m = Metrics::new(&look.geo);
        let lay = layout(&look, &m);
        let icons = self.pick_icons(look.pick.as_ref());
        let pics = self.files_pics(pid);
        let win = Window { pid, c, m: &m, panels: floats(&look, &lay, icons), main: Box::new(main_part(&look)), dim: look.dim };
        self.files_compose(
            renderer,
            win,
            |i| &mut i.win,
            |f, r| match f {
                Float::Menu(level, ml, hv) => fl::menu(ml, &lay.floats.menus[*level], *level, *hv, &t, &m),
                Float::Props(cl, hv) => fl::props(cl, lay.floats.props.as_ref().expect("props laid out"), *hv, &t, &m),
                Float::Copy(cl, hv) => fl::copy(cl, lay.floats.copy.as_ref().expect("copy laid out"), *hv, &pics, &t, &m),
                Float::Note(lines) => fl::note(lines, r, &t, &m),
                Float::Pick(pl, hv, icons) => fl::pick(pl, lay.floats.pick.as_ref().expect("pick laid out"), *hv, icons, &t, &m),
            },
            |main, size| crate::files_draw::draw(main, &lay, &t, &m, &pics, size),
        )
    }

    /// Both looks' windows alike: each panel's image (drawn again only when what it shows changes) right over its
    /// glass and shadows, topmost first, then the content's image, dimmed to .55 while a question waits
    /// (Kopieren.dc.html). `images` picks the look's cache of the window's images; `float` and `main` draw them.
    pub(crate) fn files_compose<R2: CompRenderer, F: Clone + PartialEq, M: PartialEq>(
        &mut self,
        renderer: &mut R2,
        win: Window<'_, F, M>,
        images: fn(&mut Images) -> &mut Cache<F, M>,
        float: impl Fn(&F, R) -> Canvas,
        main: impl Fn(&M, (i32, i32)) -> Canvas,
    ) -> Vec<CompElement<R2>> {
        let (pid, c, m) = (win.pid, win.c, win.m);
        let t = self.theme.clone();
        let p = px_rect(c, t.scale);
        let seq = self.theme_gen;
        let (k, scale) = (m.geo.board as f32, t.scale as f32);
        let mut out = Vec::new();
        let imgs = images(self.files.images.entry(pid).or_default());
        for pn in win.panels {
            if imgs.floats.len() <= pn.slot {
                imgs.floats.resize_with(pn.slot + 1, || None);
            }
            let key = (pn.what, pn.r, seq);
            let cached = &mut imgs.floats[pn.slot];
            if cached.as_ref().is_none_or(|(kk, _)| *kk != key) {
                let canvas = float(&key.0, pn.r);
                *cached = Some((key, canvas.into_buffer()));
            }
            let margin = if pn.hud { hud::BRACKET_OUT } else { 1.0 };
            let b = fl::placed(pn.r, margin, m);
            let at = |v: f32| (v / scale).round() as i32;
            let rect = Rect { x: c.x + at(b.x), y: c.y + at(b.y), w: at(b.w), h: at(b.h) };
            let px = (b.w.ceil() as i32, b.h.ceil() as i32);
            if let Some((_, buf)) = &imgs.floats[pn.slot]
                && let Some(e) = image_a(renderer, buf, rect, px, t.scale, 1.0)
            {
                out.push((Some(e), None));
            }
            let r = pn.r;
            let pr = Rect { x: c.x + at(r.x * k), y: c.y + at(r.y * k), w: at(r.w * k), h: at(r.h * k) };
            out.push((None, Some((pn.name, pr, pn.radius * k, pn.glow, pn.glass))));
        }
        // Each panel's glass and shadows right under its image (the list is topmost first).
        let mut elements = Vec::new();
        for (img, panel) in out {
            if let Some(e) = img {
                elements.push(e);
            }
            if let Some((name, pr, radius, glow, glass)) = panel {
                let mut fx = Vec::new();
                if glass {
                    crate::fx::plan::glass_of(self, (name, pid as u64), pr, radius, &mut fx);
                } else {
                    let shadow = t.shadow_lifted;
                    crate::fx::plan::panel_of(self, (name, pid as u64), pr, radius, &shadow, glow, &mut fx);
                }
                elements.extend(fx.into_iter().map(CompElement::from));
            }
        }
        let imgs = images(self.files.images.entry(pid).or_default());
        let key = (win.main, (p.w, p.h), seq);
        if imgs.main.as_ref().is_none_or(|(kk, _)| *kk != key) {
            let canvas = main(&key.0, (p.w, p.h));
            imgs.main = Some((key, canvas.into_buffer()));
        }
        if let Some((_, buf)) = &imgs.main {
            let a = if win.dim { 0.55 } else { 1.0 };
            elements.extend(image_a(renderer, buf, c, (p.w, p.h), t.scale, a));
        }
        elements
    }
}
