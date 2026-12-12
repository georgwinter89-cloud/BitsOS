//! GX-3 (spec/gpu.md §3.1, §4 "waits", D2): double buffering by real page flips. Two scanout buffers in graphics
//! memory: A0 = the GOP framebuffer, A1 = A0 + 32 MB (the place gate 4 checked, V1 `DCN_BACK`; a BO reserves it).
//! Whoever writes "the screen" (the live GopFb: console, kernel pointer, panic) writes the buffer shown now
//! (`present_shown`); a frame (fbdev) goes to the hidden one between `begin` and `commit`, and `commit` orders the
//! flip (`flip::order`), which lands at the next VUPDATE. Every write into a buffer is remembered as a bounding
//! box per buffer, so `begin` repairs exactly what the hidden buffer lacks: what the other buffer got since its
//! own `begin` and what was drawn into this one over its last frame (the kernel pointer). Proof sketch: the hidden
//! buffer B equals frame n-1 outside W_B; frame n+1 differs from frame n-1 only inside damage n (in W_A) and
//! damage n+1 (presented after `begin`). This holds for one picture source: a new one (fbdev's take, a test tool)
//! presents its first frame whole, and the marks make both buffers equal to it within two frames.
//!
//! Waits are sleeps in thread context (B4: bounded by `LATE_NS` per surface); landing is checked by whoever
//! waits (no IH yet: GX-D6 needs bus master). A flip not landed `LATE_NS` after its order is given up (logged when
//! a run of late flips begins): its frame is dropped, the next frame orders the next flip. Frames reach the screen
//! only by flips: no copy into the shown buffer stands in (Georg 18.11.). Reload/reboot (`Quiesce`) puts A0 and the
//! found flip types back, only if GX ever ordered a flip.
//! The register sequences are the engine's (`flip::Seq`: the 780M's by default, the RX 9070 XT's `rdna4::dcnflip`).
//!
//! The pair's parts: `timing` the OTG's timing and the frame counter, `marks` what each buffer got since its last
//! `begin` and the buffers as display devices, `frames` the frames, flips and waits, `restore` the way back at
//! Quiesce, `hwcursor` the hardware cursor, `dcn314` what only the 780M's engine reaches.

mod dcn314;
mod frames;
mod hwcursor;
mod marks;
mod restore;
mod timing;

pub use marks::{BufDev, pack, unpack};
pub use timing::{Timing, extend_from};

use crate::attach::{Attach, Pipe, Settle};
use crate::cursor::{self, CursorError, Shape};
use crate::flip::{self, Dcn314, FlipError as RegError, Rw, Seq, Takeover, Types};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use devmodel::DevError;
use devmodel::display::{DisplayDevice, Fence, VblankEvent};
use gopfb::{GopFb, Layout};
use gopfb::fbdev::flip::{DirectBuffer, DirectFrame, FlipError, Vblank};
use marks::Marks;

/// A flip must land this long after its order (V1 `DCN_LIMIT`, spec/gpu.md §1.2), per surface.
pub const LATE_NS: u64 = 50_000_000;
/// After the expected vblank, look again every millisecond (a flip lands at VUPDATE, ~0.3 ms after vblank start
/// on the Mini-PC's 1481-line timing: spec/gpu.md §2.3).
const POLL_NS: u64 = 1_000_000;
const AFTER_VBLANK_NS: u64 = 500_000;

pub trait Clock: Send + Sync {
    fn now_ns(&self) -> u64;
    fn sleep_ns(&self, ns: u64);
}

/// `prep`: no frame being prepared; CLAIMED = `begin` runs.
const NONE: u8 = 0xFF;
const CLAIMED: u8 = 0xFE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewError {
    /// The screen is wider or taller than the rectangle packing holds (65535).
    Size,
    /// Settling a pipe left on A1 (or pending) back to A0 failed.
    Settle(RegError),
    /// The settle flip did not land within `LATE_NS`.
    SettleLate,
}

