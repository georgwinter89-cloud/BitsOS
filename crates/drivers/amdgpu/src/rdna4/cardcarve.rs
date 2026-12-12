//! Wave 45 (MM): the card's VRAM as the 780M's heaps reach it (`hw::heap::{CarveIo, SlabSource}`). The APU's
//! carve-out is memory the firmware map calls reserved (`carve::map_check`); the card's VRAM is BAR0, which no
//! memory map lists, so the card has its own twin: `CardCarve` maps only whole heap objects (never a kept or taken
//! range, so a page the stages reach through their uncached windows never gets a write-combined one at the same
//! time, Intel SDM Vol. 3 11.12.4), `CardSlabs` takes the heaps' slabs from the same `VramHeap` the chain's stages
//! take from, top-down as every object of the heap.
//!
//! After CPU stores into VRAM the card reads them only behind an HDP flush (Linux's `amdgpu_device_flush_hdp`
//! after `mb()`, amdgpu_vm_cpu.c:107-121, amdgpu_object.c's CPU clears), and the flush goes through BAR5, which the
//! kept runtime owner holds: `HdpFlush` is that seam, so this file never reaches a register. The raw side under
//! `CardCarve` is `ownerio::OwnerIo`: slices of the owner's one write-combined mapping of BAR0, so no page of BAR0
//! is ever mapped with a second memory type (spec section 7, `bar0-type`).

use super::attach::BarFact;
use super::vramheap::{Use, VramHeap};
use crate::hw::heap::{CarveIo, MemKind, ObjectPages, SlabSource, Window};
use alloc::format;
use alloc::sync::Arc;
use core::ops::Range;
use ksync::SpinLock;

/// The card's HDP flush (BAR5 byte 0x7f000 and the read behind it, `gart12::flush_hdp`), made by the kept
/// runtime owner; on the fake a counter.
pub trait HdpFlush: Send + Sync {
    fn flush(&self);
}

/// The heap as the runtime shares it.
pub type SharedHeap = Arc<SpinLock<VramHeap>>;

pub fn shared(heap: VramHeap) -> SharedHeap {
    Arc::new(SpinLock::named("amdgpu.rdna4.vram", heap))
}

/// Why a window over VRAM was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapStop {
    /// Empty, not whole pages, or past VRAM or BAR0.
    Outside,
    /// Over something the stages hold: the kept range's or the taken range's name.
    Over(&'static str),
    /// Not inside one object of the heap.
    NoObject,
}

/// The checked windows: whole objects of the heap only, inside VRAM and BAR0, and a flush behind every barrier.
pub struct CardCarve {
    pub heap: SharedHeap,
    pub bar0: BarFact,
    pub raw: Arc<dyn CarveIo>,
    pub hdp: Arc<dyn HdpFlush>,
}

impl CardCarve {
    /// Whether a window over the VRAM offsets `r` may be made.
    pub fn check(&self, r: &Range<u64>) -> Result<(), MapStop> {
        let h = self.heap.lock();
        let end = h.vram_bytes().min(self.bar0.bytes);
        if r.start >= r.end || r.end > end || !r.start.is_multiple_of(crate::bo::PAGE) || !r.end.is_multiple_of(crate::bo::PAGE) {
            return Err(MapStop::Outside);
        }
        if let Some(what) = h.fixed_over(r) {
            return Err(MapStop::Over(what));
        }
        h.objects().holding(r).map(|_| ()).ok_or(MapStop::NoObject)
    }
}

impl CarveIo for CardCarve {
    fn map(&self, range: Range<u64>, kind: MemKind) -> Option<Arc<dyn Window>> {
        // The heap's lock only for the look: the mapping itself may sleep (MM's vmap mutex).
        if let Err(why) = self.check(&range) {
            klog::event!(Error, "gx", "rdna4.vram.map_refused", start = klog::Hex(range.start), end = klog::Hex(range.end), why = format!("{why:?}").as_str());
            return None;
        }
        self.raw.map(range, kind)
    }
    fn barrier(&self) {
        self.raw.barrier();
        self.hdp.flush();
    }
    fn mappable(&self) -> bool {
        self.raw.mappable()
    }
    /// Held to `map`'s rule: a fake rig's pages route the model's VRAM, so never over a fixed range or outside an object.
    fn object_pages(&self, range: Range<u64>) -> Option<Arc<dyn ObjectPages>> {
        if let Err(why) = self.check(&range) {
            klog::event!(Error, "gx", "rdna4.vram.pages_refused", start = klog::Hex(range.start), end = klog::Hex(range.end), why = format!("{why:?}").as_str());
            return None;
        }
        self.raw.object_pages(range)
    }
    fn system_object(&self, mem: &Arc<dyn drm::dma_buf::Exporter>) {
        self.raw.system_object(mem)
    }
}

/// The heaps' slabs as objects of the card's heap.
pub struct CardSlabs(pub SharedHeap);

impl SlabSource for CardSlabs {
    fn take(&self, bytes: u64, align: u64) -> Option<(u32, Range<u64>)> {
        self.0.lock().create("slab", bytes, align, Use::Slab).ok()
    }
    fn give(&self, handle: u32) {
        self.0.lock().release(handle);
    }
    fn free_bytes(&self) -> u64 {
        self.0.lock().free_bytes()
    }
}
