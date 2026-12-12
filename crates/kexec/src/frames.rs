//! What a Reload holds while it stages: single 4 KiB frames from the running kernel's frame allocator (R-1: never
//! a larger block), counted against Reload's bound, and the indirection list naming them (`kimage`). Dropping a
//! `Staging` gives every frame back; `forget` keeps them out of use after a jump that did not happen.

use crate::kimage::{Kimage, Mem, PAGE};
use alloc::format;
use core::cell::Cell;
use alloc::string::String;
use alloc::vec::Vec;
use hal::kexec_stub;
use mm_core::{FrameAlloc, Kind, Zone};

/// Memory the running kernel keeps for itself while it stages (it goes on if Reload is refused): a bound on
/// what Reload may take, not a count.
pub const RESERVE: u64 = 8 << 20;

/// Free bytes the frame allocator has now, minus what the running kernel keeps.
pub fn budget() -> u64 {
    mm_core::frames().map_or(0, budget_of)
}

fn budget_of(a: &dyn FrameAlloc) -> u64 {
    a.stats().usable_free_bytes().saturating_sub(RESERVE)
}

pub(crate) fn no_memory(what: &str, bytes: u64, spare: u64) -> String {
    format!(
        "does not fit: {what} needs {} KiB and the running kernel can spare {} KiB (free memory beyond its {} MiB reserve)",
        bytes.div_ceil(1024),
        spare / 1024,
        RESERVE >> 20
    )
}

/// The frame side of `kimage::Mem`: order-0 frames only, each one checked against `cap` (the bytes Reload may
/// hold) and the live free memory beyond `RESERVE` (the net, MCP and klog threads go on allocating meanwhile).
pub struct Frames {
    pool: &'static dyn FrameAlloc,
    cap: u64,
    /// Frames held now: the list's and `own`.
    held: u64,
    /// Frames outside the list (the bridge root and its tables, the new tables, the stack).
    own: Vec<u64>,
    /// Physical accesses hal refused (an address range past the end, overlapping frames), and the first one's
    /// address: impossible for frames the allocator hands out, so any is a bug, and `stage` refuses the Reload.
    faults: Cell<(u32, u64)>,
}

impl Frames {
    pub fn new(alloc: &'static dyn FrameAlloc, cap: u64) -> Self {
        Frames { pool: alloc, cap, held: 0, own: Vec::new(), faults: Cell::new((0, 0)) }
    }
    fn count(&self, done: bool, phys: u64) {
        if !done {
            let (n, first) = self.faults.get();
            self.faults.set((n + 1, if n == 0 { phys } else { first }));
        }
    }
    /// How many physical accesses failed and the first one's address (`None`: none did).
    pub fn faults(&self) -> Option<(u32, u64)> {
        Some(self.faults.get()).filter(|f| f.0 > 0)
    }
    /// Zeroes `len` bytes of a frame Reload holds.
    pub fn zero(&mut self, phys: u64, len: u64) {
        self.count(kexec_stub::zero_phys(phys, len), phys);
    }
    /// A frame outside the list, freed with `Frames`.
    pub fn take_own(&mut self) -> Option<u64> {
        let f = self.alloc()?;
        self.own.push(f);
        Some(f)
    }
    /// `f` (taken through the list's `alloc_outside`) belongs to `own` from now on.
    pub fn adopt(&mut self, f: u64) {
        self.own.push(f);
    }
    /// Frees an `own` frame early.
    pub fn give_back(&mut self, f: u64) {
        if let Some(i) = self.own.iter().position(|&o| o == f) {
            self.own.swap_remove(i);
            self.free(f);
        }
    }
    pub fn own(&self) -> &[u64] {
        &self.own
    }
    pub fn bytes(&self) -> u64 {
        self.held * PAGE
    }
    /// What Reload may still take: its bound minus what it holds, at most the live free memory beyond the reserve.
    pub fn left(&self) -> u64 {
        self.cap.saturating_sub(self.bytes()).min(budget_of(self.pool))
    }
    fn forget(&mut self) {
        self.own.clear();
        self.held = 0;
    }
}

impl Mem for Frames {
    fn alloc(&mut self) -> Option<u64> {
        if self.bytes() + PAGE > self.cap || budget_of(self.pool) < PAGE {
            return None;
        }
        let f = self.pool.alloc(0, Zone::Normal, Kind::Other)?;
        self.held += 1;
        Some(f)
    }
    fn free(&mut self, frame: u64) {
        self.pool.free(frame, 0, Kind::Other);
        self.held = self.held.saturating_sub(1);
    }
    fn read(&self, phys: u64, out: &mut [u8]) {
        self.count(kexec_stub::read_phys(phys, out), phys);
    }
    fn write(&mut self, phys: u64, data: &[u8]) {
        self.count(kexec_stub::write_phys(phys, data), phys);
    }
    fn copy_frame(&mut self, from: u64, to: u64) {
        self.count(kexec_stub::copy_phys(from, to, PAGE), from);
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        for f in core::mem::take(&mut self.own) {
            self.free(f);
        }
    }
}

/// The frames and the list of one staging.
pub struct Staging {
    pub mem: Frames,
    pub list: Kimage,
}

impl Staging {
    pub fn new(alloc: &'static dyn FrameAlloc, cap: u64) -> Self {
        Staging { mem: Frames::new(alloc, cap), list: Kimage::new() }
    }
    /// The devices are quiesced after a jump that did not happen: keep every frame out of use rather than hand
    /// it to a stopped system.
    pub fn forget(&mut self) {
        self.list.forget();
        self.mem.forget();
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        self.list.release(&mut self.mem);
    }
}
