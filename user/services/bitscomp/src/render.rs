//! Composition on the GPU: GLES draws every frame straight into the screen's scanout windows (`render_gl`,
//! `backend::scanout`). The element building is written against `CompRenderer`, whose one implementation is
//! Smithay's `GlesRenderer`; screenshots, Durchblick's picture and the bench read the frame on the screen back on
//! request only (`Picture::pixels` after `Composer::sync_pixels`).

use std::time::{Duration, Instant};

use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::solid::SolidColorRenderElement;
use smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement;
use smithay::backend::renderer::element::utils::CropRenderElement;
use smithay::backend::renderer::element::{
    AsRenderElements, RenderElementStates, default_primary_scanout_output_compare, render_elements,
};
use smithay::backend::allocator::{Buffer as _, Format};
use smithay::backend::renderer::{Color32F, ImportAll, ImportDma, ImportMem, Renderer, RendererSuper, Texture};
use smithay::desktop::utils::{
    OutputPresentationFeedback, surface_presentation_feedback_flags_from_states, surface_primary_scanout_output,
    update_surface_primary_scanout_output,
};
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::utils::{Logical, Monotonic, Physical, Rectangle, Scale, Time};
use smithay::wayland::presentation::Refresh;

use crate::backend::scanout::{Aim, Windows};
use crate::win::Window;

use crate::deco;
use crate::layout::Placement;
use crate::state::App;

/// What bitscomp needs of a renderer: Smithay's import traits for client buffers and its own images, the scanout
/// windows as its targets, the effects' shaders, and a read of the frame on the screen (XRGB8888, fb0's format).
pub trait CompRenderer: Renderer<TextureId = Self::Tex> + ImportAll + ImportDma + ImportMem + Sized + 'static {
    type Tex: Texture + Clone + Send + 'static;
    /// The picture one frame is drawn into.
    type Target;
    /// For `ctl stats` and the start line.
    const NAME: &'static str;
    /// The renderer with its effect shaders compiled (a shader that does not compile is an error).
    fn create() -> Result<Self, String>;
    fn target(&mut self, w: i32, h: i32) -> Result<Self::Target, String>;
    /// Draws `elements` (topmost first) into `target`; the damaged rectangles (empty when nothing changed) and
    /// the element states for presentation feedback.
    fn draw(
        &mut self,
        target: &mut Self::Target,
        tracker: &mut OutputDamageTracker,
        elements: &[CompElement<Self>],
        clear: Color32F,
    ) -> Result<(Vec<Rectangle<i32, Physical>>, RenderElementStates), String>;
    fn target_size(target: &Self::Target) -> (i32, i32);
    /// The rows `sync_pixels` read last, `stride` u32 apart (stride >= width).
    fn pixels(target: &Self::Target) -> (&[u32], usize);
    /// After each frame: textures no element uses any more.
    fn cleanup(&mut self);
    /// WY-21: why the GPU behind this renderer is gone, once it says so (a robust GL context's reset).
    fn reset_status(&mut self) -> Option<String>;
    /// WY-16: the last frame's GPU work is over (client buffers may go back); asked without waiting.
    fn gpu_idle(target: &mut Self::Target) -> bool;
    /// WY-17: takes fbdev's two windows as the render targets (`backend::scanout`): every frame goes straight there.
    /// Why not, and nothing changed.
    fn adopt_scanout(&mut self, target: &mut Self::Target, windows: Windows) -> Result<(), String>;
    /// WY-17, before a frame: the window it goes to. False: this picture has no windows (yet, or any more).
    fn aim(target: &mut Self::Target, aim: Aim) -> bool;
    /// WY-17: the frame on the screen into `pixels` (`ctl shot`, Durchblick's picture, the bench).
    fn sync_pixels(&mut self, target: &mut Self::Target);
    /// WY-19, before a frame's draw: what its effects need beforehand (blurs, snapshots, the pictures of the set's
    /// plays), in frame order; `hidden` are the windows the set draws in this frame (`Hidden`).
    fn fx_prepare(&mut self, target: &mut Self::Target, elements: &[CompElement<Self>], hidden: &[Hidden<Self>], scale: Scale<f64>);
    /// AS-1: compiles every program of an animation set once, before a frame uses it. Err: why the set is refused
    /// (the compiler's first line).
    fn set_compile(&mut self, set: &crate::animset::load::Set) -> Result<(), String>;
    /// WY-19: one effect into the frame under way.
    fn fx_draw(
        frame: &mut <Self as RendererSuper>::Frame<'_, '_>,
        fx: &crate::fx::FxElement,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
    ) -> Result<(), <Self as RendererSuper>::Error>;
    /// WY-19: for `ctl fx`.
    fn fx_report(&self) -> String;
}

