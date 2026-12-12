//! WY-17 and WY-21: the GPU the frame loop draws on: the windows a frame is aimed into, the watch on the device
//! (`gpu_watch`) and the new renderer after a reset the device lived through. Out of main.rs so it stays below its
//! size (wave 62).

use std::time::Duration;

use crate::backend::fbdev::Fbdev;
use crate::state::App;
use svcevents::Level;

use crate::{backend, dmabuf, gpu_watch, pacer, render};

/// WY-17: the window this frame is drawn into. When the windows of this hold ended (a refused pan, a screen that went
/// back) or the picture has none (a new one after a reset or a mode change), they are taken again (`scanout::start`);
/// an error when that fails, since frames have no other way to the screen.
pub(crate) fn aim_frame(app: &App, backend: &mut Fbdev, comp: &mut dyn render::Composer, gpu: &GpuSide) -> Result<(), String> {
    for _ in 0..2 {
        gpu.waiting(true);
        let aim = backend.scanout_frame();
        gpu.waiting(false);
        if aim.is_some_and(|a| comp.aim(app, a)) {
            return Ok(());
        }
        backend.end_direct("the picture has no windows of this hold");
        backend.scanout_left();
        backend::scanout::start(backend, comp)?;
    }
    Err("the windows just taken again have ended at once".into())
}

/// WY-21: what the loop knows of the GPU it draws on (`gpu_watch`).
pub(crate) struct GpuSide {
    watch: Option<gpu_watch::Watch>,
    node: String,
    late: Late,
    next_reset_look: Duration,
    /// GLES renderers made after a reset the device lived through.
    rebuilds: u32,
}

/// How many times a reset the device lived through gets a new GLES renderer before the desktop ends.
const GPU_REBUILDS: u32 = 2;

/// W67: whether the GPU's work on the frames is late, since when, and whether the journal heard of it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Late {
    No,
    Since(Duration),
    /// Late past `gpu_watch::LATE`: said once, the desktop waits.
    Said(Duration),
}

impl GpuSide {
    pub(crate) fn new(node: String) -> GpuSide {
        let watch = gpu_watch::Watch::start(&node);
        GpuSide { watch, node, late: Late::No, next_reset_look: Duration::ZERO, rebuilds: 0 }
    }

    pub(crate) fn turn(&self, now: Duration) {
        if let Some(w) = &self.watch {
            w.turn(now);
        }
    }

    /// A wait on the display (the last flip, a present) begins or ends: `gpu_watch::STALL` counts only these.
    pub(crate) fn waiting(&self, on: bool) {
        if let Some(w) = &self.watch {
            w.waiting(on.then(pacer::now));
        }
    }

    /// Why this renderer cannot draw on, once one of the signs says so. Late GPU work is none of them (`note_late`).
    pub(crate) fn lost(&mut self, comp: &mut dyn render::Composer, now: Duration) -> Option<String> {
        if let Some(why) = self.watch.as_ref().and_then(gpu_watch::Watch::lost) {
            return Some(why);
        }
        if now >= self.next_reset_look {
            self.next_reset_look = now + gpu_watch::LOOK_EVERY;
            return comp.gpu_reset();
        }
        None
    }

