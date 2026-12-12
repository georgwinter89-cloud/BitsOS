//! DS-5: bitscomp's half of the boot screen (plan/spec/desktop.md §0 answer 4). When the kernel handed its boot
//! screen to this bitscomp (`/proc/bitsos/boot`: `screen handed`, the desktop step from this start), the first
//! frame is the same picture (`boot_draw`), lying over the whole desktop, which is built under it as usual. The
//! scene goes on with the kernel's list (read again every `POLL` while it is up, a wake through `Status::due`, no
//! frame when nothing changed) and bitscomp's own steps in the desktop row: its start, the shell and status
//! services, the first program's window. Once the desktop is ready the scene is the old picture of the circle wipe
//! (WY-19c; motion off: at once); it never waits for itself, and `CAP` ends a wait for a window that does not come. A
//! key skips the wipe: the desktop shows as soon as its own part (settings, status) is ready. Anything odd (no file,
//! another format, a small screen, a desktop step of an earlier start) means no scene, straight to the desktop.
//!
//! AS-4: the start screen is the chosen animation set's (A-3). The kernel's boot screen showed that set's still
//! picture (`set` in the file); until settingsd answers, the set the kernel showed is the choice (`boot_set`), so the
//! first frame continues the same set. A set whose start screen stands (`still`: absicht) gets the scene above, the
//! kernel's picture to the pixel; any other set's boot event draws the start from the first frame, with no scene of
//! bitscomp's over it; a chosen set with no boot (missing, refused) shows the desktop at once. `u_progress` is the
//! start's real progress (`boot_model::progress`), never going back. A setting that comes while the start is up moves it into
//! the new set from that frame on (`restyle`): its scene built or dropped, or the desktop when it has no start screen.

use std::time::{Duration, Instant};

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform};

use super::boot_art::{Frame, Rect};
use super::boot_draw::{Art, Scene, State, View};
use super::boot_model::{Own, Steps, own, progress};
use crate::render::{CompElement, CompRenderer};
use crate::state::App;
use crate::theme::Motion;

pub const PATH: &str = "/proc/bitsos/boot";
/// The list is read again this often while the scene is up (DS-4: "e.g. 10 Hz").
pub const POLL: Duration = Duration::from_millis(100);
/// The longest the scene waits for the first program's window (scout's WY-23: hard cap 1.8 s).
pub const CAP: Duration = Duration::from_millis(1800);
/// How long the desktop waits for settingsd's first answer (so it opens in the user's theme, not the default).
pub const SETTINGS_WAIT: Duration = Duration::from_millis(1000);
/// How long before this bitscomp's start the kernel may have marked the desktop step running (spawn, exec, load).
const LAUNCH_MS: u64 = 10_000;
/// How much earlier than our start (`App::new`) a step marked done may be and still be ours: the take of the
/// screen (fbdev/KD_GRAPHICS) comes before `App::new` (input devices, the grant and dropping root lie between,
/// 130-250 ms in QEMU), and the kernel marks the step done at its next poll (console-cmds POLL_NS, 100 ms) after
/// the take (INT-W27: at 100 ms ds/61-boot-qemu lost the scene on most runs). A restart is still refused: it
/// comes at least a second after the earlier handover.
const HANDOVER_SLACK_MS: u64 = 500;

#[derive(Default)]
pub struct Boot {
    phase: Phase,
    /// AS-4: the set the kernel's boot screen showed, read once (None: no file, no line).
    kernel_set: Option<Option<String>>,
}

#[derive(Default)]
enum Phase {
    #[default]
    Unknown,
    Up(Box<Up>),
    Gone,
}

struct Up {
    /// The scene of a set whose start screen stands; None: the set's boot event draws the start.
    look: Option<Look>,
    kernel: Steps,
    own: Own,
    /// The highest `u_progress` given so far: the start never goes back (a step may flap).
    progress: f32,
    own_ms: u64,
    program: String,
    since: Duration,
    next_poll: Duration,
    keys: u64,
    key: bool,
    read_failed: bool,
}

/// The scene bitscomp draws itself (DS-5).
struct Look {
    art: Art,
    scene: Scene,
    buf: MemoryRenderBuffer,
    view: View,
}