render_elements! {
    pub CompElement<R> where R: CompRenderer;
    Surface=WaylandSurfaceRenderElement<R>,
    Crop=CropRenderElement<WaylandSurfaceRenderElement<R>>,
    Solid=SolidColorRenderElement,
    Memory=MemoryRenderBufferRenderElement<R>,
    Fx=crate::fx::FxElement,
}

impl<R: CompRenderer> CompElement<R> {
    /// An animation set's element: never part of a blur under glass or of another element's picture.
    pub fn is_set(&self) -> bool {
        matches!(self, CompElement::Fx(f) if matches!(f.kind, crate::fx::Kind::Set(_)))
    }
}

/// AS-1: a window under its open event: its own elements are held out of the frame and drawn into the picture the set
/// shows it with (`u_win`, the rect of `Tex::Hidden`); the set element at its place has the key `key`.
pub struct Hidden<R: CompRenderer> {
    pub key: crate::fx::Key,
    pub elements: Vec<CompElement<R>>,
}

/// The frame on the screen as screenshots, Durchblick and the bench read it (after `Composer::sync_pixels`).
pub trait Picture {
    fn size(&self) -> (i32, i32);
    /// XRGB8888 rows `stride` u32 apart.
    fn pixels(&self) -> (&[u32], usize);
    fn renderer(&self) -> &'static str;
}

pub struct Compositor<R: CompRenderer> {
    pub renderer: R,
    target: R::Target,
    damage: OutputDamageTracker,
    seq: u64,
    /// A mode a new compositor could not be made for yet: tried again with a backoff, said once per mode.
    retry: Option<Retry>,
    /// Since when frames fail to draw (said once; cleared, and said, by the next frame that draws).
    draw_failed: Option<u64>,
}

/// WY-14 fixer: a failed rebuild for a new mode is retried (1 s, doubling to 30 s), not latched until the next mode.
struct Retry {
    mode: (i32, i32),
    next: Instant,
    delay: Duration,
    tries: u32,
}

const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);

impl<R: CompRenderer> Picture for Compositor<R> {
    fn size(&self) -> (i32, i32) {
        R::target_size(&self.target)
    }
    fn pixels(&self) -> (&[u32], usize) {
        R::pixels(&self.target)
    }
    fn renderer(&self) -> &'static str {
        R::NAME
    }
}

