//! One turn of the desktop's loop (`run` in main.rs), in its order: sleep until something is due, take what came
//! (clients, dma-bufs, `ctl`, the layout, Xwayland), run the timers, draw a frame when one is due and its time came,
//! then tidy up after it. Nothing here allocates per turn; the steps only name the parts of the turn.

use std::time::Duration;

use smithay::reexports::wayland_server::Display;

use crate::backend::fbdev::Fbdev;
use crate::render::Composer;
use crate::state::App;
use crate::{GPU_POLL, GpuSide, aim_frame, bootmark, clients, ctl, db_shot, leave_gpu, pacer, report, spin, xwayland};

/// The loop's frame clock: when the next frame is due, the output's frame period and one vblank's phase, and
/// whether the last frame's GPU work outlasted its wait (`render_gl::GPU_WAIT`).
pub struct Pace {
    pub next_frame: Duration,
    pub period: Duration,
    pub phase: Duration,
    pub gpu_late: bool,
}

/// Arms the frame timer for the earliest thing due; the loop then sleeps until it, a client, an input device or
/// the control socket wakes it (at most 1 s: the cap reaps children). The time it looked, on the frame clock.
pub fn sleep_until_due(app: &mut App, gpu: &GpuSide, pace: &Pace, guard: &mut spin::Guard, pacer: &mut pacer::Pacer) -> Duration {
    // A screenshot waiting for its frame (`ctl::run_queue`) keeps the frame timer on until it is taken.
    let busy = app.needs_frame || app.layout_dirty || app.shot_wait.is_some();
    // Asleep until a client, an input device, the control socket or the frame timer wakes us, or a ping, a
    // "hung" deadline or a SIGKILL is due; the 1 s cap reaps children.
    let mono_now = pacer::now();
    gpu.turn(mono_now);
    let (frame, gpu_look) = frame_wakes(busy || app.anim.running(mono_now, &app.theme), pace, mono_now);
    let wake = spin::earliest(&[
        (frame, "frame"),
        (app.answer_due(), "answer"),
        (app.ending_due(), "ending"),
        (app.status.due(), "status"),
        (app.session.due, "session"),
        (app.notice_tick(mono_now), "notice"),
        (app.habit_hint_tick(mono_now), "hint"),
        (app.min_close_tick(mono_now), "min-close"),
        (app.veil_next, "veil"),
        (app.repeat_due(), "repeat"),
        (app.assist_due(), "assist"),
        (app.pad_due(), "pad"),
        (app.sofa_due(), "sofa"),
        (app.desk.reveal.due(), "reveal"),
        (app.launches.due(), "launches"),
        (app.install_due(), "install"),
        (app.crash_due(), "crash"),
        (app.confirm_due(), "confirm"),
        (app.tv_due(), "tv"),
        (app.fx.due(), "fx"),
        (gpu_look, "gpu"),
    ]);
    if let Some(line) = guard.turn(mono_now, wake, app.stats.frames, app.woke, &mut app.stats) {
        eprintln!("bitscomp: {line}");
    }
    if pacer.arm(wake.map(|(t, _)| t)) {
        app.stats.timer_sets += 1;
    }
    mono_now
}

/// When the frame timer and the look at late GPU work wake the loop: a frame wanted wakes it at its time, but never
/// while the GPU is late (no frame is drawn then, `frame_due`; its time is past and would wake the loop on every turn);
/// the look every `GPU_POLL` wakes it instead, until the work is done.
fn frame_wakes(wanted: bool, pace: &Pace, mono: Duration) -> (Option<Duration>, Option<Duration>) {
    if pace.gpu_late { (None, Some(mono + GPU_POLL)) } else { (wanted.then_some(pace.next_frame), None) }
}

