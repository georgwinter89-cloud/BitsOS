//! Wave 45, item RT: the card's VRAM as the CPU reaches it through the kept write-combined mapping of BAR0
//! (`owner`), as Linux's `ioremap_wc(aper_base, visible_vram_size)` (amdgpu_ttm.c:2157-2164; visible = all 16 GiB
//! on this card). `Vram` is the seam the card's memory manager and page tables build on; `read` and `write` are the
//! stages' memory accesses over it.
//!
//! Write-combined loads are weakly ordered and stores sit in the CPU's buffers until a fence, where the stages'
//! old uncached dwords were ordered by their type. So both rules fence around the access: a read cannot pass the
//! register read or the write before it (the PSP's fence, then its answer), and a write leaves the buffers and is
//! posted before the next register write tells the PSP to look (C2PMSG_67), with one read of the range behind it as
//! before (PCIe: a read flushes the posted writes ahead of it). The bytes written are the stages' bytes, the tail of
//! a range shorter than a dword padded with what lies there, as the uncached dword stores did.

use hal::drv_gx::CarveWindow;

/// A CPU window over the card's VRAM; offsets from its first byte.
pub trait Vram: Sync {
    fn len(&self) -> u64;
    /// The window's first byte on the bus (BAR0's base).
    fn phys(&self) -> u64;
    /// One 8-aligned 64-bit load; `None` outside or unaligned.
    fn read64(&self, off: u64) -> Option<u64>;
    /// One 8-aligned 64-bit store (a page-table entry is never torn); false outside or unaligned.
    fn write64(&self, off: u64, v: u64) -> bool;
    fn read(&self, off: u64, out: &mut [u8]) -> bool;
    fn write(&self, off: u64, data: &[u8]) -> bool;
    /// `len` (a multiple of 8) bytes at the 8-aligned `off` to `value`.
    fn fill(&self, off: u64, len: u64, value: u64) -> bool;
    /// Every earlier store of this CPU left its write-combining buffers.
    fn drain(&self);
}

impl Vram for CarveWindow {
    fn len(&self) -> u64 {
        CarveWindow::len(self)
    }
    fn phys(&self) -> u64 {
        CarveWindow::phys(self)
    }
    fn read64(&self, off: u64) -> Option<u64> {
        CarveWindow::read64(self, off)
    }
    fn write64(&self, off: u64, v: u64) -> bool {
        CarveWindow::write64(self, off, v)
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        CarveWindow::read(self, off, out)
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        CarveWindow::write(self, off, data)
    }
    fn fill(&self, off: u64, len: u64, value: u64) -> bool {
        CarveWindow::fill(self, off, len, value)
    }
    fn drain(&self) {
        hal::drv_gx::store_barrier();
    }
}

fn inside(v: &dyn Vram, at: u64, len: usize) -> bool {
    at.checked_add(len as u64).is_some_and(|e| e <= v.len())
}

/// `buf.len()` bytes from VRAM offset `at`, in aligned 64-bit loads between two fences. False: outside the window
/// or a load refused (nothing of `buf` is to be trusted then).
pub fn read(v: &dyn Vram, at: u64, buf: &mut [u8]) -> bool {
    if !inside(v, at, buf.len()) {
        return false;
    }
    v.drain();
    let end = at + buf.len() as u64;
    let mut q = at & !7;
    while q < end {
        let Some(word) = v.read64(q) else { return false };
        let bytes = word.to_le_bytes();
        let (from, to) = (q.max(at), (q + 8).min(end));
        buf[(from - at) as usize..(to - at) as usize].copy_from_slice(&bytes[(from - q) as usize..(to - q) as usize]);
        q += 8;
    }
    v.drain();
    true
}

/// `data` to the dword-aligned VRAM offset `at` (the stages' rule: an unaligned start is refused, as the uncached
/// dword stores refused it), a short tail padded with what lies there, then drained and the range's first word
/// read back.
pub fn write(v: &dyn Vram, at: u64, data: &[u8]) -> bool {
    if !at.is_multiple_of(4) || !inside(v, at, data.len().next_multiple_of(4)) {
        return false;
    }
    let full = data.len() & !3;
    if full > 0 && !v.write(at, &data[..full]) {
        return false;
    }
    if full < data.len() {
        let tail = at + full as u64;
        let mut w = [0u8; 4];
        if !read(v, tail, &mut w) {
            return false;
        }
        w[..data.len() - full].copy_from_slice(&data[full..]);
        if !v.write(tail, &w) {
            return false;
        }
    }
    v.drain();
    v.read64(at & !7).is_some()
}
