//! The chrome's place in the frame (WY-5): one cached image per bar (`chrome_draw`), the start page, the
//! address suggestions and the notice; each is redrawn only when its look changes. The start animation only
//! changes the images' alpha and offset (`anim`). DS-2: the wallpaper under everything (`wallpaper`) and Claude's
//! ring as small sprites of their own, so a busy ring (10 steps a second at most) redraws only itself. DS-3: the
//! Bühne preset (`buehne` geometry, `scene` images) replaces the bars when theme.layout.preset is buehne. DS-5: the boot
//! scene (`boot`) lies over everything at the start until the desktop is ready.

pub mod boot;
mod boot_art;
mod boot_draw;
mod boot_model;
mod boot_ring;
pub mod boot_still;
#[cfg(test)]
mod boot_tests;
pub mod buehne;
pub mod scene;
pub mod wallpaper;

use smithay::backend::renderer::element::memory::MemoryRenderBuffer;

use crate::chrome::{self, Chrome, Part};
use crate::chrome_draw::{self as draw, FavLook, ListLook, RingLook, STATUS_GLOW, SideLook, StatusLook, SuggestLook, TopLook};
use crate::deco::image_a;
use crate::desk::Spot;
use crate::fx::plan as fx;
use crate::header::px_rect;
use crate::layout::Rect;
use crate::render::{CompElement, CompRenderer};
use crate::start_draw::{self, StartLook};
use crate::state::App;

#[derive(Default)]
pub struct Images {
    top: Option<(TopLook, MemoryRenderBuffer)>,
    favs: Option<(FavLook, MemoryRenderBuffer)>,
    list: Option<(ListLook, MemoryRenderBuffer)>,
    side: Option<(SideLook, MemoryRenderBuffer)>,
    status: Option<(StatusLook, MemoryRenderBuffer)>,
    start: Option<(StartLook, MemoryRenderBuffer)>,
    start_blocks: Option<(StartLook, MemoryRenderBuffer)>,
    start_hover: Option<(StartLook, MemoryRenderBuffer)>,
    suggest: Option<(SuggestLook, MemoryRenderBuffer)>,
    notice: Option<((String, Rect, u64), MemoryRenderBuffer)>,
    top_ring: Option<(RingLook, MemoryRenderBuffer)>,
    side_ring: Option<(RingLook, MemoryRenderBuffer)>,
    /// Read by `wallpaper::elements` (render.rs draws it under every layer).
    pub(crate) wallpaper: Option<(wallpaper::Key, MemoryRenderBuffer)>,
    pub(crate) buehne: scene::Images,
    /// DS-5: the boot scene over the desktop at the start (`boot`).
    pub(crate) boot: boot::Boot,
}

/// The cached image for `look`, drawn again when the look differs.
fn cached<'a, L: PartialEq + Clone>(
    slot: &'a mut Option<(L, MemoryRenderBuffer)>,
    look: &L,
    draw: impl FnOnce(&L) -> crate::canvas::Canvas,
) -> &'a MemoryRenderBuffer {
    if slot.as_ref().is_none_or(|(l, _)| l != look) {
        *slot = Some((look.clone(), draw(look).into_buffer()));
    }
    &slot.as_ref().unwrap().1
}

impl App {
    /// The output in logical pixels.
    pub fn area_full(&self) -> Rect {
        let g = self.space.output_geometry(&self.output).expect("the output is mapped with a mode in App::new and never unmapped");
        Rect { x: g.loc.x, y: g.loc.y, w: g.size.w, h: g.size.h }
    }

    pub fn chrome(&self) -> Chrome {
        if let Some(b) = self.buehne() {
            return b.chrome();
        }
        let inputs = chrome::Inputs {
            size: (self.area_full().w, self.area_full().h),
            favourites: self.fav_shows().into_iter().map(|f| chrome::FavItem { label: f.label, icon: f.icon.is_some() }).collect(),
            workspaces: self.ws_count(),
            minimized: self.ws.minimized.len(),
            reveal: self.desk.reveal.shown,
            tv: self.tv_label(),
        };
        chrome::layout(&self.theme, &inputs)
    }

    /// Something the chrome shows changed: a frame (the looks decide what is redrawn).
    pub fn chrome_dirty(&mut self) {
        self.needs_frame = true;
        self.buehne_work_sync();
    }