    /// W67: GPU work late past `gpu_watch::LATE` no longer ends the desktop. In the Steam jam of 03.12. amdgpu's job
    /// path waited on a lock (`gx hw.chain_busy`) and bitscomp ended 12.8 s after the first late frame, though the
    /// device was fine: work that waits is not a lost GPU. The desktop keeps its last picture, draws nothing new
    /// meanwhile (`frame_loop::frame_due`), says so once, and once more with how long it waited when the work is
    /// done. A GPU that is really gone or reset is the driver's to judge, and its signs stay: the GL context's reset,
    /// the node that no longer opens, the present stuck past `gpu_watch::STALL`. Both lines are Error, so the journal
    /// at the Mini-PC's loglevel error keeps why the picture stands still. This only notes the state; the event to
    /// send (level, name, fields), if one is due, is the caller's (`frame_loop::after_frame`). Nothing here blocks.
    pub(crate) fn note_late(&mut self, late: bool, now: Duration) -> Option<(Level, &'static str, String)> {
        let (next, said) = match (self.late, late) {
            (Late::No, true) => (Late::Since(now), None),
            (Late::Since(t), true) if gpu_watch::late(t, now) => {
                let why = svcevents::q("the GPU has not finished a frame; the desktop keeps its picture and waits");
                (Late::Said(t), Some((Level::Error, "gpu.waiting", format!("for_s={} why={why}", gpu_watch::LATE.as_secs()))))
            }
            (Late::Said(t), false) => (Late::No, Some((Level::Error, "gpu.going_on", format!("waited_ms={}", now.saturating_sub(t).as_millis())))),
            (l, true) => (l, None),
            (_, false) => (Late::No, None),
        };
        self.late = next;
        said
    }
}

/// WY-21: a reset the device lived through (its node opens, the GL context alone was lost) gets a new GLES renderer in
/// this process, so every client keeps its window; the windows are taken again at the next frame (`aim_frame`). Any
/// other loss, or one reset too many, ends the desktop with the line why. The old compositor is never dropped: its
/// teardown would wait on a driver that may not answer. A present that waits for ever is `gpu_watch`'s stall; GPU work that
/// is only late is waited for (`GpuSide::note_late`).
pub(crate) fn leave_gpu(app: &mut App, comp: &mut Box<dyn render::Composer>, backend: &mut Fbdev, gpu: &mut GpuSide, why: &str) -> Result<(), String> {
    let recovered = why.starts_with("the GL context") && gpu.rebuilds < GPU_REBUILDS && gpu_watch::look_within(&gpu.node, Duration::from_secs(1)) == gpu_watch::Look::Opens;
    if !recovered {
        return Err(format!("gpu: {why}: the desktop ends, the console takes the screen back"));
    }
    eprintln!("bitscomp: gpu: {why}: the desktop goes on with a new gles renderer, the windows stay");
    backend.end_direct("the GPU was reset");
    backend.scanout_left();
    let fresh = render::make(app)?;
    std::mem::forget(std::mem::replace(comp, fresh));
    gpu.rebuilds += 1;
    gpu.late = Late::No;
    app.dma.gpu_busy = false;
    dmabuf::renew(app, &**comp);
    app.needs_frame = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side() -> GpuSide {
        GpuSide { watch: None, node: String::new(), late: Late::No, next_reset_look: Duration::ZERO, rebuilds: 0 }
    }

    /// Frames late for a minute (amdgpu's job path waiting on a lock in a jam) are said once past `LATE`, once more
    /// with the wait when the work is done, and again for the next long wait, each at Error so the journal at loglevel
    /// error keeps it. That late work cannot end the desktop is `lost`'s signature: it no longer hears of it. Fails if
    /// the wait is said on every turn, not at all, or at Warn, which the Mini-PC's journal drops.
    #[test]
    fn late_gpu_work_is_waited_for_and_said_once() {
        let s = Duration::from_secs;
        let mut g = side();
        let mut said = Vec::new();
        let mut note = |g: &mut GpuSide, late, now| said.extend(g.note_late(late, now));
        for t in 0..=60 {
            note(&mut g, true, s(100 + t));
        }
        note(&mut g, false, s(161));
        // A short late stretch (a cold blur) is not said.
        note(&mut g, true, s(170));
        note(&mut g, false, s(172));
        note(&mut g, true, s(200));
        note(&mut g, true, s(200) + gpu_watch::LATE + Duration::from_millis(1));
        let waiting = (Level::Error, "gpu.waiting", format!("for_s={} why=\"the GPU has not finished a frame; the desktop keeps its picture and waits\"", gpu_watch::LATE.as_secs()));
        assert_eq!(said, [waiting.clone(), (Level::Error, "gpu.going_on", "waited_ms=61000".to_string()), waiting], "the next long wait is said again");
    }
}
