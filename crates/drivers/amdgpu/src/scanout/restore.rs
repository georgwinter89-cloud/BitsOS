//! Reload, reboot and panic (Quiesce): the cursor off, the boot mode, A0 and the found flip types back.

use super::*;

impl<R: Rw, C: Clock, S: Seq<R>> Scanout<R, C, S> {
    /// Reload/reboot/panic (Quiesce: interrupts off, no sleep, no log): A0 and the found flip types back, only if
    /// GX ordered a flip; GX-4: the boot mode registers back first, only if a mode switch wrote them (the next
    /// kernel and the firmware find the GOP's own mode, V1 G3-PLAN §4 "Reload"). The pair lock is tried a bounded
    /// number of times; a holder on a stopped CPU does not keep the restore from running (the writes are the
    /// same either way).
    pub fn restore(&self) -> Result<(), RegError> {
        let mode = self.mode_boot();
        let cur = self.cursor_used.load(Ordering::Acquire);
        if !self.touched.load(Ordering::Acquire) && mode.is_none() && !cur {
            return Ok(());
        }
        let mut g = (0..1 << 16).find_map(|_| {
            let g = self.pair.try_lock();
            if g.is_none() {
                core::hint::spin_loop();
            }
            g
        });
        // GX-5a: the cursor off first (the firmware's console and the next kernel do not use it).
        let c = match (cur, self.pipes.first()) {
            (true, Some(p)) => {
                let hw = g.as_ref().and_then(|g| g.hw).map_or_else(|| cursor::hw(&self.regs, p), Ok);
                let r = hw.and_then(|hw| cursor::off(&self.regs, hw));
                if let Some(g) = g.as_mut() {
                    g.regs = r.is_ok().then_some(cursor::Place::OFF);
                    g.shown = false;
                }
                r.map_err(cursor_reg_error)
            }
            _ => Ok(()),
        };
        let m = match (mode, self.pipes.first()) {
            (Some((boot, home)), Some(p)) => crate::mode::apply(&self.regs, p, &crate::mode::plan(&boot, p.hubp, home, home)).map(|_| ()),
            _ => Ok(()),
        };
        if !self.touched.load(Ordering::Acquire) {
            drop(g);
            return c.and(m);
        }
        let r = self.seq.order(&self.regs, &self.pipes, self.gpu[0], Types::Found);
        drop(g);
        self.cur.store(0, Ordering::SeqCst);
        c.and(m).and(r.map(|_| ()))
    }
}

fn cursor_reg_error(e: CursorError) -> RegError {
    match e {
        CursorError::Reg(r) => r,
        _ => RegError::Write(crate::layout::CUR_CONTROL),
    }
}