/// After the event loop's dispatch: the clients' requests, the dma-bufs to check, the control socket's lines, the
/// picture Durchblick asked for, the lock and the cursor, the layout, and the X11 windows' turn.
pub fn take_what_came(display: &mut Display<App>, app: &mut App, comp: &mut dyn Composer, missed: &mut clients::Missed, mono_now: Duration) {
    if let Err(e) = display.dispatch_clients(app) {
        eprintln!("bitscomp: dispatching clients: {e}");
    }
    clients::read_missed(display, app, missed, mono_now);
    // WY-16: new dma-bufs checked by the renderer, answered before this turn's flush.
    comp.dmabuf_turn(app);
    ctl::run_queue(app, comp);
    // DB3: the picture Durchblick asked for, from the frame on the screen.
    db_shot::take(app, comp);
    app.lock_sync();
    // WY-11: a new shape (a client's set_cursor, a commit of its cursor surface) goes to the cursor now.
    app.cursor_sync();
    if app.layout_dirty {
        app.apply_layout();
    }
    // WY-3: the X11 windows' places, focus and closes go to Xwayland before the frame.
    xwayland::turn(app);
}

/// Every timer's tick at `mono`; those that change the picture ask for a frame.
pub fn tick(app: &mut App, mono: Duration) {
    if app.answer_tick(mono) {
        // WY-13: the ping leaves now, not after a render that may take long (0.67 s were seen).
        clients::flush_all(&mut app.dh);
    }
    app.ending_tick(mono);
    // Wave 62: the portal link's new and closed file dialog requests.
    app.dialog_turn();
    if app.status.tick(mono) {
        app.chrome_dirty();
    }
    app.session_tick(mono);
    app.theme_auto_tick(mono);
    app.notice_tick(mono);
    app.repeat_tick(mono);
    app.assist_tick(mono);
    app.pad_tick(mono);
    app.sofa_tick(mono);
    app.reveal_tick(mono);
    if app.launches.tick(mono) {
        app.needs_frame = true;
    }
    app.install_tick(mono);
    app.crash_tick(mono);
    app.confirm_tick(mono);
    app.tv_tick(mono);
    if app.fx.tick(mono) {
        app.needs_frame = true;
    }
    // A hung window's veil counts its seconds; a "Warten" runs out.
    if app.veil_next.is_some_and(|d| mono >= d) {
        app.needs_frame = true;
    }
    app.veil_next = app.veil_due(mono);
    if app.anim.running(mono, &app.theme) {
        app.needs_frame = true;
    }
}

/// The frame, when one is asked for and its time came: aimed into the hidden scanout window, rendered, the clients
/// told, presented, and the next frame's time. An error when the frame has no way to the screen.
pub fn frame_if_due(app: &mut App, backend: &mut Fbdev, comp: &mut dyn Composer, gpu: &GpuSide, pace: &mut Pace, mono: Duration) -> Result<(), String> {
    if !frame_due(app.needs_frame, pace, mono) {
        return Ok(());
    }
    app.needs_frame = false;
    // After an idle stretch the frame is drawn at once, with its true time.
    app.frame_time = pacer::frame_time(pace.next_frame, mono, pace.period);
    // WY-17: into the hidden scanout window (may wait for the last flip).
    aim_frame(app, backend, comp, gpu).map_err(|e| format!("scanout: {e}"))?;
    let damage = comp.render(app);
    // WY-21: the frame callbacks and buffer releases leave before a present that waits for the flip. Sent
    // after it, a client heard of the frame a refresh late, its next buffer missed the frame drawn right after
    // the flip, and on a desktop that draws every refresh it got every second one: 30 a second (glxgears through
    // Xwayland on the Mini-PC, wy/86).
    clients::flush_all(&mut app.dh);
    gpu.waiting(true);
    if !damage.is_empty() {
        let t0 = std::time::Instant::now();
        backend.present(&damage);
        app.stats.present += t0.elapsed();
        bootmark::presented(comp.renderer());
    }
    gpu.waiting(false);
    // The windows ended with this flip: the next frame takes new ones and draws them whole.
    if backend.scanout_left() {
        app.needs_frame = true;
    }
    if let Some((p, ph)) = backend.pacing() {
        (pace.period, pace.phase) = (p, ph);
        app.refresh = p;
    }
    pace.next_frame = pacer::next_frame(app.frame_time, pacer::now(), pace.period, pace.phase);
    Ok(())
}

