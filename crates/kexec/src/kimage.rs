//! The indirection list a Reload stages the new kernel through, Linux's kimage list (`kernel/kexec_core.c`:
//! `kimage_add_entry`, `kimage_alloc_page`): the image and the initramfs stream into single 4 KiB frames from
//! anywhere in free memory, and the list says which frame goes where. The stub copies them in the jump
//! (`hal::kexec_stub`, Linux `relocate_kernel_64.S`). Pure over `Mem`, so the host tests drive it with a fake.
//!
//! An entry is a frame's physical address with flags in the low 12 bits: `DEST` sets where the following pages
//! go, each `SOURCE` is one page copied there (the destination then moves on by a page), `INDIRECTION`
//! continues in another list frame, `DONE` ends. A list frame holds `PER_FRAME` entries and, in its last word,
//! the `INDIRECTION` to the next one.
//!
//! Unlike Linux, the destinations are chosen after the download, when the sizes are known (the initramfs has
//! none before; `dest::choose`). `place` then establishes Linux's invariant: a source frame is either its own
//! destination or no destination at all, and no list frame is one. A frame staged before the choice that breaks
//! it is moved; a frame the allocator hands out inside a destination becomes that page's frame (its content
//! copied in, the frame it held freed or used instead), Linux's swap in `kimage_alloc_page`. So frames never wait
//! aside, and a destination may overlap any memory of the running kernel: the copy runs after it stopped.

use alloc::vec::Vec;

/// The entry flags, defined once beside the stub that reads them.
pub use hal::kexec_stub::{LIST_DEST as DEST, LIST_DONE as DONE, LIST_INDIRECTION as INDIRECTION, LIST_SOURCE as SOURCE};
pub const PAGE: u64 = 4096;
const FLAGS: u64 = PAGE - 1;
/// Entries per list frame; word `PER_FRAME` links to the next frame.
pub const PER_FRAME: usize = 511;

/// The list frames a segment of `pages` takes at most: its DEST entry and a SOURCE entry per page,
/// `PER_FRAME` to a frame (counted from a fresh frame; one it shares with the segment before only needs fewer).
pub fn frames_for(pages: u64) -> u64 {
    (pages + 1).div_ceil(PER_FRAME as u64)
}

/// The most pages of one segment whose own frames and list frames (`frames_for`) fit in `frames` frames.
pub fn pages_within(frames: u64) -> u64 {
    // From just above the answer down: PER_FRAME of every PER_FRAME + 1 frames hold pages.
    let mut n = frames.saturating_mul(PER_FRAME as u64) / (PER_FRAME as u64 + 1) + 1;
    while n > 0 && n + frames_for(n) > frames {
        n -= 1;
    }
    n
}

/// The frames and the bytes the list lives in: the frame allocator and the direct map in the kernel, a fake in
/// the host tests.
pub trait Mem {
    /// One 4 KiB frame (contents undefined); `None` when Reload may take no more.
    fn alloc(&mut self) -> Option<u64>;
    fn free(&mut self, frame: u64);
    fn read(&self, phys: u64, out: &mut [u8]);
    fn write(&mut self, phys: u64, data: &[u8]);
    /// A whole frame onto another.
    fn copy_frame(&mut self, from: u64, to: u64);
    fn read_word(&self, frame: u64, word: usize) -> u64 {
        let mut b = [0u8; 8];
        self.read(frame + word as u64 * 8, &mut b);
        u64::from_le_bytes(b)
    }
    fn write_word(&mut self, frame: u64, word: usize, v: u64) {
        self.write(frame + word as u64 * 8, &v.to_le_bytes());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListError {
    /// The allocator (or Reload's bound) gave no frame.
    NoMemory,
    /// Destinations given twice, a number of them other than the segments', or the list not finished.
    Misuse,
}

/// A broken invariant `verify` found (a bug: the jump would overwrite what it still has to copy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlap {
    Windows { a: u64, b: u64 },
    ListFrame(u64),
    Source { frame: u64, dest: u64 },
    Other(u64),
}

#[derive(Clone, Copy, Debug)]
struct Seg {
    /// Index of its DEST entry.
    at: usize,
    pages: u64,
    dest: u64,
}

#[derive(Default)]
pub struct Kimage {
    /// The list frames in chain order (each one's last word points at the next).
    frames: Vec<u64>,
    len: usize,
    segs: Vec<Seg>,
    done: bool,
    placed: bool,
}

impl Kimage {
    pub fn new() -> Self {
        Self::default()
    }

