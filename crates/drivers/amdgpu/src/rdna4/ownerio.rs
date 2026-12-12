//! Wave 45, the join of MM and RT: the heap's CPU windows over VRAM as slices of the kept owner's one
//! write-combined mapping of BAR0 (`owner::Owner::vram`), never a mapping of their own. Two mappings of one page with
//! different memory types are what the CPU must never have (Intel SDM Vol. 3 11.12.4; spec section 7, rows
//! `bar0-type` and `bar0-wc`): with the owner holding all of BAR0 write-combined for the boot, a second, uncached
//! window of the table slabs would be one. So the table heap is write-combined as well, as
//! Linux's page tables are when the CPU writes them (the aperture's `ioremap_wc`, amdgpu_ttm.c:2157-2164; every
//! change ends in `mb()` and an HDP flush, amdgpu_vm_cpu.c:114-133, which `CarveIo::barrier` and `RegHdp` are).
//!
//! `OwnerIo` is the raw `CarveIo` that `cardcarve::CardCarve` asks after its own check (whole heap objects only),
//! and `RegHdp` the `HdpFlush` over the owner's BAR5 (`gart12::flush_hdp`: 0 into the flush register, a read of the
//! memory size behind it).

use super::cardcarve::HdpFlush;
use super::runhw::RegIo;
use super::vramio::Vram;
use crate::hw::heap::{CarveIo, MemKind, Window};
use alloc::sync::Arc;
use core::ops::Range;

/// The heap's windows as slices of one VRAM mapping.
pub struct OwnerIo {
    pub vram: &'static dyn Vram,
}

/// `len` bytes of the mapping from `start`.
struct Slice {
    vram: &'static dyn Vram,
    start: u64,
    len: u64,
}

impl Slice {
    fn at(&self, off: u64, n: u64) -> Option<u64> {
        off.checked_add(n).filter(|&e| e <= self.len).map(|_| self.start + off)
    }
}

impl Window for Slice {
    fn read64(&self, off: u64) -> Option<u64> {
        self.vram.read64(self.at(off, 8)?)
    }
    fn write64(&self, off: u64, value: u64) -> bool {
        self.at(off, 8).is_some_and(|a| self.vram.write64(a, value))
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        self.at(off, out.len() as u64).is_some_and(|a| self.vram.read(a, out))
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        self.at(off, data.len() as u64).is_some_and(|a| self.vram.write(a, data))
    }
    fn fill(&self, off: u64, len: u64, value: u64) -> bool {
        self.at(off, len).is_some_and(|a| self.vram.fill(a, len, value))
    }
}

impl CarveIo for OwnerIo {
    /// The same memory type for every kind: the owner's mapping is the only one.
    fn map(&self, range: Range<u64>, _kind: MemKind) -> Option<Arc<dyn Window>> {
        let len = range.end.checked_sub(range.start).filter(|&l| l > 0)?;
        range.end.le(&self.vram.len()).then(|| Arc::new(Slice { vram: self.vram, start: range.start, len }) as Arc<dyn Window>)
    }
    fn barrier(&self) {
        self.vram.drain();
    }
    fn mappable(&self) -> bool {
        true
    }
}

/// The HDP flush over the card's registers.
pub struct RegHdp {
    pub regs: &'static dyn RegIo,
    pub hdp: u32,
    pub memsize: u32,
    /// The owner's flag: a lost card gets no flush (Georg's hang rule: nothing more is written to it).
    pub hang: &'static super::hang::Hang,
}

impl HdpFlush for RegHdp {
    fn flush(&self) {
        if self.hang.is_lost() {
            return;
        }
        if !self.regs.write32(self.hdp, 0) || self.regs.read32(self.memsize).is_none() {
            klog::event!(Error, "gx", "rdna4.vram.hdp_failed", hdp = klog::Hex(u64::from(self.hdp)); "the HDP flush after a CPU store into VRAM did not reach the card");
        }
    }
}

/// The runtime's inputs on the card: the heap's windows and HDP flush over the owner's mappings.
pub fn inputs(o: &'static super::owner::Owner, bar0: super::attach::BarFact, f: &super::gart12::FlushRegs, tcc: u32) -> super::cardrt::RtInputs {
    let raw: Arc<dyn CarveIo> = Arc::new(OwnerIo { vram: o.vram() });
    let hdp: Arc<dyn HdpFlush> = Arc::new(RegHdp { regs: o.bar5(), hdp: f.hdp, memsize: f.memsize, hang: &o.hang });
    super::cardrt::RtInputs { bar0, raw, hdp, tcc, gtt_total: super::cardrt::gtt_total() }
}
