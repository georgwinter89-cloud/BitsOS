//! DS-4: the boot screen at run time. The console shows it from `configure` on (the first moment the kernel has
//! a picture and its CONFIG) when the screen is big enough for the scene, on every machine (since wave 47 the
//! Gaming-PC's too: its RX 9070 XT comes up at boot; its report page takes the screen only where no desktop comes,
//! `report_page::turn_for`).
//!
//! - The step sink (`bootsteps`) gets every kernel log line, also the ones from before the console (replay), and
//!   only updates the model: it never draws, logs or waits (it runs in klogd, or in an emitter before klogd).
//! - IN-9: the step events the level filter drops (Georg's normal `loglevel=error` drops every Info line before
//!   the ring and any sink) reach the model through klog's watch (`step_wanted`/`step_line`, installed by the
//!   kernel before `kernel start`): at once, in the emitter's context, and never into the ring, the mirror or the
//!   console. So the list and the desktop start (`init_state`) work at every level. The model's lock is an
//!   `IrqSpinLock` because a watched line may come from any context (an IRQ handler, the boot before `sti`),
//!   and a leaf: `feed` never allocates (`stepdetail`) and takes no other lock, so a watched event may be logged
//!   under any lock but this one (nothing logs under it). Readers copy the model out (a few KB, no heap) and do
//!   their allocating work after the lock: interrupts are off only for that copy.
//! - The `bootscreen` thread (Background: the start never waits for its picture) draws the whole scene once and
//!   then only the rows that changed, polling the model's `seq` every `POLL_NS` while the screen is up; it ends
//!   with the screen. No frame is drawn while nothing changes.
//! - The screen ends when a program takes the screen (`vt::set_kd_mode`, DS-5 continues from `/proc/bitsos/boot`),
//!   on any key (the text console is one key away), when the desktop start gives up (`fallback`), on a panic
//!   (`end_for_panic`, lock-free) and at the latest `CAP_NS` after `kernel ready`.
//!
//! - AS-4: the picture's ground is the chosen animation set's still picture (`bootstill`): its bytes are copied out of
//!   the initramfs in `configure`, decoded by the thread before its first picture (the start never waits for it), and
//!   the step list is drawn over it only for a set whose start screen stands (`list`); `/proc/bitsos/boot` names the
//!   set (`set <id> shown`, `set <id> pending`, `set <id> missing <the screen's line>`, `set <id> off` when the boot
//!   screen did not start), so bitscomp's first frame continues the same set and a test can draw the same picture.
//!   The bytes are taken only when the screen starts, and go with its thread (dropped with it).
//!
//! While it is up the VT keeps its text model but draws nothing (like KD_GRAPHICS) and redraws whole at the end.

use crate::bootdraw::{Ground, Scene, View};
use crate::bootstill::{self, Missing};
use crate::bootsteps::{Init, Steps};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use ksync::{IrqSpinLock, SpinLock};

/// How often the drawing thread looks at the model while the screen is up.
const POLL_NS: u64 = 15_000_000;
/// The longest the boot screen stays after `kernel ready` without anyone taking the screen.
const CAP_NS: u64 = 90_000_000_000;