    /// The field being edited: the top bar's, or the tile's own bar.
    pub fn edit_field(&self) -> Rect {
        match self.desk.edit.as_ref().and_then(|e| e.tile) {
            Some(t) => self
                .ws
                .tile_frames(self.area(), self.theme.gap)
                .get(t)
                .map(|f| crate::header::tile_address_rect(*f, &self.theme))
                .unwrap_or_else(|| self.chrome().address),
            None => self.chrome().address,
        }
    }

    pub fn start_page(&self) -> crate::start::Page {
        let blocks = start_draw::blocks(&self.status.blocks, self.status.cpus).len();
        crate::start::layout(self.chrome().work, self.desk.favourites.len(), self.session.recent.len().max(1), blocks)
    }

    fn start_look(&self, theme: u64) -> StartLook {
        let secs = if self.status.fixed { crate::status::FIXED_SECS } else { crate::status::epoch_secs() };
        let now = crate::status::tm_of(secs, self.status.fixed);
        let (date, greet) = crate::status::date_and_greeting(&now);
        let restore = self.session.saved.as_ref().filter(|_| self.session.offered).map(|s| {
            let (tiles, tabs) = s.counts();
            let name = s.spaces.get(s.active).map_or("", |sp| sp.name.as_str());
            let when = crate::status::when_text(&crate::status::tm_of(s.when, self.status.fixed), &now);
            format!("{name} · {} · {when}", crate::desk::summary(tiles, tabs).replace(" · ", ", "))
        });
        let favs = self.desk.favourites.iter().map(|a| (crate::suggest::short_name(a), a.clone())).collect();
        let recent = self
            .session
            .recent
            .iter()
            .map(|r| {
                let when = crate::status::when_text(&crate::status::tm_of(r.when, self.status.fixed), &now);
                (crate::session::kind(&r.addr).to_string(), self.recent_name(&r.addr), when)
            })
            .collect();
        let hover = match self.desk.hover {
            Some(Spot::Start(p)) => Some(p),
            _ => None,
        };
        StartLook {
            work: self.chrome().work,
            page: self.start_page(),
            theme,
            date,
            greet: greet.to_string(),
            restore,
            favs,
            recent,
            blocks: start_draw::blocks(&self.status.blocks, self.status.cpus),
            hover,
        }
    }
}

/// Places a cached chrome image at `r` moved by `dy`, faded by `alpha`.
fn put<R: CompRenderer>(renderer: &mut R, buf: &MemoryRenderBuffer, r: Rect, dy: f32, s: f64, alpha: f32, out: &mut Vec<CompElement<R>>) {
    let moved = Rect { y: r.y + dy.round() as i32, ..r };
    let p = px_rect(r, s);
    out.extend(image_a(renderer, buf, moved, (p.w, p.h), s, alpha));
}

/// Where the notice line with `text` lies: under the address bar, as wide as its text, at most as the bar (its
/// drawing and a click on a program's notification both take it from here).
pub fn notice_rect(ch: &Chrome, t: &crate::theme::Theme, text: &str) -> Rect {
    let a = ch.address;
    let f = draw::font(t, 13.0, crate::text::Weight::Regular);
    let w = (chrome::logical_width(&f, text, t.scale) + 24).min(a.w);
    Rect { x: a.x, y: a.y + a.h + 8, w, h: 30 }
}