/// Counts and state for the MCP tool (no counter on the flip path beyond the fence numbers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub shown: u8,
    pub ordered: u64,
    pub landed: u64,
    pub late: u64,
    pub settled: bool,
}

/// The scanout pair over the register sequences `S` of one display engine (the 780M's by default).
pub struct Scanout<R: Rw, C: Clock, S: Seq<R> = Dcn314> {
    regs: R,
    clock: C,
    seq: S,
    pipes: Vec<Pipe>,
    gpu: [u64; 2],
    bufs: [BufDev; 2],
    marks: Arc<Marks>,
    timing: Timing,
    /// The OTG whose counter and position are the vblank clock (the first pipe's).
    otg: u32,
    cur: AtomicU8,
    prep: AtomicU8,
    /// GX ordered at least one flip (the Quiesce restore runs only then).
    touched: AtomicBool,
    settled: bool,
    ordered: AtomicU64,
    ordered_at: AtomicU64,
    landed: AtomicU64,
    late: AtomicU64,
    /// The flips given up since the last one that landed (the log line is said once per run).
    late_run: AtomicBool,
    /// The frame counter extended to 64 bits (24-bit wraps counted).
    frames: AtomicU64,
    lock_unseen_logged: AtomicBool,
    /// One writer of the register sequence at a time (the address pair must not interleave, spec §4); GX-5a:
    /// it also holds the cursor's state (the cursor writes are register sequences too).
    pair: ksync::SpinLock<cursor::State>,
    /// GX-5a: the cursor surfaces (None: no hardware cursor, `NoDevice`).
    cursor_buf: Option<cursor::Buf>,
    /// GX-5a: the cursor registers were written (Quiesce turns the cursor off only then).
    cursor_used: AtomicBool,
    /// GX-4: the boot state of the mode registers (the way back for Quiesce), once a switch wrote them.
    mode_boot: [AtomicU32; crate::mode::SAVED],
    /// The GOP framebuffer's size the boot state shows.
    mode_home: AtomicU64,
    mode_changed: AtomicBool,
}

impl<R: Rw, C: Clock, S: Seq<R>> Scanout<R, C, S> {
    /// The scanout pair over `seq`'s registers: `found` as the take-over saw it (a pipe left on A1 or with a flip
    /// pending is settled on A0 first), `bufs` writing A0 and A1.
    pub fn with_seq(regs: R, clock: C, seq: S, found: Takeover, bufs: [GopFb; 2], timing: Timing) -> Result<Self, NewError> {
        let [a0, a1] = bufs;
        let m = a0.current_mode();
        if m.width > 0xFFFF || m.height > 0xFFFF {
            return Err(NewError::Size);
        }
        let marks = Arc::new(Marks {
            written: [AtomicU64::new(0), AtomicU64::new(0)],
            busy: [AtomicU32::new(0), AtomicU32::new(0)],
            size: AtomicU64::new(u64::from(m.width) << 32 | u64::from(m.height)),
        });
        let otg = found.pipes.first().map_or(0, |p| u32::from(p.otg));
        let mut s = Scanout {
            regs,
            clock,
            seq,
            pipes: found.pipes,
            gpu: [found.a0, found.a1],
            bufs: [BufDev { fb: a0, idx: 0, marks: marks.clone() }, BufDev { fb: a1, idx: 1, marks: marks.clone() }],
            marks,
            timing,
            otg,
            cur: AtomicU8::new(0),
            prep: AtomicU8::new(NONE),
            touched: AtomicBool::new(false),
            settled: false,
            ordered: AtomicU64::new(0),
            ordered_at: AtomicU64::new(0),
            landed: AtomicU64::new(0),
            late: AtomicU64::new(0),
            late_run: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            lock_unseen_logged: AtomicBool::new(false),
            pair: ksync::SpinLock::named("amdgpu.flip", cursor::State::new()),
            cursor_buf: None,
            cursor_used: AtomicBool::new(false),
            mode_boot: core::array::from_fn(|_| AtomicU32::new(0)),
            mode_home: AtomicU64::new(0),
            mode_changed: AtomicBool::new(false),
        };
        if found.settle != Settle::OnA0 || s.pipes.iter().any(|p| p.address != found.a0) {
            s.settle()?;
        }
        // A1's content is unknown: the first frame into it is whole.
        s.marks.written[1].store(pack((0, 0, m.width, m.height)), Ordering::Release);
        Ok(s)
    }