static STEPS: IrqSpinLock<Steps> = IrqSpinLock::named("console.bootsteps", Steps::new());
klog::counter!(WATCHED, "console.bootsteps.watched");
klog::counter!(UNPARSED, "console.bootsteps.watch_unparsed");
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// 0 never shown, 1 shown, 2 handed to a program, 3 ended to the text console.
static SCREEN: AtomicU8 = AtomicU8::new(0);
static DRAWN: AtomicU64 = AtomicU64::new(0);
/// The console starts the desktop (console-cmds reads it): on every machine, from `configure` on.
static DESKTOP: AtomicBool = AtomicBool::new(false);
static PROGRAM: SpinLock<Option<String>> = SpinLock::named("console.desktop_program", None);
static SINK_ADDED: AtomicBool = AtomicBool::new(false);
/// GX-8c: the desktop's start waits until this `time::now_ns` while `DESKTOP_GPU` is `GPU_HELD`.
static DESKTOP_HOLD: AtomicU64 = AtomicU64::new(0);
/// GX-8c: what the GPU's start told the desktop's start (`GPU_*`).
static DESKTOP_GPU: AtomicU8 = AtomicU8::new(GPU_UNTOLD);
/// The one line for the text console when there is no GPU for the desktop.
static NO_GPU_LINE: SpinLock<Option<String>> = SpinLock::named("console.no_gpu_line", None);
const GPU_UNTOLD: u8 = 0;
const GPU_HELD: u8 = 1;
const GPU_UP: u8 = 2;
const GPU_NONE: u8 = 3;
/// AS-4: the chosen set (None: CONFIG names none that could be one) and what the screen shows of it.
static SET: SpinLock<Option<(String, Shown)>> = SpinLock::named("console.bootstill_set", None);

/// What the boot screen shows of the chosen set (`/proc/bitsos/boot`'s word).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shown {
    /// The screen started; its thread has not decoded the picture yet.
    Pending,
    Shown,
    /// The line the screen says instead.
    Missing(String),
    /// No boot screen in this start (no frame, a screen smaller than the scene, no thread): the picture was not read.
    Off,
}

fn shown(now: Shown) {
    if let Some((_, s)) = SET.lock().as_mut() {
        *s = now;
    }
}
/// A panic ended the boot screen and the text console is not painted over it yet: every emergency line retries
/// until one gets the VT and the frame (the first may find either busy).
static PANIC_REPAINT: AtomicBool = AtomicBool::new(false);

/// The desktop program (the test key `ktest_desktop_program=` names a stand-in for the boot-screen scenario).
pub const DEFAULT_PROGRAM: &str = "/boot/BITSOS2/bin/bitscomp";

/// Why the desktop starts (the log's word): on every machine; the Gaming-PC's profile says so (wave 47: its card
/// comes up at boot, before it had no GPU driver and the desktop stayed off). Where the GPU does not come up,
/// console-cmds keeps the text console with the GPU start's line.
pub fn why_start(gaming_pc: bool) -> &'static str {
    if gaming_pc { "gaming_pc" } else { "start" }
}

/// The boot screen is on the display (the VT draws nothing meanwhile).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// The console starts the desktop after boot (console-cmds' `desktop` thread).
pub fn desktop_on() -> bool {
    DESKTOP.load(Ordering::Acquire)
}

pub fn desktop_program() -> String {
    PROGRAM.lock().clone().unwrap_or_else(|| String::from(DEFAULT_PROGRAM))
}

/// GX-8c: what the GPU's start said to the desktop's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopGpu {
    /// Nothing yet (the kernel tells before init starts, so the desktop's start, which waits for init, finds this
    /// only for a moment).
    Untold,
    /// The GPU comes up first, until this `time::now_ns` at the latest (the hang guard).
    Held(u64),
    /// Up: the desktop may start.
    Up,
    /// No GPU for the desktop (a failed bring-up, or none on this machine): no desktop, the text console with
    /// `no_gpu_line`.
    None,
}

/// GX-8c: a driver that comes up at boot holds the desktop's start until `until_ns` at the latest.
pub fn hold_desktop(until_ns: u64) {
    DESKTOP_HOLD.store(until_ns, Ordering::Release);
    DESKTOP_GPU.store(GPU_HELD, Ordering::Release);
}

/// GX-8c: the GPU is up; the desktop may start.
pub fn desktop_gpu_up() {
    DESKTOP_GPU.store(GPU_UP, Ordering::Release);
}

/// GX-8c: there is no GPU for the desktop; `line` is what the text console says (one plain line).
pub fn desktop_no_gpu(line: String) {
    *NO_GPU_LINE.lock() = Some(line);
    DESKTOP_GPU.store(GPU_NONE, Ordering::Release);
}