/// The notice and the address suggestions, topmost first: they lie over everything, floating windows too (WY-5c).
/// `held` gets the notice card while the animation set draws its way in (`animset::app::holds`).
pub fn over<R: CompRenderer>(app: &mut App, renderer: &mut R, held: &mut Vec<crate::render::Hidden<R>>) -> Vec<CompElement<R>> {
    let t = app.theme.clone();
    let s = t.scale;
    let now = crate::pacer::now();
    app.anim.first_frame(now);
    let (alpha, _) = app.anim.chrome(now, &t);
    let tg = app.theme_gen;
    let ch = app.chrome();
    // A (12.11.): the question about closing a workspace lies over everything else.
    let mut out = app.ws_ask_elements(renderer);
    // PE-1: a program's error card.
    out.extend(app.prog_note_elements(renderer));
    // C (12.11.): the list of minimised windows behind "+N", over the stage.
    out.extend(app.min_list_elements(renderer));
    // Wave 70 (TB): the TV item's list of free times, or its tooltip.
    out.extend(app.tv_elements(renderer));
    // DB4: the habit hint with its "Rückgängig".
    out.extend(app.habit_hint_elements(renderer));
    // VB-1: the confirmation card.
    out.extend(app.confirm_elements(renderer));
    let put = |renderer: &mut R, buf: &MemoryRenderBuffer, r: Rect, dy: f32, out: &mut Vec<CompElement<R>>| {
        put(renderer, buf, r, dy, s, alpha, out)
    };
    if let Some(text) = app.desk.notice.as_ref().map(|n| n.text.clone()) {
        let r = notice_rect(&ch, &t, &text);
        // AS-1: the set's notice event over its card (drawing the card itself while it comes in).
        let card = crate::animset::app::px(app, r);
        let set = crate::animset::app::notice(app, Some((card, &text)));
        let buf = cached(&mut app.images.notice, &(text.clone(), r, tg), |(tx, r, _)| draw::notice(tx, *r, &t));
        match set {
            Some(e) if crate::animset::app::holds(&e) => {
                let mut card = Vec::new();
                put(renderer, buf, r, 0.0, &mut card);
                held.push(crate::render::Hidden { key: e.key, elements: card });
                out.push(e.into());
            }
            set => {
                out.extend(set.map(CompElement::from));
                put(renderer, buf, r, 0.0, &mut out);
            }
        }
    } else {
        out.extend(crate::animset::app::notice(app, None).map(CompElement::from));
    }
    if let Some(e) = app.desk.edit.clone() {
        let items = app.suggestions();
        if !items.is_empty() {
            let (frame, rows) = crate::suggest::layout(&items, app.edit_field(), app.area_full().h - 8);
            let hv = match app.desk.hover {
                Some(Spot::Suggest(i)) => Some(i),
                _ => None,
            };
            let look = SuggestLook { frame, rows, items, pick: e.pick, hover: hv, theme: tg };
            let buf = cached(&mut app.images.suggest, &look, |l| draw::suggest(l, &t));
            put(renderer, buf, frame, 0.0, &mut out);
        }
    }
    out
}