fn ms(d: Duration) -> u64 {
    d.as_millis() as u64
}

/// Whether the file says this bitscomp took the kernel's boot screen; Err: why not (for the log). `start_ms` is
/// this process's start on the kernel's clock: a desktop step marked done before it is an earlier bitscomp's
/// handover (a restart must not replay the scene over a desktop that was already shown).
pub fn eligible(s: &Steps, start_ms: u64) -> Result<(), String> {
    if s.screen != "handed" && s.screen != "shown" {
        return Err(format!("the kernel's boot screen is {}", if s.screen.is_empty() { "unknown" } else { &s.screen }));
    }
    let ours = |d: &super::boot_model::Step| match d.state {
        State::Running => d.t_ms + LAUNCH_MS >= start_ms,
        State::Done => d.t_ms + HANDOVER_SLACK_MS >= start_ms,
        _ => false,
    };
    match s.get("desktop") {
        Some(d) if ours(d) => Ok(()),
        Some(d) => Err(format!("the desktop step ({:?} at {} ms) is not this start's", d.state, d.t_ms)),
        None => Err(String::from("no desktop step")),
    }
}

// `shown` and `App::boot_key` are called from input.rs (a key ends the scene at once and reaches no program) and from
// the pointer code (no pointer during the scene).
impl Boot {
    /// The scene is on screen.
    pub fn shown(&self) -> bool {
        matches!(self.phase, Phase::Up(_))
    }
}

impl App {
    /// AS-4: the animation set the kernel's boot screen showed, read once from `PATH`; None when there is none.
    pub fn boot_set(&mut self) -> Option<String> {
        if self.images.boot.kernel_set.is_none() {
            let set = match std::fs::read_to_string(PATH) {
                Ok(t) => Steps::parse(&t).and_then(|s| s.set).map(|(id, _)| id),
                Err(e) => {
                    eprintln!("bitscomp: animation set: no kernel's set ({PATH}: {e}); the setting or the default decides");
                    None
                }
            };
            self.images.boot.kernel_set = Some(set);
        }
        self.images.boot.kernel_set.clone().flatten()
    }

    /// A key while the scene is up (input.rs keeps it from the programs and calls this at once).
    pub fn boot_key(&mut self) {
        if let Phase::Up(up) = &mut self.images.boot.phase {
            up.key = true;
            self.needs_frame = true;
        }
    }
}

impl App {
    /// Called first by every frame (`deco::overlays`, the topmost layer bitscomp draws itself): decides once,
    /// follows the steps, ends the scene; the scene's element while it is up.
    pub(crate) fn boot_frame<R: CompRenderer>(&mut self, renderer: &mut R) -> Option<CompElement<R>> {
        let now = crate::pacer::now();
        if matches!(self.images.boot.phase, Phase::Unknown) {
            self.images.boot.phase = match self.boot_begin(now) {
                Ok(up) => Phase::Up(Box::new(up)),
                Err(why) => {
                    if !why.is_empty() {
                        eprintln!("bitscomp: boot scene: none ({why})");
                    }
                    Phase::Gone
                }
            };
        }
        if !matches!(self.images.boot.phase, Phase::Up(_)) {
            return None;
        }
        self.boot_tick(now)?;
        let Phase::Up(up) = &self.images.boot.phase else { return None };
        let up = up.look.as_ref()?;
        let full = self.area_full();
        let o = crate::header::px_rect(full, self.theme.scale);
        let src: Rectangle<f64, Logical> = Rectangle::from_size(Size::from((up.scene.w as f64, up.scene.h as f64)));
        let at: Point<f64, Physical> = Point::from((o.x as f64, o.y as f64));
        let size: Size<i32, Logical> = (full.w, full.h).into();
        static UPLOAD: crate::report::Latch = crate::report::Latch::new();
        let scene = MemoryRenderBufferRenderElement::from_buffer(renderer, at, &up.buf, None, Some(src), Some(size), Kind::Unspecified);
        UPLOAD.check("boot.scene_unshown", scene).map(CompElement::from)
    }

