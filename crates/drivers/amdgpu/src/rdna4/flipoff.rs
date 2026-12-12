//! Wave 47 (BW, HG): the card's flip as gopfb's engine, with the one switch Georg's hang rule needs (row
//! `hang-picture`, Georg decides): once the card hung, no frame goes through the pair any more and the firmware's
//! picture, the console's own buffer, is shown again, so the console's line can be seen (fbdev then copies into the
//! GOP framebuffer, as on a machine without an engine). Every call counts itself in while it runs (`Door`); `shut`
//! closes the door at once, `give_up` waits until the calls inside have left and only then orders A0
//! (`Scanout::restore`, the Quiesce's writes), so no flip ordered in the same moment lands after it.
//!
//! The wait is bounded by what one call inside may take: the longest, `direct_begin`, waits for the last flip and
//! then for the hidden window's busy mark, each at most `LATE_NS`, and a register read of the display answers even
//! when GFX hung. A call still inside after twice that does not come out by its own waits: the picture is then not
//! given back (a restore under it could be overtaken by its flip), and the reason says so.

use super::cardflip::get;
use crate::scanout::{Clock, LATE_NS, reg_error_text};
use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use devmodel::DevError;
use devmodel::display::{DisplayDevice, Fence};
use gopfb::fbdev::flip::{CursorError, DirectBuffer, DirectFrame, FlipError, ScanoutFlip, Vblank};

/// How long `give_up` waits for the calls inside (see the head).
pub const LEAVE_NS: u64 = 4 * LATE_NS;
const POLL_NS: u64 = 1_000_000;

/// A flip engine behind the hang's door.
pub struct Door<P: ScanoutFlip + 'static> {
    inner: &'static P,
    off: AtomicBool,
    inside: AtomicUsize,
}

/// One call inside the pair (also one step of the round's test picture, `cardpicture::show`'s gate).
pub struct In<'a>(&'a AtomicUsize);

impl Drop for In<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl<P: ScanoutFlip + 'static> Door<P> {
    pub const fn new(inner: &'static P) -> Door<P> {
        Door { inner, off: AtomicBool::new(false), inside: AtomicUsize::new(0) }
    }

    /// SeqCst on both sides: a call that finds the door open is counted before `give_up` looks at the count.
    pub fn enter(&self) -> Option<In<'_>> {
        self.inside.fetch_add(1, Ordering::SeqCst);
        let i = In(&self.inside);
        (!self.off.load(Ordering::SeqCst)).then_some(i)
    }

    /// No call goes through any more (any context; at once).
    pub fn shut(&self) {
        self.off.store(true, Ordering::SeqCst);
    }

    /// The door shut, the calls inside gone (within `LEAVE_NS` on `clock`), then `restore` once (thread context).
    pub fn give_up(&self, clock: &dyn Clock, restore: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        self.shut();
        let t0 = clock.now_ns();
        loop {
            let n = self.inside.load(Ordering::SeqCst);
            if n == 0 {
                return restore();
            }
            if clock.now_ns().saturating_sub(t0) >= LEAVE_NS {
                return Err(format!("{n} flip calls did not leave in {} ms: the picture was not given back", LEAVE_NS / 1_000_000));
            }
            clock.sleep_ns(POLL_NS);
        }
    }
}

/// gopfb's view of the card's pair (`cardflip::install` puts it into gopfb's slot), with DC's idle optimisation in
/// front of the pair (wave 58, `idleflip`).
pub static ENGINE: Door<super::cardidle::Engine> = Door::new(&super::cardidle::FLIP);

/// The hang on the card: the door shut, the calls inside gone, idle left as before a commit (wave 58: the DMUB's
/// CAB disallowed before a display register is written), the firmware's picture shown again.
pub fn give_up() -> Result<(), String> {
    ENGINE.give_up(&crate::live::KClock, || {
        let pair = get().ok_or("the card does not flip: the console's picture is shown already")?;
        let idle = super::cardidle::leave_for_hang();
        let shown = pair.restore().map_err(reg_error_text);
        match (idle, shown) {
            (Ok(()), r) => r,
            (Err(i), Ok(())) => Err(format!("the picture is back, but {i}")),
            (Err(i), Err(r)) => Err(format!("{r}; {i}")),
        }
    })
}

impl<P: ScanoutFlip + 'static> ScanoutFlip for Door<P> {
    fn ready(&self) -> bool {
        self.enter().is_some_and(|_in| self.inner.ready())
    }
    fn active(&self) -> bool {
        self.enter().is_some_and(|_in| self.inner.active())
    }
    fn present_shown(&self, src: &[u32], stride: u32, rect: (u32, u32, u32, u32)) -> Result<Fence, DevError> {
        let _in = self.enter().ok_or(DevError::Unsupported)?;
        self.inner.present_shown(src, stride, rect)
    }
    fn begin(&self, src: &[u32], stride: u32) -> Result<&dyn DisplayDevice, FlipError> {
        let _in = self.enter().ok_or(FlipError::Off)?;
        self.inner.begin(src, stride)
    }
    fn commit(&self) -> Result<u64, FlipError> {
        let _in = self.enter().ok_or(FlipError::Off)?;
        self.inner.commit()
    }
    fn wait(&self, seq: u64) -> Result<(), FlipError> {
        let _in = self.enter().ok_or(FlipError::Off)?;
        self.inner.wait(seq)
    }
    fn vblank(&self) -> Option<Vblank> {
        let _in = self.enter()?;
        self.inner.vblank()
    }
    fn direct_buffer(&self, window: usize) -> Option<DirectBuffer> {
        let _in = self.enter()?;
        self.inner.direct_buffer(window)
    }
    fn direct_begin(&self) -> Result<DirectFrame, FlipError> {
        let _in = self.enter().ok_or(FlipError::Off)?;
        self.inner.direct_begin()
    }
    fn direct_flip(&self, window: usize) -> Result<u64, FlipError> {
        let _in = self.enter().ok_or(FlipError::Off)?;
        self.inner.direct_flip(window)
    }
    fn shown(&self) -> Option<usize> {
        let _in = self.enter()?;
        self.inner.shown()
    }
    fn read_window(&self, window: usize, rect: (u32, u32, u32, u32), dst: &mut [u32]) -> bool {
        self.enter().is_some_and(|_in| self.inner.read_window(window, rect, dst))
    }
    fn cursor_ready(&self) -> bool {
        self.enter().is_some_and(|_in| self.inner.cursor_ready())
    }
    fn cursor_image(&self, w: u32, h: u32, hot: (u32, u32), straight: bool, px: &[u32], at: (i32, i32)) -> Result<(), CursorError> {
        let _in = self.enter().ok_or(CursorError::NoDevice)?;
        self.inner.cursor_image(w, h, hot, straight, px, at)
    }
    fn cursor_move(&self, at: (i32, i32)) -> Result<(), CursorError> {
        let _in = self.enter().ok_or(CursorError::NoDevice)?;
        self.inner.cursor_move(at)
    }
    fn cursor_hide(&self) -> Result<(), CursorError> {
        let _in = self.enter().ok_or(CursorError::NoDevice)?;
        self.inner.cursor_hide()
    }
}