/// WY-15: the compositor whichever renderer draws it; the main loop holds one of these (`make`).
pub trait Composer: Picture {
    /// Renders one frame; returns the damaged rectangles (empty when nothing changed on screen).
    fn render(&mut self, app: &mut App) -> Vec<Rectangle<i32, Physical>>;
    /// WY-16: the dma-buf formats this renderer imports (the EGL display's).
    fn dmabuf_formats(&self) -> Vec<Format>;
    /// WY-16, each loop turn: answers the new dma-bufs (the renderer imports each one now, so a buffer it cannot
    /// read is `failed` instead of an empty window later) and drops the imports of destroyed buffers.
    fn dmabuf_turn(&mut self, app: &mut App);
    /// WY-16: the last frame's GPU work is over (`CompRenderer::gpu_idle`).
    fn gpu_idle(&mut self) -> bool;
    /// WY-17: `CompRenderer::adopt_scanout`.
    fn adopt_scanout(&mut self, windows: Windows) -> Result<(), String>;
    /// WY-17, before `render`: follows the output's mode first, since a new picture has no windows; then
    /// `CompRenderer::aim`.
    fn aim(&mut self, app: &App, aim: Aim) -> bool;
    /// WY-17: `CompRenderer::sync_pixels`.
    fn sync_pixels(&mut self);
    /// WY-19: `CompRenderer::fx_report`.
    fn fx_report(&self) -> String;
    /// WY-21: `CompRenderer::reset_status`.
    fn gpu_reset(&mut self) -> Option<String>;
}

impl<R: CompRenderer> Composer for Compositor<R> {
    fn render(&mut self, app: &mut App) -> Vec<Rectangle<i32, Physical>> {
        Compositor::render(self, app)
    }

    fn dmabuf_formats(&self) -> Vec<Format> {
        self.renderer.dmabuf_formats().iter().copied().collect()
    }

    fn gpu_idle(&mut self) -> bool {
        R::gpu_idle(&mut self.target)
    }

    fn adopt_scanout(&mut self, windows: Windows) -> Result<(), String> {
        self.renderer.adopt_scanout(&mut self.target, windows)
    }

    fn aim(&mut self, app: &App, aim: Aim) -> bool {
        if let Some(mode) = app.output.current_mode().map(|m| (m.size.w, m.size.h)) {
            self.follow_mode(app, mode);
        }
        R::aim(&mut self.target, aim)
    }

    fn sync_pixels(&mut self) {
        self.renderer.sync_pixels(&mut self.target);
    }

    fn fx_report(&self) -> String {
        self.renderer.fx_report()
    }

    fn gpu_reset(&mut self) -> Option<String> {
        self.renderer.reset_status()
    }
    fn dmabuf_turn(&mut self, app: &mut App) {
        for (buf, notifier) in std::mem::take(&mut app.dma.pending) {
            match self.renderer.import_dmabuf(&buf, None).map_err(|e| format!("{e:?}")) {
                Ok(_) => {
                    app.stats.dmabuf_imported += 1;
                    // Err: the client went while its buffer was checked; nobody waits for the answer.
                    let _ = notifier.successful::<App>();
                }
                Err(e) => {
                    app.stats.dmabuf_failed += 1;
                    // Said for the first refusals and then every 100th (a client may retry in a loop).
                    let n = app.stats.dmabuf_failed;
                    if n <= 8 || n % 100 == 0 {
                        let (w, h) = (buf.width(), buf.height());
                        let what = crate::dmabuf::fourcc_name(buf.format());
                        eprintln!("bitscomp: dmabuf: {} refuses a {w}x{h} {what} buffer: {e} (refusal {n})", R::NAME);
                    }
                    notifier.failed();
                }
            }
        }
        if std::mem::take(&mut app.dma.cleanup_due) {
            self.renderer.cleanup();
        }
    }
}

/// WY-15: the GLES compositor. EGL that cannot start, imports no dma-buf (EGL_EXT_image_dma_buf_import, which radeonsi
/// has) or compiles no effect shader is an error: bitscomp ends with its line and the console keeps the screen.
pub fn make(app: &App) -> Result<Box<dyn Composer>, String> {
    let c = Compositor::<smithay::backend::renderer::gles::GlesRenderer>::new(app)?;
    if c.renderer.dmabuf_formats().iter().next().is_none() {
        return Err("renderer gles: EGL imports no dma-buf (EGL_EXT_image_dma_buf_import)".into());
    }
    Ok(Box::new(c))
}

