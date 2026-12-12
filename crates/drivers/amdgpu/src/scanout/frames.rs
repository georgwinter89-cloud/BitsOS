//! A frame's way to the screen: presents into the shown buffer, `begin` with the hidden buffer's repair, the
//! commit that orders the flip, the waits for its landing and the vblank clock.

use super::*;

impl<R: Rw, C: Clock, S: Seq<R>> Scanout<R, C, S> {
    /// The live GopFb's present while flipping: into the buffer shown now. Lock-free (panic path): the busy count
    /// is raised before the buffer is chosen and checked again, so `begin` never repairs a buffer a writer still
    /// fills.
    pub fn present_shown(&self, src: &[u32], stride: u32, rect: (u32, u32, u32, u32)) -> Result<Fence, DevError> {
        loop {
            let c = usize::from(self.cur.load(Ordering::SeqCst) & 1);
            self.marks.busy[c].fetch_add(1, Ordering::SeqCst);
            if usize::from(self.cur.load(Ordering::SeqCst) & 1) != c {
                self.marks.busy[c].fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let r = self.bufs[c].present(src, stride, rect);
            self.marks.busy[c].fetch_sub(1, Ordering::SeqCst);
            return r;
        }
    }

    /// Waits for the last flip, repairs the hidden buffer from `src` and hands out its device.
    pub fn begin(&self, src: &[u32], stride: u32) -> Result<&BufDev, FlipError> {
        if self.prep.compare_exchange(NONE, CLAIMED, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return Err(FlipError::Busy);
        }
        let seq = self.ordered.load(Ordering::Acquire);
        if seq != 0
            && let Err(e) = self.wait(seq)
        {
            self.prep.store(NONE, Ordering::Release);
            return Err(e);
        }
        let c = usize::from(self.cur.load(Ordering::SeqCst) & 1);
        let back = 1 - c;
        let t0 = self.clock.now_ns();
        while self.marks.busy[back].load(Ordering::SeqCst) != 0 && self.clock.now_ns().saturating_sub(t0) < LATE_NS {
            self.clock.sleep_ns(POLL_NS / 10);
        }
        let own = self.marks.written[back].swap(0, Ordering::AcqRel);
        let other = self.marks.written[c].load(Ordering::Acquire);
        for r in [unpack(own), unpack(other)].into_iter().flatten() {
            // Truth copies, not remembered (they make the buffer equal the frame there).
            let _ = self.bufs[back].fb.present(src, stride, r);
        }
        self.prep.store(back as u8, Ordering::Release);
        Ok(&self.bufs[back])
    }

    /// WY-17: scanout buffer `window` as a program gets it (a linear XRGB8888 buffer at a plain physical address, what
    /// `flip::order` already points the pipes at: no new register). None without a mapped window (test targets).
    pub fn direct_buffer(&self, window: usize) -> Option<DirectBuffer> {
        let fb = &self.bufs[window & 1].fb;
        let (_, phys) = fb.target().window()?;
        if fb.layout() != Layout::Bgrx {
            return None;
        }
        Some(DirectBuffer { phys, len: fb.target().len() as u64, stride: fb.stride().checked_mul(4)? })
    }

    /// WY-17: waits for the last flip and names the hidden buffer. `whole` when something other than the program
    /// wrote into either buffer since this one's last turn (`begin` would repair that from a RAM frame; here no RAM
    /// frame exists and the program redraws it). Nothing is claimed: `direct_flip` does.
    pub fn direct_begin(&self) -> Result<DirectFrame, FlipError> {
        let seq = self.ordered.load(Ordering::Acquire);
        if seq != 0 {
            self.wait(seq)?;
        }
        let c = usize::from(self.cur.load(Ordering::SeqCst) & 1);
        let back = 1 - c;
        let t0 = self.clock.now_ns();
        while self.marks.busy[back].load(Ordering::SeqCst) != 0 && self.clock.now_ns().saturating_sub(t0) < LATE_NS {
            self.clock.sleep_ns(POLL_NS / 10);
        }
        let own = self.marks.written[back].swap(0, Ordering::AcqRel);
        let other = self.marks.written[c].load(Ordering::Acquire);
        Ok(DirectFrame { window: back, whole: own != 0 || other != 0 })
    }

    /// WY-17: orders the flip to `window`, which a program finished drawing. Busy while a kernel frame is being
    /// prepared. The buffer already shown is no flip: its last order's number.
    pub fn direct_flip(&self, window: usize) -> Result<u64, FlipError> {
        if self.prep.compare_exchange(NONE, CLAIMED, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return Err(FlipError::Busy);
        }
        let seq = self.ordered.load(Ordering::Acquire);
        if seq != 0
            && let Err(e) = self.wait(seq)
        {
            self.prep.store(NONE, Ordering::Release);
            return Err(e);
        }
        let window = window & 1;
        if window == usize::from(self.cur.load(Ordering::SeqCst) & 1) {
            self.prep.store(NONE, Ordering::Release);
            return Ok(seq);
        }
        self.prep.store(window as u8, Ordering::Release);
        self.commit()
    }

    /// SHOT: the buffer shown now (the last one ordered: a pending flip's buffer is complete already). SeqCst like the
    /// store in `commit`: fbdev's hold of a buffer pairs with it.
    pub fn shown(&self) -> usize {
        usize::from(self.cur.load(Ordering::SeqCst) & 1)
    }

    /// SHOT: rectangle `(x, y, w, h)` of scanout buffer `window` into `dst` (`w * h` pixels row by row), only those
    /// rows and columns. False when it does not lie in the size shown or the target cannot be read. Whether the buffer
    /// stays still meanwhile is the caller's business (fbdev holds it back from the holder's next BEGIN).
    pub fn read_window(&self, window: usize, (x, y, w, h): (u32, u32, u32, u32), dst: &mut [u32]) -> bool {
        let fb = &self.bufs[window & 1].fb;
        let line = fb.stride() as usize * 4;
        let (sw, sh) = self.marks.size();
        if x.checked_add(w).is_none_or(|e| e > sw) || y.checked_add(h).is_none_or(|e| e > sh) || dst.len() < w as usize * h as usize {
            return false;
        }
        let (x, y, w) = (x as usize, y as usize, w as usize);
        (0..h as usize).all(|r| fb.target().read_pixels((y + r) * line + x * 4, &mut dst[r * w..r * w + w]))
    }

    /// Orders the flip to the buffer `begin` prepared.
    pub fn commit(&self) -> Result<u64, FlipError> {
        let back = self.prep.load(Ordering::Acquire);
        if back > 1 {
            return Err(FlipError::Off);
        }
        let back = usize::from(back);
        self.bufs[back].fb.target().flush();
        let r = {
            let _g = self.pair.lock();
            self.seq.order(&self.regs, &self.pipes, self.gpu[back], Types::Vsync)
        };
        self.touched.store(true, Ordering::Release);
        match r {
            Ok(o) => {
                if !o.lock_seen && !self.lock_unseen_logged.swap(true, Ordering::AcqRel) {
                    klog::event!(Info, "dcn", "flip.lock_status", otg = self.otg, reads = flip::LOCK_READS;
                        "UPDATE_LOCK_STATUS not seen after the lock write (Linux goes on too); said once");
                }
                self.ordered_at.store(self.clock.now_ns(), Ordering::Release);
                self.cur.store(back as u8, Ordering::SeqCst);
                let seq = self.ordered.fetch_add(1, Ordering::AcqRel) + 1;
                self.prep.store(NONE, Ordering::Release);
                Ok(seq)
            }
            Err(e) => {
                // Nothing was ordered (the lock is released on every error path): the frame is dropped, `cur` still
                // names the buffer shown, the next frame tries again.
                self.prep.store(NONE, Ordering::Release);
                self.late.fetch_add(1, Ordering::AcqRel);
                if !self.late_run.swap(true, Ordering::AcqRel) {
                    klog::event!(Error, "dcn", "flip.order_failed", error = reg_error_text(e).as_str(), ordered = self.ordered.load(Ordering::Acquire);
                        "a flip could not be ordered: its frame is dropped, the next frame flips again");
                }
                Err(FlipError::Late)
            }
        }
    }

    /// Whether the newest order landed (and with it every older one).
    fn check(&self) -> Result<bool, RegError> {
        let o = self.ordered.load(Ordering::Acquire);
        if self.landed.load(Ordering::Acquire) >= o {
            return Ok(true);
        }
        let c = usize::from(self.cur.load(Ordering::Acquire) & 1);
        let done = self.seq.landed(&self.regs, &self.pipes, self.gpu[c])?;
        if done {
            self.landed.fetch_max(o, Ordering::AcqRel);
            self.late_run.store(false, Ordering::Release);
        }
        Ok(done)
    }

    /// Sleeps until flip `seq` landed: first to the expected vblank, then every millisecond, at most until
    /// `LATE_NS` after its order; then it is given up (`give_up`).
    pub fn wait(&self, seq: u64) -> Result<(), FlipError> {
        if seq > self.ordered.load(Ordering::Acquire) {
            return Err(FlipError::Off);
        }
        let first = self.next_vblank_ns().map(|t| t + AFTER_VBLANK_NS);
        let mut slept_to_vblank = false;
        loop {
            if self.landed.load(Ordering::Acquire) >= seq {
                return Ok(());
            }
            match self.check() {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => {
                    self.give_up("read", Some(e));
                    return Err(FlipError::Late);
                }
            }
            let now = self.clock.now_ns();
            let deadline = self.ordered_at.load(Ordering::Acquire) + LATE_NS;
            if now >= deadline {
                self.give_up("late", None);
                return Err(FlipError::Late);
            }
            let mut until = now + POLL_NS;
            if !slept_to_vblank && let Some(t) = first {
                slept_to_vblank = true;
                if t > now {
                    until = t;
                }
            }
            self.clock.sleep_ns(until.min(deadline).saturating_sub(now).max(1));
        }
    }

    /// The newest order did not land in `LATE_NS` (or its landing could not be read): it is given up, so the next
    /// frame orders the next flip; its frame is dropped (no copy into the screen). Logged once per run of late flips.
    fn give_up(&self, why: &'static str, e: Option<RegError>) {
        let ordered = self.ordered.load(Ordering::Acquire);
        let landed = self.landed.fetch_max(ordered, Ordering::AcqRel);
        let late = self.late.fetch_add(1, Ordering::AcqRel) + 1;
        if !self.late_run.swap(true, Ordering::AcqRel) {
            klog::event!(Error, "dcn", "flip.late", why = why, error = alloc::format!("{e:?}").as_str(), ordered = ordered, landed = landed, late = late;
                "a flip did not land in 50 ms: its frame is dropped, the next frame flips again");
        }
    }

    /// The engine's vblank: the frame counter (extended) and the time of the last vblank start from the scan line.
    pub fn vblank(&self) -> Option<Vblank> {
        let ext = self.extend()?;
        let line = self.seq.line(&self.regs, self.otg).ok()?;
        let now = self.clock.now_ns();
        let since = self.timing.since_vblank_ns(line);
        Some(Vblank {
            last: VblankEvent { sequence: ext, time_ns: now.saturating_sub(since) },
            period_ns: self.timing.period_ns(),
            refresh_mhz: self.timing.refresh_mhz(),
        })
    }

    pub fn next_vblank_ns(&self) -> Option<u64> {
        let line = self.seq.line(&self.regs, self.otg).ok()?;
        let now = self.clock.now_ns();
        Some(now - self.timing.since_vblank_ns(line).min(now) + self.timing.period_ns())
    }

    /// The frame counter, extended. It is read inside the update, after the stored value was loaded, so a
    /// reading is never older than the one behind the stored value: a caller that read before another stored
    /// retries with a new reading (two callers at once never count a wrap twice).
    fn extend(&self) -> Option<u64> {
        let mut out = None;
        let _ = self.frames.try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
            out = None;
            let v = extend_from(old, self.seq.frame_count(&self.regs, self.otg).ok()?);
            out = Some(v);
            Some(v)
        });
        out
    }
}