/// GX-8c: what the GPU's start said so far.
pub fn desktop_gpu() -> DesktopGpu {
    match DESKTOP_GPU.load(Ordering::Acquire) {
        GPU_HELD => DesktopGpu::Held(DESKTOP_HOLD.load(Ordering::Acquire)),
        GPU_UP => DesktopGpu::Up,
        GPU_NONE => DesktopGpu::None,
        _ => DesktopGpu::Untold,
    }
}

/// The text console's line for `DesktopGpu::None`.
pub fn no_gpu_line() -> String {
    NO_GPU_LINE.lock().clone().unwrap_or_default()
}

/// What became of init so far (from the log).
pub fn init_state() -> Init {
    STEPS.lock().init
}

/// A copy of the step list.
pub fn steps() -> Steps {
    *STEPS.lock()
}

struct StepSink;
impl klog::Sink for StepSink {
    fn write_line(&self, _level: klog::Level, line: &str) {
        STEPS.lock().feed(line);
    }
}
static STEP_SINK: StepSink = StepSink;

/// IN-9, klog's watch (CR IN-9-1): is `(subsystem, name)` a step event? Asked for every Info/Warn event the level
/// filter drops, before its fields are built: compares only.
pub fn step_wanted(subsystem: &str, name: &str) -> bool {
    Steps::watched(subsystem, name)
}

/// IN-9, klog's watch: one rendered step line the level filter dropped (same text as a sink's line). Any context
/// except the panic/NMI path (klog never watches `try_event!`).
pub fn step_line(line: &str) {
    WATCHED.inc();
    if crate::bootsteps::Line::parse(line).is_none() {
        UNPARSED.inc();
        return;
    }
    STEPS.lock().feed(line);
}

/// (step lines that came through the watch since boot, of them not readable). 0 at loglevel info: nothing is
/// dropped there.
pub(crate) fn watched_lines() -> (u64, u64) {
    (WATCHED.get(), UNPARSED.get())
}

/// CONFIG and the start of the boot screen (from `configure`, before the console's log sink is attached so the
/// replayed boot lines go into the text model only). Test key `ktest_desktop_program=<path> [args]`. `initramfs`:
/// the module's raw archive, readable only during this call (AS-4: the set's still picture is copied out of it).
pub(crate) fn configure(get: &dyn Fn(&str) -> Option<String>, initramfs: Option<&[u8]>) {
    let why = why_start(crate::gaming_pc());
    if let Some(p) = get("ktest_desktop_program").filter(|p| p.trim().starts_with('/')) {
        *PROGRAM.lock() = Some(String::from(p.trim()));
    }
    DESKTOP.store(true, Ordering::Release);
    klog::event!(Info, "console", "desktop.mode", on = true, why = why, program = desktop_program().as_str());
    if !SINK_ADDED.swap(true, Ordering::AcqRel) {
        klog::add_deferred_sink("bootsteps", &STEP_SINK, true);
    }
    let chosen = bootstill::chosen(get);
    if let Ok(set) = &chosen {
        *SET.lock() = Some((set.clone(), Shown::Pending));
    }
    begin(chosen, initramfs);
}

/// The thread's ground: the set's picture decoded (and the step list over it or not), or why there is none, said in
/// the journal and kept for the screen's line.
fn ground(set: &str, still: Result<Vec<u8>, Missing>) -> Result<(Vec<u8>, bool), String> {
    let t = time::now_ns();
    match still.and_then(|png| bootstill::decode(&png, set)) {
        Ok(g) => {
            shown(Shown::Shown);
            klog::event!(Info, "console", "bootscreen.picture", set = set, list = g.1, decode_ms = (time::now_ns() - t) / 1_000_000);
            Ok(g)
        }
        Err(m) => {
            let line = m.line(set);
            shown(Shown::Missing(line.clone()));
            klog::event!(Error, "console", "bootscreen.picture_missing", set = set, reason = m.word(), detail = m.detail(); "the boot screen shows the steps on a plain ground");
            Err(line)
        }
    }
}