impl<R: CompRenderer> Compositor<R> {
    pub fn new(app: &App) -> Result<Self, String> {
        let size = app.output.current_mode().map(|m| m.size).ok_or("the output has no mode")?;
        let mut renderer = R::create()?;
        let target = renderer.target(size.w, size.h)?;
        Ok(Self { renderer, target, damage: OutputDamageTracker::from_output(&app.output), seq: 0, retry: None, draw_failed: None })
    }

    /// Renders one frame; returns the damaged rectangles (empty when nothing changed on screen).
    pub fn render(&mut self, app: &mut App) -> Vec<Rectangle<i32, Physical>> {
        if let Some(mode) = app.output.current_mode().map(|m| (m.size.w, m.size.h)) {
            self.follow_mode(app, mode);
        }
        let t0 = Instant::now();
        crate::animset::app::frame_begin(app, &mut self.renderer);
        app.anim_page_follow();
        let (elements, hidden) = build_elements(app, &mut self.renderer);
        app.stats.build += t0.elapsed();
        // Also without an effect in the frame: that is what hands the textures of the last one back.
        let scale = Scale::from(app.output.current_scale().fractional_scale());
        let t1 = Instant::now();
        self.renderer.fx_prepare(&mut self.target, &elements, &hidden, scale);
        app.stats.prepare += t1.elapsed();
        let clear: Color32F = app.theme.bg.into();
        let (damage, states) = match self.renderer.draw(&mut self.target, &mut self.damage, &elements, clear) {
            Ok((damage, states)) => (damage, shown_hidden(states, &hidden, scale)),
            Err(e) => {
                let n = self.draw_failed.get_or_insert(0);
                if *n == 0 {
                    eprintln!("bitscomp: render: {e} (frame skipped; said once until a frame draws again)");
                }
                *n += 1;
                // WY-16: the replaced buffers go back before the callbacks (a client reuses them on `done`).
                app.dma.gpu_busy = !R::gpu_idle(&mut self.target);
                app.give_back();
                // Clients still get their frame callback (they would wait for it); the frame was not shown.
                self.after_frame(app, &RenderElementStates::default(), false);
                return Vec::new();
            }
        };
        if let Some(n) = self.draw_failed.take() {
            eprintln!("bitscomp: render: drawing again after {n} skipped frames");
        }
        app.stats.render += t0.elapsed();
        app.stats.frames += 1;
        if damage.is_empty() {
            app.stats.empty_frames += 1;
        }
        app.stats.damaged_px += damage.iter().map(|r| (r.size.w * r.size.h) as u64).sum::<u64>();
        // WY-16: the draw is over, so the buffers this turn's commits replaced go back now, before the frame
        // callbacks: a client that reuses a buffer on `done` finds its release already there. Not while the GPU
        // still runs the frame (GLES waited a bounded time, render_gl.rs): then at the end of a later turn.
        app.dma.gpu_busy = !R::gpu_idle(&mut self.target);
        app.give_back();
        self.after_frame(app, &states, true);
        damage
    }

    /// A new mode: a whole new compositor (renderer, picture, damage history), as before WY-14. When that fails the
    /// old picture keeps its size and the damage tracker is pinned to it (it would otherwise follow the output's new
    /// mode, and its rectangles would leave the picture); the rebuild is tried again with a backoff.
    fn follow_mode(&mut self, app: &App, mode: (i32, i32)) {
        if mode == self.size() {
            if self.retry.take().is_some() {
                // Back at the picture's size: follow the output again (one full redraw).
                self.damage = OutputDamageTracker::from_output(&app.output);
            }
            return;
        }
        let now = Instant::now();
        if let Some(r) = &self.retry {
            if r.mode == mode && now < r.next {
                return;
            }
        }
        match Self::new(app) {
            Ok(c) => {
                if let Some(r) = &self.retry {
                    if r.mode == mode {
                        eprintln!("bitscomp: render: compositor for {}x{} after {} failed tries", mode.0, mode.1, r.tries);
                    }
                }
                *self = c;
            }
            Err(e) => {
                let r = match self.retry.take() {
                    Some(r) if r.mode == mode => {
                        let delay = (r.delay * 2).min(RETRY_MAX);
                        Retry { mode, next: now + delay, delay, tries: r.tries + 1 }
                    }
                    _ => {
                        eprintln!(
                            "bitscomp: render: no compositor for {}x{} ({e}); the picture keeps its size, tried again every {}-{} s",
                            mode.0,
                            mode.1,
                            RETRY_FIRST.as_secs(),
                            RETRY_MAX.as_secs()
                        );
                        Retry { mode, next: now + RETRY_FIRST, delay: RETRY_FIRST, tries: 1 }
                    }
                };
                if r.tries == 1 {
                    let (w, h) = self.size();
                    self.damage = OutputDamageTracker::new(
                        (w, h),
                        app.output.current_scale().fractional_scale(),
                        app.output.current_transform(),
                    );
                }
                self.retry = Some(r);
            }
        }
    }

