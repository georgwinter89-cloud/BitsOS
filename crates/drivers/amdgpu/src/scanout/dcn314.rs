//! What only the 780M's display engine (DCN 3.1.4) reaches on the pair: its constructor over the attach, the mode
//! switch's boot state and size, the cursor's buffer and a cursor an earlier kernel left on.

use super::*;

impl<R: Rw, C: Clock> Scanout<R, C> {
    /// Takes over the attached display: a pipe left on A1 or with a flip pending is settled on A0 first (V1 gate
    /// 8, which GX-2 only reported). `a0` and `a1` write the two buffers.
    pub fn new(regs: R, clock: C, attach: &Attach, a0: GopFb, a1: GopFb, timing: Timing) -> Result<Self, NewError> {
        let found = Takeover { pipes: attach.pipes.clone(), a0: attach.a0, a1: attach.a1, settle: attach.settle };
        Self::with_seq(regs, clock, Dcn314, found, [a0, a1], timing)
    }

    // The 780M's cursor and mode switch reach their DCN 3.1.4 registers only through these four.
    /// GX-4: keeps the boot state of the mode registers (before the first switch writes any) for Quiesce.
    pub fn keep_mode_boot(&self, boot: &crate::mode::PipeRegs, home: crate::mode::Size) {
        for (a, v) in self.mode_boot.iter().zip(boot.to_saved()) {
            a.store(v, Ordering::Release);
        }
        self.mode_home.store(u64::from(home.w) << 32 | u64::from(home.h), Ordering::Release);
        self.mode_changed.store(true, Ordering::Release);
    }

    /// GX-4: a switch now shows `w` x `h`: presents and the hidden buffer's repair follow it; both buffers are
    /// whole for the next frame.
    pub fn set_size(&self, w: u32, h: u32) {
        self.marks.size.store(u64::from(w) << 32 | u64::from(h), Ordering::Release);
        self.marks.written[0].store(pack((0, 0, w, h)), Ordering::Release);
        self.marks.written[1].store(pack((0, 0, w, h)), Ordering::Release);
        if let Err(e) = self.cursor_follow() {
            klog::event!(Warn, "dcn", "cursor.follow_failed", error = alloc::format!("{e:?}"), w = w, h = h;
                "the hardware cursor did not follow the mode switch");
        }
    }

    /// GX-5a: the cursor surfaces (live: a VRAM BO behind a write-combining window). Before the scanout is
    /// shared.
    pub fn set_cursor_buffer(&mut self, buf: cursor::Buf) {
        self.cursor_buf = Some(buf);
    }

    /// At take-over: a cursor an earlier kernel left on (its Quiesce did not run) points at memory this kernel
    /// hands out again: off.
    pub fn cursor_clear_found(&self) -> Result<bool, CursorError> {
        let Some(p) = self.pipes.first() else { return Ok(false) };
        if !cursor::found_on(&self.regs, p) {
            return Ok(false);
        }
        let _g = self.pair.lock();
        cursor::off(&self.regs, cursor::hw(&self.regs, p)?)?;
        Ok(true)
    }
}