    fn slot(&self, i: usize) -> (u64, usize) {
        (self.frames[i / PER_FRAME], i % PER_FRAME)
    }
    fn entry(&self, mem: &dyn Mem, i: usize) -> u64 {
        let (f, w) = self.slot(i);
        mem.read_word(f, w)
    }
    fn set(&self, mem: &mut dyn Mem, i: usize, v: u64) {
        let (f, w) = self.slot(i);
        mem.write_word(f, w, v);
    }

    fn push(&mut self, mem: &mut dyn Mem, v: u64) -> Result<(), ListError> {
        if self.done || self.placed {
            return Err(ListError::Misuse);
        }
        if self.len == self.frames.len() * PER_FRAME {
            let f = mem.alloc().ok_or(ListError::NoMemory)?;
            mem.write_word(f, PER_FRAME, 0);
            if let Some(&last) = self.frames.last() {
                mem.write_word(last, PER_FRAME, f | INDIRECTION);
            }
            self.frames.push(f);
        }
        self.set(mem, self.len, v);
        self.len += 1;
        Ok(())
    }

    /// Starts a segment (its destination comes with `place`); returns its number.
    pub fn begin(&mut self, mem: &mut dyn Mem) -> Result<usize, ListError> {
        self.push(mem, DEST)?;
        self.segs.push(Seg { at: self.len - 1, pages: 0, dest: 0 });
        Ok(self.segs.len() - 1)
    }

    /// The next page of the current segment is `frame`. The list owns it from here on, also on failure (freed).
    pub fn add(&mut self, mem: &mut dyn Mem, frame: u64) -> Result<(), ListError> {
        if self.segs.is_empty() {
            mem.free(frame);
            return Err(ListError::Misuse);
        }
        if let Err(e) = self.push(mem, (frame & !FLAGS) | SOURCE) {
            mem.free(frame);
            return Err(e);
        }
        if let Some(s) = self.segs.last_mut() {
            s.pages += 1;
        }
        Ok(())
    }

    pub fn finish(&mut self, mem: &mut dyn Mem) -> Result<(), ListError> {
        self.push(mem, DONE)?;
        self.done = true;
        Ok(())
    }

    /// The entry the stub starts from (Linux's `image->head`): INDIRECTION to the first list frame.
    pub fn head(&self) -> Option<u64> {
        self.frames.first().map(|&f| f | INDIRECTION)
    }

    pub fn pages(&self, seg: usize) -> u64 {
        self.segs.get(seg).map_or(0, |s| s.pages)
    }

    /// The frame holding page `page` of segment `seg` now.
    pub fn source(&self, mem: &dyn Mem, seg: usize, page: u64) -> u64 {
        self.entry(mem, self.segs[seg].at + 1 + page as usize) & !FLAGS
    }
    fn set_source(&self, mem: &mut dyn Mem, seg: usize, page: u64, frame: u64) {
        self.set(mem, self.segs[seg].at + 1 + page as usize, frame | SOURCE);
    }

    /// Writes `data` at byte `off` of segment `seg` (into its source frames).
    pub fn write(&self, mem: &mut dyn Mem, seg: usize, mut off: u64, mut data: &[u8]) -> bool {
        if off.checked_add(data.len() as u64).is_none_or(|e| e > self.pages(seg) * PAGE) {
            return false;
        }
        while !data.is_empty() {
            let n = ((PAGE - off % PAGE) as usize).min(data.len());
            let f = self.source(mem, seg, off / PAGE);
            mem.write(f + off % PAGE, &data[..n]);
            data = &data[n..];
            off += n as u64;
        }
        true
    }

    /// FNV-1a 64 of the first `len` bytes of segment `seg`, read through the list as the stub will copy it.
    pub fn fnv(&self, mem: &dyn Mem, seg: usize, len: u64) -> u64 {
        let mut h = crate::Fnv::new();
        let mut buf = alloc::vec![0u8; PAGE as usize];
        let len = len.min(self.pages(seg) * PAGE);
        for p in 0..len.div_ceil(PAGE) {
            let n = (len - p * PAGE).min(PAGE) as usize;
            mem.read(self.source(mem, seg, p), &mut buf[..n]);
            h.update(&buf[..n]);
        }
        h.finish()
    }

    /// The segment and page whose destination `frame` is.
    fn dest_of(&self, frame: u64) -> Option<(usize, u64)> {
        if !self.placed {
            return None;
        }
        self.segs.iter().enumerate().find(|(_, s)| frame >= s.dest && frame < s.dest + s.pages * PAGE).map(|(i, s)| (i, (frame - s.dest) / PAGE))
    }

    fn fits(&self, seg: usize, page: u64, frame: u64) -> bool {
        match self.dest_of(frame) {
            None => true,
            Some(d) => d == (seg, page),
        }
    }