/// Whether a frame is drawn now: one is asked for, its time came, and the last frame's GPU work has finished. W67:
/// while it has not (a job path that waits on a lock in a jam), a new frame would only queue more work behind it and
/// hold the loop up to `render_gl::GPU_WAIT` each; the picture stays the last good one and the frame asked for is drawn
/// once the work is done (`after_frame`).
fn frame_due(asked: bool, pace: &Pace, mono: Duration) -> bool {
    asked && !pace.gpu_late && mono >= pace.next_frame
}

/// After the frame: the space and popups tidied, ended children reaped, the replaced buffers given back, a late or
/// lost GPU looked at (a new renderer after a reset the device lived through), and what is queued sent. An error
/// ends the desktop.
pub fn after_frame(app: &mut App, comp: &mut Box<dyn Composer>, backend: &mut Fbdev, gpu: &mut GpuSide, pace: &mut Pace) -> Result<(), String> {
    app.space.refresh();
    app.popups.cleanup();
    app.reap_children();
    app.prune_pending();
    // WY-16: after the frame (its draw has finished) the replaced buffers go back.
    app.dma.gpu_busy = !comp.gpu_idle();
    // WY-19: a frame that outlasted `GPU_WAIT` was not flipped: once the GPU is done the next frame shows it, even
    // when nothing else asks for one (a first blur on a cold shader cache).
    if pace.gpu_late && !app.dma.gpu_busy {
        app.needs_frame = true;
    }
    pace.gpu_late = app.dma.gpu_busy;
    let now = pacer::now();
    if let Some((level, name, fields)) = gpu.note_late(pace.gpu_late, now) {
        report::emit(level, name, &fields);
    }
    if let Some(why) = gpu.lost(&mut **comp, now) {
        leave_gpu(app, comp, backend, gpu, &why)?;
        pace.gpu_late = false;
    }
    app.give_back();
    clients::flush_all(&mut app.dh);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame asked for and due is drawn, but not while the last frame's GPU work is late; it is drawn once that work
    /// is done. Fails with the old loop, which drew (and waited up to 250 ms on) every frame behind a late one.
    #[test]
    fn no_frame_is_drawn_behind_late_gpu_work() {
        let ms = Duration::from_millis;
        let mut pace = Pace { next_frame: ms(100), period: ms(16), phase: Duration::ZERO, gpu_late: false };
        assert!(frame_due(true, &pace, ms(100)));
        assert!(!frame_due(true, &pace, ms(99)), "not before its time");
        assert!(!frame_due(false, &pace, ms(200)), "not unasked");
        pace.gpu_late = true;
        assert!(!frame_due(true, &pace, ms(200)), "not behind late GPU work");
        pace.gpu_late = false;
        assert!(frame_due(true, &pace, ms(200)));
    }

    /// While the GPU is late the frame timer is not armed (a frame's time, already past and never moved, would wake the
    /// loop at once on every turn: it spins for the whole jam) and only the look every `GPU_POLL` wakes it; once the
    /// work is done a wanted frame wakes it at its time again. Fails if the frame wake ignores the late GPU.
    #[test]
    fn late_gpu_work_wakes_the_loop_by_its_look_not_by_the_frame() {
        let ms = Duration::from_millis;
        let mut pace = Pace { next_frame: ms(100), period: ms(16), phase: Duration::ZERO, gpu_late: true };
        assert_eq!(frame_wakes(true, &pace, ms(500)), (None, Some(ms(500) + GPU_POLL)));
        pace.gpu_late = false;
        assert_eq!(frame_wakes(true, &pace, ms(500)), (Some(ms(100)), None));
        assert_eq!(frame_wakes(false, &pace, ms(500)), (None, None));
    }
}