    /// Frame callbacks and presentation feedback. Hidden stack pages get a callback once a second only,
    /// so a browser behind another page does not keep drawing at full rate. B4 (WY-4): the frame never waits for
    /// a client: a callback says "this frame was drawn", with whatever the client had committed by then; a
    /// client that has not drawn keeps its last buffer on screen. A hung client gets none (they would only pile up).
    /// `shown`: false for a frame that failed to draw: callbacks still go out (with the scanout outputs of the last
    /// frame that drew), the presentation feedback is discarded.
    fn after_frame(&mut self, app: &mut App, states: &RenderElementStates, shown: bool) {
        let output = app.output.clone();
        // The one clock (`pacer`): callbacks carry the frame's time, the frame is on screen one period later.
        let now: Time<Monotonic> = app.frame_time.into();
        let on_screen: Time<Monotonic> = (app.frame_time + app.refresh).into();
        let mut feedback = OutputPresentationFeedback::new(&output);
        for w in app.all_windows().into_iter().chain(app.x_unmanaged()) {
            if app.is_hung(&w) {
                continue;
            }
            if shown {
                w.with_surfaces(|surface, data| {
                    update_surface_primary_scanout_output(
                        surface,
                        &output,
                        data,
                        states,
                        default_primary_scanout_output_compare,
                    );
                });
            }
            w.send_frame(&output, now, Some(Duration::from_secs(1)), surface_primary_scanout_output);
            w.take_presentation_feedback(&mut feedback, surface_primary_scanout_output, |surface, _| {
                surface_presentation_feedback_flags_from_states(surface, states)
            });
        }
        if shown {
            self.seq += 1;
            feedback.presented(on_screen, Refresh::Fixed(app.refresh), self.seq, wp_presentation_feedback::Kind::empty());
        } else {
            feedback.discarded();
        }
        self.renderer.cleanup();
    }
}