/// The bars and the start page, topmost first. They lie below floating windows (WY-5c) and above the tiles; the
/// tiles never reach under a docked bar, a revealed one lies over them.
pub fn elements<R: CompRenderer>(app: &mut App, renderer: &mut R) -> Vec<CompElement<R>> {
    if let Some(b) = app.buehne() {
        // The classic bars' images are not drawn: let them go (a switch back draws them again).
        let im = &mut app.images;
        (im.top, im.favs, im.list, im.side, im.status, im.side_ring) = (None, None, None, None, None, None);
        return scene::elements(app, renderer, &b);
    }
    let t = app.theme.clone();
    let s = t.scale;
    let now = crate::pacer::now();
    let (alpha, glide) = app.anim.chrome(now, &t);
    let tg = app.theme_gen;
    let ch = app.chrome();
    let hover = match app.bar_hover() {
        Some(Spot::Chrome(p)) => Some(p),
        _ => None,
    };
    let mut out = Vec::new();
    let put = |renderer: &mut R, buf: &MemoryRenderBuffer, r: Rect, dy: f32, out: &mut Vec<CompElement<R>>| {
        put(renderer, buf, r, dy, s, alpha, out)
    };
    let edit_top = app.desk.edit.as_ref().filter(|e| e.tile.is_none());
    let look = TopLook {
        chrome: ch.clone(),
        theme: tg,
        text: match edit_top {
            Some(e) => e.text.clone(),
            None if t.layout.address_top => app.shown_address().unwrap_or_default(),
            None => String::new(),
        },
        cursor: edit_top.map(|e| e.before().to_string()),
        hover,
        context: None,
        library: app.lib.open,
        tv: app.tv_shown().map(|s| (s, app.tv.list_open)),
    };
    // AS-1: the ring's dash and core are the animation set's where it draws the ring, else the still look's.
    let ring = app.desk.ring;
    let core = crate::animset::app::drawer(app, crate::animset::Part::RingTop).is_none();
    let rl = RingLook { rect: ch.ring, ring, core, size: draw::TOP_RING, theme: tg };
    out.extend(crate::animset::parts::ring(app, crate::animset::Part::RingTop, ch.ring, draw::TOP_RING, -glide).map(CompElement::from));
    let rbuf = cached(&mut app.images.top_ring, &rl, |l| draw::ring_sprite(l, &t));
    put(renderer, rbuf, ch.ring, -glide, &mut out);
    let buf = cached(&mut app.images.top, &look, |l| draw::top(l, &t));
    put(renderer, buf, ch.top, -glide, &mut out);
    out.extend(fx::bar(app, "bar-top", ch.top).map(CompElement::from));
    if let Some(bar) = ch.favs {
        let fh = match hover {
            Some(Part::Fav(i)) => Some(i),
            _ => None,
        };
        let look = FavLook { chrome: ch.clone(), theme: tg, items: app.fav_shows(), hover: fh };
        let buf = cached(&mut app.images.favs, &look, |l| draw::favs(l, &t));
        put(renderer, buf, bar, -glide, &mut out);
    }
    if let Some(r) = ch.status {
        let look = StatusLook { rect: r, theme: tg, blocks: app.status.blocks.clone(), clock: app.status.clock.clone(), grant: app.install_marker() };
        let buf = cached(&mut app.images.status, &look, |l| draw::status(l, &t));
        put(renderer, buf, Rect { y: r.y - STATUS_GLOW, h: r.h + STATUS_GLOW, ..r }, glide, &mut out);
    }
    // A revealed bar lies over the tiles: it comes before (above) the start page and the tiles.
    if let Some(r) = ch.side {
        let rr = draw::side_ring_rect(r);
        out.extend(crate::animset::parts::ring(app, crate::animset::Part::RingSide, rr, draw::SIDE_RING, 0.0).map(CompElement::from));
        let core = crate::animset::app::drawer(app, crate::animset::Part::RingSide).is_none();
        let rl = RingLook { rect: rr, ring, core, size: draw::SIDE_RING, theme: tg };
        let rbuf = cached(&mut app.images.side_ring, &rl, |l| draw::ring_sprite(l, &t));
        put(renderer, rbuf, rr, 0.0, &mut out);
        let conv = app.assist_look();
        let a = &app.assist;
        let (name, word) = if conv.is_some() { (a.name.clone(), a.phase.word()) } else { (app.desk.claude_name.clone(), ring.word()) };
        let menu = conv.as_ref().and_then(|_| app.assist_menu_look());
        let a = &app.assist;
        let look = SideLook { rect: r, theme: tg, name, ring, solid: !ch.side_docked, word, notice: a.notice.clone(), tool: a.tool.clone(), conv, menu };
        let buf = cached(&mut app.images.side, &look, |l| draw::side(l, &t));
        put(renderer, buf, r, 0.0, &mut out);
        out.extend(fx::bar(app, "bar-side", r).map(CompElement::from));
    }
    if !ch.list_shown {
        app.images.list = None;
    }
    let entries = (0..app.ws_count())
        .map(|i| {
            let (tiles, tabs) = app.ws_counts(i);
            (app.desk.names[i].clone(), crate::desk::summary(tiles, tabs))
        })
        .collect();
    if ch.list_shown {
        let minimized = app.ws.minimized.iter().map(|m| crate::minimize::label(&m.win)).collect();
        let closable = (0..app.ws_count()).map(|i| app.ws_closable(i)).collect();
        let more_open = app.desk.min_list.open;
        let kinds = app.desk.kinds.clone();
        let look = ListLook { chrome: ch.clone(), theme: tg, entries, kinds, minimized, active: app.desk.active, hover, closable, more_open, home_lit: app.start_shown() };
        let buf = cached(&mut app.images.list, &look, |l| draw::list(l, &t));
        put(renderer, buf, ch.list, 0.0, &mut out);
        out.extend(fx::bar(app, "bar-list", ch.list).map(CompElement::from));
    }
    if app.start_shown() {
        start_page(app, renderer, ch.work, alpha, &mut out);
    }
    out
}

/// The start page's images, topmost first: the part under the pointer, the blocks, the page.
fn start_page<R: CompRenderer>(app: &mut App, renderer: &mut R, work: Rect, alpha: f32, out: &mut Vec<CompElement<R>>) {
    let t = app.theme.clone();
    let look = app.start_look(app.theme_gen);
    if let Some(r) = start_draw::hover_rect(&look) {
        let buf = cached(&mut app.images.start_hover, &start_draw::hover_look(&look), |l| start_draw::draw_hover(l, &t, r));
        put(renderer, buf, r, 0.0, t.scale, alpha, out);
    }
    if let Some(r) = start_draw::blocks_rect(&look) {
        let buf = cached(&mut app.images.start_blocks, &start_draw::blocks_look(&look), |l| start_draw::draw_blocks(l, &t, r));
        put(renderer, buf, r, 0.0, t.scale, alpha, out);
    }
    let buf = cached(&mut app.images.start, &start_draw::base_look(&look), |l| start_draw::draw(l, &t));
    put(renderer, buf, work, 0.0, t.scale, alpha, out);
}
