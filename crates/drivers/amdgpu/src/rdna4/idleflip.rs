//! Wave 58 (DI): the card's flip engine with DC's idle optimisation in front of it, between the hang's door and the
//! pair (`flipoff::ENGINE` is `Door<IdleFlip<Provider>>`), so the 780M's engine, `scanflip::Flips` and the pair's
//! sequences stay as they were. Linux leaves idle before any commit writes the display (the vblank enable of a
//! flip: `amdgpu_dm_crtc_vblank_control_worker` EXIT_IDLE_REQUESTED, amdgpu_dm_crtc.c:225-253, then
//! `dc_allow_idle_optimizations(false)`), and so does every call here that writes a display register or the buffer
//! shown:
//!
//! | call | writes | idle |
//! |---|---|---|
//! | `commit`, `direct_flip` | the flip's registers | left first (`Idle::busy`) |
//! | `present_shown` | the shown buffer from the CPU (console, kernel pointer, panic) | left first, never sleeping (`busy_try`); Linux never writes a scanned buffer from the CPU, its fbdev commits after a write (row `idle-cpu-writes`) |
//! | `begin`, `direct_begin`, `wait`, `vblank`, `shown`, `read_window`, `direct_buffer` | the hidden buffer, or reads | none: register reads and the hidden buffer need no exit |
//! | the cursor | nothing (no hardware cursor on the RX 9070 XT yet: NoDevice) | none: Linux's BEGIN/END_CURSOR_UPDATE come with a cursor |
//!
//! Without an idle path (not attached, stopped) every call goes through unchanged.

use super::idleshared::Idle;
use super::runhw::RegIo;
use super::vramio::Vram;
use core::ops::Deref;
use devmodel::DevError;
use devmodel::display::{DisplayDevice, Fence};
use gopfb::fbdev::flip::{CursorError, DirectBuffer, DirectFrame, FlipError, ScanoutFlip, Vblank};

pub struct IdleFlip<P: ScanoutFlip + 'static, R: 'static, V: 'static> {
    inner: &'static P,
    idle: fn() -> Option<&'static Idle<R, V>>,
    now: fn() -> u64,
}

impl<P: ScanoutFlip + 'static, R: 'static, V: 'static> IdleFlip<P, R, V> {
    pub const fn new(inner: &'static P, idle: fn() -> Option<&'static Idle<R, V>>, now: fn() -> u64) -> IdleFlip<P, R, V> {
        IdleFlip { inner, idle, now }
    }
}

impl<P, R, V> ScanoutFlip for IdleFlip<P, R, V>
where
    P: ScanoutFlip + 'static,
    R: Deref<Target: RegIo> + Send + Sync + 'static,
    V: Deref<Target: Vram> + Send + Sync + 'static,
{
    fn ready(&self) -> bool {
        self.inner.ready()
    }
    fn active(&self) -> bool {
        self.inner.active()
    }
    fn present_shown(&self, src: &[u32], stride: u32, rect: (u32, u32, u32, u32)) -> Result<Fence, DevError> {
        let _busy = (self.idle)().map(|i| i.busy_try((self.now)()));
        self.inner.present_shown(src, stride, rect)
    }
    fn begin(&self, src: &[u32], stride: u32) -> Result<&dyn DisplayDevice, FlipError> {
        self.inner.begin(src, stride)
    }
    fn commit(&self) -> Result<u64, FlipError> {
        let _busy = (self.idle)().map(|i| i.busy((self.now)()));
        self.inner.commit()
    }
    fn wait(&self, seq: u64) -> Result<(), FlipError> {
        self.inner.wait(seq)
    }
    fn vblank(&self) -> Option<Vblank> {
        self.inner.vblank()
    }
    fn direct_buffer(&self, window: usize) -> Option<DirectBuffer> {
        self.inner.direct_buffer(window)
    }
    fn direct_begin(&self) -> Result<DirectFrame, FlipError> {
        self.inner.direct_begin()
    }
    fn direct_flip(&self, window: usize) -> Result<u64, FlipError> {
        let _busy = (self.idle)().map(|i| i.busy((self.now)()));
        self.inner.direct_flip(window)
    }
    fn shown(&self) -> Option<usize> {
        self.inner.shown()
    }
    fn read_window(&self, window: usize, rect: (u32, u32, u32, u32), dst: &mut [u32]) -> bool {
        self.inner.read_window(window, rect, dst)
    }
    fn cursor_ready(&self) -> bool {
        self.inner.cursor_ready()
    }
    fn cursor_image(&self, w: u32, h: u32, hot: (u32, u32), straight: bool, px: &[u32], at: (i32, i32)) -> Result<(), CursorError> {
        self.inner.cursor_image(w, h, hot, straight, px, at)
    }
    fn cursor_move(&self, at: (i32, i32)) -> Result<(), CursorError> {
        self.inner.cursor_move(at)
    }
    fn cursor_hide(&self) -> Result<(), CursorError> {
        self.inner.cursor_hide()
    }
}