    fn settle(&mut self) -> Result<(), NewError> {
        {
            let _g = self.pair.lock();
            self.seq.order(&self.regs, &self.pipes, self.gpu[0], Types::Found).map_err(NewError::Settle)?;
        }
        self.touched.store(true, Ordering::Release);
        let t0 = self.clock.now_ns();
        loop {
            if self.seq.landed(&self.regs, &self.pipes, self.gpu[0]).map_err(NewError::Settle)? {
                break;
            }
            if self.clock.now_ns().saturating_sub(t0) >= LATE_NS {
                return Err(NewError::SettleLate);
            }
            self.clock.sleep_ns(POLL_NS);
        }
        self.settled = true;
        klog::event!(Info, "dcn", "flip.settled", a0 = self.gpu[0], ms = (self.clock.now_ns() - t0) / 1_000_000;
            "a pipe left on A1 or pending by an earlier kernel shows A0 again");
        Ok(())
    }

    pub fn state(&self) -> State {
        State {
            shown: self.cur.load(Ordering::Acquire),
            ordered: self.ordered.load(Ordering::Acquire),
            landed: self.landed.load(Ordering::Acquire),
            late: self.late.load(Ordering::Acquire),
            settled: self.settled,
        }
    }

    /// The size shown now (the boot size until a mode switch).
    pub fn size(&self) -> (u32, u32) {
        self.marks.size()
    }

    /// The attached pipes (the mode switch handles one).
    pub fn pipes(&self) -> &[Pipe] {
        &self.pipes
    }

    /// Runs `f` on the registers as the one writer of a register sequence (the flip orders take the same lock):
    /// short, no sleep inside.
    pub fn with_pair<T>(&self, f: impl FnOnce(&R) -> T) -> T {
        let _g = self.pair.lock();
        f(&self.regs)
    }

    /// The boot state Quiesce would put back and the size it shows (None while no switch wrote the mode
    /// registers).
    pub fn mode_boot(&self) -> Option<(crate::mode::PipeRegs, crate::mode::Size)> {
        if !self.mode_changed.load(Ordering::Acquire) {
            return None;
        }
        let v = core::array::from_fn(|i| self.mode_boot[i].load(Ordering::Acquire));
        let l = self.mode_home.load(Ordering::Acquire);
        Some((crate::mode::PipeRegs::from_saved(v), crate::mode::Size::new((l >> 32) as u32, l as u32)))
    }
    pub fn timing(&self) -> Timing {
        self.timing
    }
    pub fn otg(&self) -> u32 {
        self.otg
    }
    pub fn regs(&self) -> &R {
        &self.regs
    }
    pub fn clock(&self) -> &C {
        &self.clock
    }
    /// The bounding box written into buffer `i` since its last `begin` (tests).
    pub fn written(&self, i: usize) -> Option<(u32, u32, u32, u32)> {
        unpack(self.marks.written[i & 1].load(Ordering::Acquire))
    }
}

/// A register error as text (tools, logs).
pub fn reg_error_text(e: RegError) -> alloc::string::String {
    match e {
        RegError::Read(b) => alloc::format!("register {b:#07x} unreadable"),
        RegError::Write(b) => alloc::format!("write to {b:#07x} read back different"),
        RegError::LockStuck(k) => alloc::format!("OTG{k} master update lock still set after the unlock"),
        RegError::Refused(b) => alloc::format!("register {b:#07x} is not on the flip's list: refused"),
    }
}
