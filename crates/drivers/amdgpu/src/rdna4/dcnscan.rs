//! Wave 46 (DF): the RX 9070 XT's scanout pair, the 780M's double buffering (`scanout::Scanout`) over DCN 4.0.1's
//! sequences (`dcnflip::Dcn401`) behind the flip's lists (`dcnflipbus::Listed`). A0 is the firmware's picture
//! (`vram::Kept::Picture`), A1 the heap's second scanout buffer (`vramheap::SCANOUT_B`).
//!
//! `plan` holds the flip to one that changes nothing but the address: the take-over's verdict is ready (nothing
//! pending, the in-use address the requested one, no lock, VMID 0, no DCC or TMZ), every HUBP the firmware lit
//! scans the picture from its first byte, linear, ARGB8888, with the GOP's pitch, all at the same address (two
//! HUBPs of an ODM split take their halves by their viewports, which no flip writes: kwin's flip writes the same
//! address to both), and A1 holds a whole picture inside VRAM beside A0. Anything else is one plain line and no
//! flip. Not taken from the 780M: the settle (the take-over refuses a surface off A0 or a pending flip), the
//! cursor (none yet: NoDevice) and the mode switch (the first desktop keeps the firmware's mode, DECISIONS 18.11.).

use super::dcnflip::Dcn401;
use super::dcnflipbus::Listed;
use super::dcnflipmap::{FlipMap, Lists};
use super::dcnlit::{ARGB8888, Lit, Verdict};
use super::dcnmap::DcnMap;
use super::runhw::RegIo;
use super::vramio::Vram;
use crate::attach::{Pipe, Settle};
use crate::flip::Takeover;
use crate::scanout::{Clock, Scanout, Timing};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::{Deref, Range};
use dcn401_regs::dcn_4_1_0::f;
use gopfb::{FbTarget, GopFb};

/// The card's scanout pair over the bus `B` (the kept owner's BAR5 on the card) and the clock `C`.
pub type CardScanout<B, C> = Scanout<Listed<B>, C, Dcn401>;

/// The firmware's picture as the boot knows it (gopfb's record of the GOP framebuffer): its MC address and geometry
/// (stride in pixels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    pub mc: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

impl Picture {
    pub fn bytes(&self) -> u64 {
        u64::from(self.stride) * u64::from(self.height) * 4
    }
}

/// What the scanout pair is made of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub found: Takeover,
    pub seq: Dcn401,
    pub lists: Lists,
    pub timing: Timing,
}

/// The flip between the picture `a0` and A1 (`a1`, MC addresses) on what the take-over read (`lit`).
pub fn plan(lit: &Lit, map: &DcnMap, a0: Picture, a1: Range<u64>) -> Result<Plan, String> {
    let t = match lit.verdict() {
        Verdict::Ready(t) => t,
        Verdict::NotDriving(why) | Verdict::Gone(why) => return Err(format!("the take-over is not ready: {why}")),
    };
    if !t.in_gop || t.address != a0.mc {
        return Err(format!("the surface at GPU {:#x} is not the firmware's picture at {:#x}", t.address, a0.mc));
    }
    let mut pipes = Vec::new();
    for p in (0..4).filter(|p| t.hubps[*p]) {
        let pl = &lit.plane[p];
        let same = pl.address() == Ok(t.address) && pl.pitch() == Ok(t.pitch) && pl.format() == Ok(t.format) && pl.sw_mode() == Ok(0);
        // The verdict read FLIP_CONTROL of every lit HUBP; the flip type found is what a restore puts back.
        let (true, Ok(fc)) = (same, pl.flip_control) else {
            return Err(format!("HUBP{p} scans another surface than the first lit HUBP (address, pitch, format) or a tiled one"));
        };
        let flip_type = f::HUBPREQ0_DCSURF_FLIP_CONTROL__SURFACE_FLIP_TYPE.get(fc) as u8;
        // An immediate type is another sequence of Linux's (GSL, a wait before the lock), not flip.txt's.
        if flip_type != 0 {
            return Err(format!("HUBP{p} flips immediately (SURFACE_FLIP_TYPE {flip_type}): only the flip at the vblank is built"));
        }
        pipes.push(Pipe { hubp: p as u8, otg: t.otg, flip_type, address: t.address });
    }
    if t.format != ARGB8888 || t.pitch != a0.stride {
        return Err(format!("the surface is format {} with a pitch of {} pixels, not the GOP's ARGB8888 with {}", t.format, t.pitch, a0.stride));
    }
    let a1_bytes = a1.end.saturating_sub(a1.start);
    let a0_end = a0.mc + a0.bytes();
    if a1_bytes < a0.bytes() || !lit.in_vram(a1.start) || !lit.in_vram(a1.end - 1) || (a1.start < a0_end && a0.mc < a1.end) {
        return Err(format!("the second buffer at GPU {:#x}..{:#x} cannot hold the picture beside it in VRAM", a1.start, a1.end));
    }
    let k = usize::from(t.otg);
    let timing = lit.mode(k).ok().and_then(|m| Timing::new(m.h_total.ok()?, m.v_total.ok()?, m.pixel_hz.ok()?, m.v_blank.0));
    let timing = timing.ok_or_else(|| format!("OTG{k}'s totals or pixel clock could not be read: no vblank clock"))?;
    let fmap = FlipMap::new(map).ok_or("the card's table does not place the flip's registers")?;
    Ok(Plan {
        found: Takeover { pipes, a0: a0.mc, a1: a1.start, settle: Settle::OnA0 },
        seq: Dcn401 { map: fmap },
        lists: fmap.lists(t.otg, t.hubps),
        timing,
    })
}