fn begin(chosen: Result<String, Missing>, initramfs: Option<&[u8]>) {
    let size = display::with_frame(|f| (f.width, f.height));
    let Some(still) = bootstill::for_screen(size, &chosen, initramfs) else {
        shown(Shown::Off);
        if let Some((w, h)) = size {
            klog::event!(Info, "console", "bootscreen.skipped", width = w, height = h, art = crate::bootart::ready(); "the scene needs 2560x1440; the text console shows the start");
        }
        return;
    };
    let (w, h) = size.unwrap_or_default();
    let set = chosen.unwrap_or_default();
    ACTIVE.store(true, Ordering::Release);
    SCREEN.store(1, Ordering::Release);
    // The picture's bytes go with the thread: a failed spawn drops them at once.
    if let Err(e) = sched::spawn("bootscreen", sched::Class::Background, move || thread(set, still)) {
        ACTIVE.store(false, Ordering::Release);
        SCREEN.store(3, Ordering::Release);
        shown(Shown::Off);
        klog::event!(Error, "console", "bootscreen.spawn_failed", error = alloc::format!("{e:?}"));
        return;
    }
    klog::event!(Info, "console", "bootscreen.begin", width = w, height = h);
}

/// Ends the boot screen (`reason` for the log); true if it was up. `handed`: a program took the screen (the VT
/// stays dark); else the caller shows the text console (`vt::show_text`).
pub fn stop(reason: &'static str, handed: bool) -> bool {
    if !ACTIVE.swap(false, Ordering::AcqRel) {
        return false;
    }
    SCREEN.store(if handed { 2 } else { 3 }, Ordering::Release);
    klog::event!(Info, "console", "bootscreen.end", reason = reason, drawn = DRAWN.load(Ordering::Acquire));
    true
}

/// Panic/NMI path: off without a lock, an allocation or a log line; true while the text console still has to be
/// painted over the boot picture (the caller calls `panic_repainted` once it did).
pub fn end_for_panic() -> bool {
    if ACTIVE.swap(false, Ordering::AcqRel) {
        SCREEN.store(3, Ordering::Release);
        PANIC_REPAINT.store(true, Ordering::Release);
    }
    PANIC_REPAINT.load(Ordering::Acquire)
}

/// The panic path painted the text console over the boot picture.
pub fn panic_repainted() {
    PANIC_REPAINT.store(false, Ordering::Release);
}

/// The text console still has to be painted over the boot picture after a panic.
pub(crate) fn panic_repaint_pending() -> bool {
    PANIC_REPAINT.load(Ordering::Acquire)
}

/// ktest `in.boot.emergency`: the boot screen's state without its thread (the VT draws nothing meanwhile), so the
/// panic path is tested on every QEMU run, not only at 2560x1440.
pub(crate) fn pretend_up() {
    if !ACTIVE.swap(true, Ordering::AcqRel) {
        SCREEN.store(1, Ordering::Release);
    }
}

/// No desktop in this boot (no render node, no init): the boot screen ends and the text console shows, without a
/// message of its own (the step list says why).
pub fn end_quietly(reason: &'static str) {
    if stop(reason, false) {
        crate::vt::show_text();
    }
}

/// The desktop start gave up (or cannot start): the text console with `message` (console-cmds).
pub fn fallback(reason: &'static str, message: &str) {
    if stop(reason, false) {
        crate::vt::show_text();
    }
    crate::vt::write(message, crate::screen::index_of(crate::FG_WARN));
}

fn screen_name() -> &'static str {
    match SCREEN.load(Ordering::Acquire) {
        1 => "shown",
        2 => "handed",
        3 => "text",
        _ => "off",
    }
}

/// `/proc/bitsos/boot`: the step list for DS-5 (bitscomp continues it) and for MCP/tests.
fn proc_render() -> String {
    let s = *STEPS.lock();
    let mut t = s.proc_text(screen_name(), DRAWN.load(Ordering::Acquire));
    if let Some((set, state)) = SET.lock().clone() {
        t.push_str(&match state {
            Shown::Pending => alloc::format!("set {set} pending\n"),
            Shown::Shown => alloc::format!("set {set} shown\n"),
            Shown::Missing(line) => alloc::format!("set {set} missing {line}\n"),
            Shown::Off => alloc::format!("set {set} off\n"),
        });
    }
    t
}
vfs::procfile!("/proc/bitsos/boot", proc_render);