fn build_elements<R: CompRenderer>(app: &mut App, renderer: &mut R) -> (Vec<CompElement<R>>, Vec<Hidden<R>>) {
    // The damage tracker wants the topmost element first; `paint::order` says which (WY-5c: floats over the bars).
    use crate::paint::Layer;
    let placements = app.drawn_placements();
    let mut out = Vec::new();
    // AS-1: the set's plays at the windows' places (an opening window, the focus).
    let mut looks = crate::animset::app::windows(app, &placements);
    let mut hidden: Vec<(usize, Hidden<R>)> = Vec::new();
    // The notice card while the set draws its way in.
    let mut held: Vec<Hidden<R>> = Vec::new();
    let sofa = app.sofa.show();
    let (scale, mut below_cursor) = (Scale::from(app.output.current_scale().fractional_scale()), 0);
    for layer in crate::paint::order_with(&placements, sofa) {
        match layer {
            Layer::Cursor => {
                out.extend(crate::cursor::elements(app, renderer));
                below_cursor = out.len();
            }
            Layer::System => {
                out.extend(crate::install_draw::elements(app, renderer));
                // DB3: Durchblick's panel and frames over everything but the installer's question.
                out.extend(crate::db_draw::elements(app, renderer));
            }
            Layer::Overlays => {
                // WY-3: X11 menus and tooltips under bitscomp's own overlays, over every window and bar.
                // AS-1: the set's plays over all of them (the boot scene decides first).
                let overlays = deco::overlays(app, renderer);
                out.extend(crate::animset::app::overlays(app).into_iter().map(CompElement::from));
                x_unmanaged(app, renderer, &mut out);
                out.extend(overlays);
            }
            Layer::Over => out.extend(crate::chrome_render::over(app, renderer, &mut held)),
            // FELD, REWIND: the Feld, the rewind view (and the Alt+Tab strip) share the library's layer (only one shows at a time).
            Layer::Library => {
                // Wave 53: a Windows room's Alt+Tab strip (Alt+Tab closes the three below first).
                out.extend(crate::switcher_draw::elements(app, renderer));
                out.extend(crate::rewind_draw::elements(app, renderer));
                out.extend(crate::feld_draw::elements(app, renderer));
                out.extend(crate::library_draw::elements(app, renderer));
            }
            Layer::Sofa => out.extend(crate::sofa_draw::elements(app, renderer)),
            // The frame above the window: its bottom corners round off the client's corners.
            Layer::Frame(i) => {
                // DB3: whether anything but its own frame lies over the window Durchblick takes a picture of.
                crate::db_shot::cover(app, &placements[i].win, &out[below_cursor..], scale);
                let els = deco::frame(app, renderer, &placements[i]);
                window_part(i, els, &mut looks, &mut out, &mut hidden);
            }
            Layer::Veil(i) => {
                crate::db_shot::cover(app, &placements[i].win, &out[below_cursor..], scale);
                let els = crate::veil::elements(app, renderer, &placements[i]);
                window_part(i, els, &mut looks, &mut out, &mut hidden);
            }
            Layer::Content(i) => {
                let mut els = Vec::new();
                window_content(app, renderer, &placements[i], &mut els);
                window_part(i, els, &mut looks, &mut out, &mut hidden);
                // A-4: the shadow is still look, the same in every set: it stands at the window's place from the first
                // frame, also while the set draws the window opening.
                out.extend(crate::fx::plan::window(app, &placements[i]).into_iter().map(CompElement::from));
            }
            Layer::Chrome => out.extend(crate::chrome_render::elements(app, renderer)),
        }
    }
    crate::db_shot::frame_done(app);
    let covered = placements.iter().any(|p| p.fullscreen && p.visible);
    // GM-6a: a sofa screen is opaque: its own ground replaces the wallpaper.
    if sofa != crate::sofa::Show::Shell {
        out.extend(crate::fx::plan::ground(app, covered).into_iter().map(CompElement::from));
        // DS-2: the wallpaper is the bottom of every frame (none under a fullscreen window).
        out.extend(crate::chrome_render::wallpaper::elements(app, renderer, &placements));
    }
    crate::fx::seal(&mut app.fx, &mut out, scale);
    crate::animset::app::frame_end(app);
    (out, hidden.into_iter().map(|(_, h)| h).chain(held).collect())
}

/// AS-1: an opening window's elements were drawn into the set's picture of it: its surfaces count as shown, so the
/// client keeps getting its frame callbacks and presentation feedback while the set draws it.
fn shown_hidden<R: CompRenderer>(mut states: RenderElementStates, hidden: &[Hidden<R>], scale: Scale<f64>) -> RenderElementStates {
    use smithay::backend::renderer::element::{Element, RenderElementPresentationState, RenderElementState};
    for e in hidden.iter().flat_map(|h| &h.elements) {
        let g = e.geometry(scale);
        let presentation_state = RenderElementPresentationState::Rendering { reason: None };
        let seen = RenderElementState { visible_area: (g.size.w.max(0) * g.size.h.max(0)) as usize, presentation_state };
        states.states.insert(e.id().clone(), seen);
    }
    states
}