impl Plan {
    /// The pair over `bus`, writing A0 and A1 through `bufs`.
    pub fn scanout<B: Deref<Target: RegIo>, C: Clock>(self, bus: B, clock: C, bufs: [GopFb; 2]) -> Result<CardScanout<B, C>, String> {
        Scanout::with_seq(Listed::new(bus, self.lists), clock, self.seq, self.found, bufs, self.timing).map_err(|e| format!("the scanout pair: {e:?}"))
    }
}

/// A buffer's CPU window: a slice of the card's one write-combined mapping of BAR0 (`owner::Owner::vram`), never a
/// mapping of its own (one memory type a page, `ownerio`). Its flush is the store fence alone: Linux's display path
/// flushes no HDP (the display reads VRAM through its own hub, not the host's path; row `flip-hdp`).
pub struct VramFb<V> {
    pub vram: V,
    pub start: u64,
    pub len: u64,
}

/// Pixels a copy moves at once through a small buffer on the stack.
const CHUNK: usize = 64;

impl<V: Deref<Target: Vram>> VramFb<V> {
    fn at(&self, off: usize, bytes: usize) -> Option<u64> {
        let end = (off as u64).checked_add(bytes as u64)?;
        (end <= self.len).then_some(self.start + off as u64)
    }
}

impl<V: Deref<Target: Vram> + Send + Sync> FbTarget for VramFb<V> {
    fn len(&self) -> usize {
        self.len as usize
    }
    fn write_pixels(&self, off: usize, px: &[u32]) -> bool {
        let Some(mut at) = px.len().checked_mul(4).and_then(|n| self.at(off, n)) else { return false };
        let mut buf = [0u8; CHUNK * 4];
        for chunk in px.chunks(CHUNK) {
            for (d, p) in buf.as_chunks_mut::<4>().0.iter_mut().zip(chunk) {
                *d = p.to_le_bytes();
            }
            if !self.vram.write(at, &buf[..chunk.len() * 4]) {
                return false;
            }
            at += chunk.len() as u64 * 4;
        }
        true
    }
    fn write_bytes(&self, off: usize, b: &[u8]) -> bool {
        self.at(off, b.len()).is_some_and(|at| self.vram.write(at, b))
    }
    fn flush(&self) {
        self.vram.drain();
    }
    fn read_pixels(&self, off: usize, px: &mut [u32]) -> bool {
        let Some(mut at) = px.len().checked_mul(4).and_then(|n| self.at(off, n)) else { return false };
        let mut buf = [0u8; CHUNK * 4];
        for chunk in px.chunks_mut(CHUNK) {
            let n = chunk.len() * 4;
            if !self.vram.read(at, &mut buf[..n]) {
                return false;
            }
            for (p, s) in chunk.iter_mut().zip(buf.as_chunks::<4>().0) {
                *p = u32::from_le_bytes(*s);
            }
            at += n as u64;
        }
        true
    }
    /// No virtual address of its own (it is a slice of the owner's mapping); the physical one is what a program's
    /// window (`direct_buffer`) needs.
    fn window(&self) -> Option<(u64, u64)> {
        Some((0, self.vram.phys() + self.start))
    }
}