fn thread(set: String, still: Result<Vec<u8>, Missing>) {
    let t0 = time::now_ns();
    let (rgb, list, missing) = match ground(&set, still) {
        Ok((rgb, list)) => (rgb, list, None),
        Err(line) => (Vec::new(), true, Some(line)),
    };
    let ground = match &missing {
        Some(line) => Ground::Plain(line),
        None => Ground::Picture(&rgb),
    };
    let scene = |w, h| Scene::with(w, h, ground, list);
    let mut drawn: Option<(View, u32, u32)> = None;
    let mut ready_at: Option<u64> = None;
    loop {
        if !active() {
            return;
        }
        let (view, seq, ready) = {
            let (seq, ready) = {
                let s = STEPS.lock();
                (s.seq, s.kernel_ready)
            };
            let need = drawn.is_none() || seq != DRAWN.load(Ordering::Acquire);
            // The copy may be newer than `seq`: then the next poll draws once more, never too little.
            (need.then(|| View::of(&steps())), seq, ready)
        };
        if ready && ready_at.is_none() {
            ready_at = Some(time::now_ns());
        }
        if let Some(v) = view {
            let t = time::now_ns();
            let first = drawn.is_none();
            let changed = drawn.as_ref().and_then(|(old, w, h)| {
                display::with_frame(|f| {
                    // Checked under the frame lock: a `stop` before it never sees a late boot picture.
                    if !active() || (f.width, f.height) != (*w, *h) {
                        return None;
                    }
                    scene(f.width, f.height)?.draw_changes(f, old, &v);
                    Some((f.width, f.height))
                })
                .flatten()
            });
            let size = match changed {
                Some(s) => Some(s),
                None if active() => draw_whole(&v, &scene),
                None => None,
            };
            match size {
                // A program took the screen meanwhile: its scanout, not the console frame (as `vt::present_as`).
                Some(_) if crate::vt::graphics() || !active() => return,
                Some((w, h)) => {
                    display::present();
                    DRAWN.store(seq, Ordering::Release);
                    if first {
                        klog::event!(Info, "console", "bootscreen.drawn", us = (time::now_ns() - t) / 1000, since_begin_ms = (t - t0) / 1_000_000);
                    }
                    drawn = Some((v, w, h));
                }
                None if active() => {
                    // The mode changed to one the scene does not fit: the text console takes over.
                    if stop("size", false) {
                        crate::vt::show_text();
                    }
                    return;
                }
                None => return,
            }
        }
        if ready_at.is_some_and(|r| time::now_ns().saturating_sub(r) > CAP_NS) {
            if stop("timeout", false) {
                crate::vt::show_text();
            }
            return;
        }
        sched::sleep_ns(POLL_NS);
    }
}

/// The whole picture in bands of `BAND_ROWS` rows, the frame lock released between them (B4: the KernelRt input
/// thread waits at most one band). None when the screen ended or the frame no longer fits the scene; a mode
/// change in the middle starts again at the new size.
fn draw_whole<'a>(v: &View, scene_of: &dyn Fn(u32, u32) -> Option<Scene<'a>>) -> Option<(u32, u32)> {
    'size: for _ in 0..4 {
        let (w, h) = display::with_frame(|f| (f.width, f.height))?;
        let scene = scene_of(w, h)?;
        for band in Scene::bands(w, h) {
            let ok = display::with_frame(|f| {
                if !active() {
                    return Some(false);
                }
                if (f.width, f.height) != (w, h) {
                    return None;
                }
                scene.draw_band(f, v, band);
                Some(true)
            })
            .flatten();
            match ok {
                Some(true) => {}
                Some(false) => return None,
                None => continue 'size,
            }
        }
        return Some((w, h));
    }
    None
}