    fn boot_begin(&mut self, now: Duration) -> Result<Up, String> {
        let text = std::fs::read_to_string(PATH).map_err(|e| format!("{PATH}: {e}"))?;
        let kernel = Steps::parse(&text).ok_or_else(|| format!("{PATH}: not the format bitsos-boot 1"))?;
        // GS-1: the kernel's desktop step is this start's.
        eligible(&kernel, crate::bootmark::started_ms())?;
        let (w, h) = super::wallpaper::output_px(self);
        let program = self.boot_program();
        let own = Own::Services;
        let own_ms = ms(now);
        let set = self.boot_kind();
        let kernel_set = kernel.set.as_ref().map_or_else(|| "none".to_string(), |(id, state)| format!("{id} {state}"));
        let scene = start_of(set.as_ref().map(|(id, still)| (id.as_str(), *still)))
            .map_err(|e| format!("{e} ({} chosen; the kernel showed {kernel_set})", self.sets.chosen()))?;
        let look = match scene {
            true => Some(look_of(w, h, &kernel.with_desktop(Some(&own.step(&program, own_ms))))?),
            false => None,
        };
        eprintln!(
            "bitscomp: boot scene: shown ({PATH}: seq {}, the kernel drew {}, screen {}, set {kernel_set}); set {} {}, {} ms after bitscomp's start",
            kernel.seq,
            kernel.drawn,
            kernel.screen,
            self.sets.chosen(),
            if look.is_some() { "stands (the kernel's scene)" } else { "draws its boot event" },
            self.start.elapsed().as_millis()
        );
        self.anim.hold = true;
        self.status.boot_poll = Some(now + POLL);
        // AS-1: the set's boot event runs over the scene until the desktop is ready.
        self.anim_boot_begin();
        Ok(Up {
            look,
            kernel,
            own,
            progress: 0.0,
            own_ms,
            program,
            since: now,
            next_poll: now + POLL,
            keys: self.stats.key_presses,
            key: false,
            read_failed: false,
        })
    }

    /// The first program bitscomp started (the window the desktop waits for), "" when none.
    fn boot_program(&self) -> String {
        let argv = self.children.iter().find_map(|(c, _)| self.spawned.get(&c.id()));
        argv.and_then(|a| a.first()).map(|p| p.rsplit_once('/').map_or(p.as_str(), |(_, name)| name).to_string()).unwrap_or_default()
    }

    /// The set that plays now: its id and whether its boot is `still` (None: it has no boot); None: no set plays.
    fn boot_kind(&self) -> Option<(String, Option<bool>)> {
        let s = self.sets.current()?;
        Some((s.id.clone(), s.event(crate::animset::Event::Boot).map(|i| s.progs[i].def.still)))
    }