/// One layer of window `i` (its frame, veil or content, topmost first): the focus's set element over the first of
/// them; a window under its open event has the set element over them, and when the program reads `u_win` gives its
/// elements to the set's picture in their place (its input, focus and keys are untouched: only the drawing waits).
fn window_part<R: CompRenderer>(
    i: usize,
    els: Vec<CompElement<R>>,
    looks: &mut crate::animset::app::WindowLooks,
    out: &mut Vec<CompElement<R>>,
    hidden: &mut Vec<(usize, Hidden<R>)>,
) {
    if let Some((_, f)) = looks.focus.take_if(|(at, _)| *at == i) {
        out.push(f.into());
    }
    if let Some(open) = looks.open.get_mut(i).and_then(Option::take) {
        if crate::animset::app::holds(&open) {
            hidden.push((i, Hidden { key: open.key, elements: Vec::new() }));
        }
        out.push(open.into());
    }
    match hidden.iter_mut().find(|(at, _)| *at == i) {
        Some((_, h)) => h.elements.extend(els),
        None => out.extend(els),
    }
}

/// WY-3: the override-redirect X11 windows at their X positions, the last mapped on top.
fn x_unmanaged<R: CompRenderer>(app: &App, renderer: &mut R, out: &mut Vec<CompElement<R>>) {
    let scale = Scale::from(app.theme.scale);
    for w in app.x_unmanaged().iter().rev() {
        let at = w.x11().expect(crate::xwayland::UNMANAGED_IS_X11).geo.get().loc.to_physical_precise_round(scale);
        out.extend(w.render_elements::<CompElement<R>>(renderer, at, scale, 1.0));
    }
}

/// A window's own picture (under its veil and frame).
fn window_content<R: CompRenderer>(app: &mut App, renderer: &mut R, p: &Placement<Window>, out: &mut Vec<CompElement<R>>) {
    let scale = Scale::from(app.theme.scale);
    let origin = app.window_origin(&p.win, p.frame).to_physical_precise_round(scale);
    // WY-5b: a settings page's content is bitscomp's own image (its client only holds the window).
    if let Some(pid) = app.page_pid(&p.win) {
        let c = app.content_rect(p.frame);
        out.extend(app.page_elements(renderer, pid, c));
        return;
    }
    // Wave 63: no client paints past its frame (Georg 28.11.): a buffer larger than the client part is cut.
    let c = app.content_rect(p.frame);
    let clip = Rectangle::<i32, Logical>::new((c.x, c.y).into(), (c.w, c.h).into()).to_physical_precise_round(scale);
    out.extend(p.win.render_clipped::<R, CompElement<R>>(renderer, origin, scale, clip));
}

#[cfg(test)]
mod tests {
    use smithay::backend::renderer::element::{Element, RenderElementPresentationState, RenderElementStates};
    use smithay::backend::renderer::gles::GlesRenderer;

    use super::*;

    /// AS-1: what the set draws in a window's place still counts as shown, so its client keeps its frame callbacks.
    #[test]
    fn the_elements_held_out_for_the_set_count_as_shown() {
        let mut fx = crate::fx::Fx::default();
        let e = fx.element(("probe", 1), [0, 0, 8, 8], crate::fx::Kind::Scan { period: 2.0, color: [1.0; 4] });
        let id = e.id().clone();
        let hidden = [Hidden::<GlesRenderer> { key: ("probe", 1), elements: vec![CompElement::Fx(e)] }];
        let states = shown_hidden(RenderElementStates::default(), &hidden, Scale::from(1.0));
        let got = states.states.get(&id).map(|s| (s.presentation_state, s.visible_area));
        assert_eq!(got, Some((RenderElementPresentationState::Rendering { reason: None }, 64)));
    }
}
