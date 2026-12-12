//! GX-5a: the hardware cursor on the pair's one pipe, its register sequences under the pair lock.

use super::*;

impl<R: Rw, C: Clock, S: Seq<R>> Scanout<R, C, S> {
    /// The one pipe the cursor is on (a split pipe would need the cursor per viewport: software pointer).
    fn cursor_pipe(&self) -> Result<(&cursor::Buf, &Pipe), CursorError> {
        let buf = self.cursor_buf.as_ref().ok_or(CursorError::NoDevice("no cursor buffer"))?;
        match self.pipes.as_slice() {
            [p] => Ok((buf, p)),
            _ => Err(CursorError::NoDevice("the display spans more than one pipe")),
        }
    }

    /// GX-5a: a hardware cursor is there (a buffer, one pipe); any context, lock-free.
    pub fn cursor_ready(&self) -> bool {
        self.cursor_pipe().is_ok()
    }

    /// GX-5a: a new cursor image (`px`: `shape.w` x `shape.h`, row by row), shown with its hotspot on `tip`
    /// (plane pixels, may be off the screen). Thread context; the pixels are written outside the pair lock.
    pub fn cursor_image(&self, shape: Shape, px: &[u32], tip: (i32, i32)) -> Result<(), CursorError> {
        let (buf, p) = self.cursor_pipe()?;
        let r = buf.with_image(&shape, px, |addr| {
            let mut g = self.pair.lock();
            self.cursor_used.store(true, Ordering::Release);
            // Under the pair lock: a GX-4 `set_size` stores the size before its `cursor_follow` takes the lock,
            // so either this placement sees the new size or the follow runs after it.
            let view = self.size();
            g.image(&self.regs, p, addr, shape, tip, view)
        });
        match r {
            Ok(()) => klog::event!(Info, "dcn", "cursor.image", w = shape.w, h = shape.h, pitch = shape.pitch(),
                hot_x = shape.hot_x, hot_y = shape.hot_y, x = tip.0, y = tip.1; "hardware cursor image set"),
            Err(e) => klog::event!(Warn, "dcn", "cursor.image_failed", error = alloc::format!("{e:?}")),
        }
        r
    }

    /// GX-5a: the pointer moved to `tip` (shows the cursor again after a hide). Any context but Quiesce: the
    /// pair lock, a few register writes, no allocation, no log on success.
    pub fn cursor_move(&self, tip: (i32, i32)) -> Result<(), CursorError> {
        self.cursor_pipe()?;
        let mut g = self.pair.lock();
        // Read under the pair lock (see `cursor_image`): a switch in between cannot leave a stale placement.
        let view = self.size();
        let r = g.moved(&self.regs, tip, view);
        drop(g);
        if let Err(CursorError::Reg(e)) = r {
            klog::event!(Warn, "dcn", "cursor.move_failed", error = alloc::format!("{e:?}"));
        }
        r
    }

    /// GX-5a: hides the cursor until the next image or move.
    pub fn cursor_hide(&self) -> Result<(), CursorError> {
        self.cursor_pipe()?;
        let mut g = self.pair.lock();
        let was = g.shown;
        let r = g.hide(&self.regs);
        drop(g);
        if was || r.is_err() {
            klog::event!(Info, "dcn", "cursor.hidden", ok = r.is_ok());
        }
        r
    }

    /// The cursor's registers as the state knows them (tools, tests).
    pub fn cursor_state(&self) -> (Option<Shape>, (i32, i32), bool, Option<cursor::Place>) {
        let g = self.pair.lock();
        (g.shape, g.tip, g.shown, g.regs)
    }

    /// GX-4 switch, undo, rollback: the cursor follows the new plane size (`set_size`).
    pub(super) fn cursor_follow(&self) -> Result<(), CursorError> {
        if !self.cursor_used.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut g = self.pair.lock();
        let view = self.size();
        g.follow(&self.regs, view)
    }
}