    /// One frame of the scene; None once the desktop shows alone.
    fn boot_tick(&mut self, now: Duration) -> Option<()> {
        let motion_off = self.theme.motion == Motion::Off;
        let settings = self.settings_live || self.settings_writer.is_none();
        let status = !self.status.clock.is_empty();
        let window_expected = !self.children.is_empty();
        let window = !window_expected || self.space.elements().next().is_some();
        let keys = self.stats.key_presses;
        let start = self.start;
        let program = self.boot_program();
        let set = self.boot_kind();
        let (w, h) = super::wallpaper::output_px(self);
        let Phase::Up(up) = &mut self.images.boot.phase else { return None };
        if key_seen(keys, up.keys) {
            up.key = true;
        }
        if now >= up.next_poll {
            up.next_poll = now + POLL;
            let read = std::fs::read_to_string(PATH).map_err(|e| e.to_string());
            match read.and_then(|t| Steps::parse(&t).ok_or_else(|| "not the format bitsos-boot 1".to_string())) {
                Ok(s) => up.kernel = s,
                Err(why) if !up.read_failed => {
                    up.read_failed = true;
                    eprintln!("bitscomp: boot scene: {PATH} unreadable now ({why}), the list keeps its last state");
                }
                Err(_) => {}
            }
        }
        let waited = now.saturating_sub(up.since);
        let next = own(settings || waited >= SETTINGS_WAIT, status, window);
        let capped = waited >= CAP;
        if up.program.is_empty() {
            up.program = program;
        }
        if next != up.own {
            eprintln!("bitscomp: boot scene: {} after {} ms", next.detail(&up.program), ms(waited));
            up.own = next;
            up.own_ms = ms(now);
        }
        let reason = ends(up.key, next, capped);
        let end = reason.is_some();
        let reason = reason.unwrap_or("");
        if end {
            up.own = Own::Ready;
            up.own_ms = ms(now);
        }
        let shown = up.kernel.with_desktop(Some(&up.own.step(&up.program, up.own_ms)));
        // A late setting moved the start into another set (spec §7.4): its start screen from this frame on.
        let restyled = match restyle(up.look.is_some(), set.as_ref().map(|(id, still)| (id.as_str(), *still))) {
            Restyle::Keep => Ok(()),
            Restyle::BuildScene => look_of(w, h, &shown).map(|l| up.look = Some(l)),
            Restyle::DropScene => {
                up.look = None;
                Ok(())
            }
            Restyle::End(why) => Err(why),
        };
        if let Err(why) = restyled {
            eprintln!("bitscomp: boot scene: ends, the set {} plays now: {why}", set.as_ref().map_or("none", |(id, _)| id.as_str()));
            self.status.boot_poll = None;
            self.anim.hold = false;
            self.anim.settle(now);
            self.anim_boot_cut();
            return self.boot_end(now, "set without a start screen");
        }
        if let Some(look) = &mut up.look {
            let view = shown.view(&look.art);
            if view != look.view {
                redraw(look, &view);
            }
        }
        up.progress = progress(up.progress, &up.kernel, up.own);
        let (next_poll, k) = (up.next_poll, up.progress);
        self.anim_boot_progress(k);
        if !end {
            self.status.boot_poll = Some(next_poll);
            return Some(());
        }
        eprintln!(
            "bitscomp: boot scene: desktop ready {} ms after bitscomp's start ({reason}; scene {} ms, settings {}, window {})",
            start.elapsed().as_millis(),
            ms(waited),
            if self.settings_live { "live" } else if self.settings_writer.is_none() { "not connected" } else { "built-in" },
            if window_expected { if window { "shown" } else { "not yet" } } else { "none started" }
        );
        self.status.boot_poll = None;
        self.anim.hold = false;
        self.anim.settle(now);
        if !fades(reason, motion_off) {
            self.anim_boot_cut();
            return self.boot_end(now, reason);
        }
        // AS-1: the way into the desktop is the set's boot leave (absicht: the scene is the old picture of the
        // circle wipe).
        self.anim_boot_leave();
        self.boot_end(now, "leave")
    }

    /// WY-19b: the boot scene is up: nothing moves over it, it shows the kernel's picture to the pixel.
    pub(crate) fn boot_shown(&self) -> bool {
        matches!(self.images.boot.phase, Phase::Up(_))
    }

    fn boot_end(&mut self, now: Duration, how: &str) -> Option<()> {
        if matches!(self.images.boot.phase, Phase::Up(_)) {
            eprintln!("bitscomp: boot scene: desktop shown {} ms after bitscomp's start ({how})", self.start.elapsed().as_millis());
            crate::bootmark::mark_at("shown", ms(now));
        }
        self.images.boot.phase = Phase::Gone;
        self.anim.hold = false;
        self.status.boot_poll = None;
        None
    }
}

/// bitscomp's scene of the kernel's picture showing `steps` (DS-5), for a set whose start screen stands.
fn look_of(w: i32, h: i32, steps: &Steps) -> Result<Look, String> {
    let scene = Scene::new(w, h).ok_or_else(|| format!("the screen is {w}x{h}, the scene needs 2560x1440"))?;
    let t0 = Instant::now();
    let art = Art::new();
    let t_art = t0.elapsed();
    let view = steps.view(&art);
    let px = scene.picture(&view, &art);
    let opaque: Rectangle<i32, Buffer> = Rectangle::from_size(Size::from((w, h)));
    let buf = MemoryRenderBuffer::from_slice(&bytes(&px), Fourcc::Argb8888, (w, h), 1, Transform::Normal, Some(vec![opaque]));
    eprintln!("bitscomp: boot scene: pieces {} ms, picture {} ms", t_art.as_millis(), (t0.elapsed() - t_art).as_millis());
    Ok(Look { art, scene, buf, view })
}