    /// `cur` is ours, free, and maybe some page's destination: that page moves into it (its frame copied), and
    /// the frame it leaves is looked at the same way. Returns the first free frame that is no destination.
    /// Ends: every step puts one more page in place for good.
    fn settle(&self, mem: &mut dyn Mem, mut cur: u64) -> u64 {
        while let Some((seg, page)) = self.dest_of(cur) {
            let held = self.source(mem, seg, page);
            mem.copy_frame(held, cur);
            self.set_source(mem, seg, page, cur);
            cur = held;
        }
        cur
    }

    /// A frame that is no destination (Linux `kimage_alloc_page(.., KIMAGE_NO_DEST)`): after `place`, one the
    /// allocator hands out inside a destination is used in place and the frame it frees is returned instead.
    pub fn alloc_outside(&self, mem: &mut dyn Mem) -> Result<u64, ListError> {
        let f = mem.alloc().ok_or(ListError::NoMemory)?;
        Ok(self.settle(mem, f))
    }

    /// Gives every segment its destination (`dests[i]` for segment `i`, page aligned) and moves what breaks the
    /// invariant (see the module text). On `NoMemory` the list is still whole and `release` frees it.
    pub fn place(&mut self, mem: &mut dyn Mem, dests: &[u64]) -> Result<(), ListError> {
        if self.placed || !self.done || dests.len() != self.segs.len() || dests.iter().any(|d| d & FLAGS != 0) {
            return Err(ListError::Misuse);
        }
        for (s, &d) in self.segs.iter_mut().zip(dests) {
            s.dest = d;
        }
        for s in &self.segs {
            let (f, w) = self.slot(s.at);
            mem.write_word(f, w, s.dest | DEST);
        }
        self.placed = true;
        for i in 0..self.frames.len() {
            let l = self.frames[i];
            if self.dest_of(l).is_none() {
                continue;
            }
            let f = self.alloc_outside(mem)?;
            mem.copy_frame(l, f);
            self.frames[i] = f;
            if i > 0 {
                mem.write_word(self.frames[i - 1], PER_FRAME, f | INDIRECTION);
            }
            let g = self.settle(mem, l);
            mem.free(g);
        }
        for seg in 0..self.segs.len() {
            for page in 0..self.segs[seg].pages {
                if self.fits(seg, page, self.source(mem, seg, page)) {
                    continue;
                }
                let f = self.alloc_outside(mem)?;
                // Taking `f` may have put this very page in place (`f` was its destination).
                let x = self.source(mem, seg, page);
                if self.fits(seg, page, x) {
                    mem.free(f);
                    continue;
                }
                mem.copy_frame(x, f);
                self.set_source(mem, seg, page, f);
                let g = self.settle(mem, x);
                mem.free(g);
            }
        }
        Ok(())
    }

    /// Checks the invariant the stub relies on (Linux's, see the module text) over the whole list, plus that the
    /// destinations overlap neither each other nor any of `others` (the frames Reload holds outside the list:
    /// the new tables, the stack, the bridge root).
    pub fn verify(&self, mem: &dyn Mem, others: &[u64]) -> Result<(), Overlap> {
        if !self.placed {
            return Ok(());
        }
        for (i, a) in self.segs.iter().enumerate() {
            for b in &self.segs[i + 1..] {
                if a.dest < b.dest + b.pages * PAGE && b.dest < a.dest + a.pages * PAGE {
                    return Err(Overlap::Windows { a: a.dest, b: b.dest });
                }
            }
        }
        if let Some(&l) = self.frames.iter().find(|&&l| self.dest_of(l).is_some()) {
            return Err(Overlap::ListFrame(l));
        }
        for (seg, s) in self.segs.iter().enumerate() {
            for page in 0..s.pages {
                let f = self.source(mem, seg, page);
                if !self.fits(seg, page, f) {
                    return Err(Overlap::Source { frame: f, dest: s.dest + page * PAGE });
                }
            }
        }
        match others.iter().find(|&&o| self.dest_of(o & !FLAGS).is_some()) {
            Some(&o) => Err(Overlap::Other(o)),
            None => Ok(()),
        }
    }

    /// Frees every source and list frame (a refused Reload).
    pub fn release(&mut self, mem: &mut dyn Mem) {
        for seg in 0..self.segs.len() {
            for page in 0..self.segs[seg].pages {
                let f = self.source(mem, seg, page);
                mem.free(f);
            }
        }
        for &f in &self.frames {
            mem.free(f);
        }
        self.forget();
    }

    /// Lets go of every frame without freeing it (after a jump that did not happen, the devices are quiesced).
    pub fn forget(&mut self) {
        *self = Kimage::default();
    }
}
