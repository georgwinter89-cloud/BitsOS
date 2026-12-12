//! GX-3, wave 46 (DF): gopfb's view of a scanout pair (`gopfb::fbdev::flip::ScanoutFlip`) for any display engine's
//! sequences: the 780M's (`live`, installed by its initcall) and the RX 9070 XT's (`rdna4::cardflip`, whose install
//! is wave 47's). Every call goes to the pair the engine took over, or answers "off" while there is none; the
//! cursor answers NoDevice where the pair has no hardware cursor (the RX 9070 XT's has none yet).

use crate::cursor::{self, CursorError, Shape};
use crate::flip::{Rw, Seq};
use crate::scanout::{Clock, Scanout};
use devmodel::DevError;
use devmodel::display::{DisplayDevice, Fence};
use gopfb::fbdev::flip::{CursorError as FbCursorError, DirectBuffer, DirectFrame, FlipError, ScanoutFlip, Vblank};

/// The pair as `get` finds it (never builds; any context).
pub struct Flips<R: Rw + 'static, C: Clock + 'static, S: Seq<R> + 'static> {
    get: fn() -> Option<&'static Scanout<R, C, S>>,
}

impl<R: Rw + 'static, C: Clock + 'static, S: Seq<R> + 'static> Flips<R, C, S> {
    pub const fn new(get: fn() -> Option<&'static Scanout<R, C, S>>) -> Self {
        Flips { get }
    }

    fn pair(&self) -> Option<&'static Scanout<R, C, S>> {
        (self.get)()
    }

    fn cursor_pair(&self) -> Result<&'static Scanout<R, C, S>, FbCursorError> {
        self.pair().ok_or(CursorError::NoDevice("no display engine taken over")).map_err(fb_cursor_error)
    }
}

impl<R: Rw + 'static, C: Clock + 'static, S: Seq<R> + 'static> ScanoutFlip for Flips<R, C, S> {
    fn ready(&self) -> bool {
        self.pair().is_some()
    }
    fn active(&self) -> bool {
        self.pair().is_some()
    }
    fn present_shown(&self, src: &[u32], stride: u32, rect: (u32, u32, u32, u32)) -> Result<Fence, DevError> {
        self.pair().ok_or(DevError::Unsupported)?.present_shown(src, stride, rect)
    }
    fn begin(&self, src: &[u32], stride: u32) -> Result<&dyn DisplayDevice, FlipError> {
        let d: &dyn DisplayDevice = self.pair().ok_or(FlipError::Off)?.begin(src, stride)?;
        Ok(d)
    }
    fn commit(&self) -> Result<u64, FlipError> {
        self.pair().ok_or(FlipError::Off)?.commit()
    }
    fn wait(&self, seq: u64) -> Result<(), FlipError> {
        self.pair().ok_or(FlipError::Off)?.wait(seq)
    }
    fn vblank(&self) -> Option<Vblank> {
        self.pair()?.vblank()
    }
    fn direct_buffer(&self, window: usize) -> Option<DirectBuffer> {
        self.pair()?.direct_buffer(window)
    }
    fn direct_begin(&self) -> Result<DirectFrame, FlipError> {
        self.pair().ok_or(FlipError::Off)?.direct_begin()
    }
    fn direct_flip(&self, window: usize) -> Result<u64, FlipError> {
        self.pair().ok_or(FlipError::Off)?.direct_flip(window)
    }
    fn shown(&self) -> Option<usize> {
        Some(self.pair()?.shown())
    }
    fn read_window(&self, window: usize, rect: (u32, u32, u32, u32), dst: &mut [u32]) -> bool {
        self.pair().is_some_and(|s| s.read_window(window, rect, dst))
    }
    fn cursor_ready(&self) -> bool {
        self.pair().is_some_and(|s| s.cursor_ready())
    }
    fn cursor_image(&self, w: u32, h: u32, hot: (u32, u32), straight: bool, px: &[u32], at: (i32, i32)) -> Result<(), FbCursorError> {
        let alpha = if straight { cursor::Alpha::Straight } else { cursor::Alpha::Premultiplied };
        let shape = Shape::new(w, h, hot.0, hot.1, alpha).map_err(fb_cursor_error)?;
        self.cursor_pair()?.cursor_image(shape, px, at).map_err(fb_cursor_error)
    }
    fn cursor_move(&self, at: (i32, i32)) -> Result<(), FbCursorError> {
        self.cursor_pair()?.cursor_move(at).map_err(fb_cursor_error)
    }
    fn cursor_hide(&self) -> Result<(), FbCursorError> {
        self.cursor_pair()?.cursor_hide().map_err(fb_cursor_error)
    }
}

fn fb_cursor_error(e: CursorError) -> FbCursorError {
    match e {
        CursorError::NoDevice(_) => FbCursorError::NoDevice,
        CursorError::Invalid(_) => FbCursorError::Invalid,
        CursorError::Busy => FbCursorError::Busy,
        CursorError::Reg(_) => FbCursorError::Failed,
    }
}