/// AS-4: what the start screen does when the set that plays is another one now (the setting came while it was up,
/// spec §7.4; the runner moved the boot play into the new set's program).
#[derive(Debug, PartialEq, Eq)]
pub enum Restyle {
    Keep,
    /// The new set's start screen stands: bitscomp's scene of the kernel's picture.
    BuildScene,
    /// The new set's boot event draws the start: no scene of bitscomp's over it.
    DropScene,
    /// The new set has no start screen: the desktop shows (never another set's start screen).
    End(String),
}

/// `scene`: bitscomp's scene is up; `set`: the set that plays now, as `start_of` takes it.
pub fn restyle(scene: bool, set: Option<(&str, Option<bool>)>) -> Restyle {
    match start_of(set) {
        Ok(still) if still == scene => Restyle::Keep,
        Ok(true) => Restyle::BuildScene,
        Ok(false) => Restyle::DropScene,
        Err(why) => Restyle::End(why),
    }
}

/// AS-4: how the start screen goes on in the set that plays (its id and whether its boot is `still`, None: it has no
/// boot): true, bitscomp's scene (the kernel's picture) stands; false, the set's boot event draws it. Err: no set plays
/// a start screen, the desktop shows at once (no other set's is taken).
pub fn start_of(set: Option<(&str, Option<bool>)>) -> Result<bool, String> {
    match set {
        Some((_, Some(still))) => Ok(still),
        Some((id, None)) => Err(format!("the animation set {id} has no start screen")),
        None => Err("no animation set plays".to_string()),
    }
}

/// AS-4: the chosen set: the setting, else (until settingsd answers, `early`) the set the kernel's boot screen
/// showed, which is the setting as the kernel read it from CONFIG.TXT, else the default.
pub fn chosen(setting: Option<&str>, early: Option<String>, default: &str) -> String {
    let setting = setting.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    setting.or(early).unwrap_or_else(|| default.to_string())
}

/// Whether the scene ends now and why. A key ends it as soon as bitscomp's own part (settings, status) is ready
/// or at the cap, never earlier: the desktop behind it would open half themed; the key stays noted until then.
pub fn ends(key: bool, next: Own, capped: bool) -> Option<&'static str> {
    let shell_ready = next != Own::Services;
    match () {
        _ if key && (shell_ready || capped) => Some("key"),
        _ if next == Own::Ready => Some("ready"),
        _ if capped => Some(if shell_ready { "cap (no window yet)" } else { "cap (settings or status missing)" }),
        _ => None,
    }
}

/// Whether the end plays the circle wipe or cuts: a key or motion off shows the desktop at once (transition 0).
pub fn fades(reason: &str, motion_off: bool) -> bool {
    !motion_off && reason != "key"
}

/// A key while the scene is up (the evdev count grew since the last frame).
pub fn key_seen(key_presses: u64, seen: u64) -> bool {
    key_presses > seen
}

/// Draws the parts of the picture that changed into the scene's buffer (only those rectangles are damaged).
fn redraw(up: &mut Look, view: &View) {
    let rects: Vec<Rect> = up.scene.changes(&up.view, view).into_iter().map(|r| r.cut(up.scene.full())).filter(|r| !r.is_empty()).collect();
    let (scene, art, w) = (&up.scene, &up.art, up.scene.w);
    let mut ctx = up.buf.render();
    let Ok(()) = ctx.draw(|mem: &mut [u8]| {
        let mut damage = Vec::new();
        for r in &rects {
            let mut f = Frame::new(*r);
            scene.draw(&mut f, view, art);
            for row in 0..r.h {
                let src = &f.px[(row * r.w) as usize..((row + 1) * r.w) as usize];
                let at = (((r.y + row) * w + r.x) * 4) as usize;
                if let Some(dst) = mem.get_mut(at..at + src.len() * 4) {
                    dst.copy_from_slice(&bytes(src));
                }
            }
            damage.push(Rectangle::<i32, Buffer>::new((r.x, r.y).into(), (r.w, r.h).into()));
        }
        Ok::<_, std::convert::Infallible>(damage)
    });
    drop(ctx);
    up.view = view.clone();
}

/// XRGB pixels as opaque ARGB8888 bytes.
fn bytes(px: &[u32]) -> Vec<u8> {
    px.iter().flat_map(|p| (p | 0xFF00_0000).to_le_bytes()).collect()
}
