//! Wave 45 (MM): the card's memory for the desktop. The VRAM heap (`vramheap`, shared), the 780M's two slab heaps
//! over it (GEM objects and page tables alike write-combined, slices of the owner's one BAR0 mapping: `hw::heap`,
//! through `cardcarve` and `ownerio`), the GTT pool
//! (`hw::bo::GttPool`), and INFO's memory numbers true from them (`memory`, Linux's amdgpu_kms.c:800-885).
//!
//! INFO as Linux counts it: `vram_usage` is everything the manager handed out (the kept ranges and kernel BOs as
//! Linux's reserved regions and kernel BOs are; the slabs' used bytes, not their free ones), `vram_pinned` what
//! programs can never have (the kept ranges, the chain's ranges, kernel objects, the table slabs and the table
//! reserve; Linux pins its kernel BOs and the reservations). BitsOS keeps more than Linux (the picture, the secure
//! processor's 64 MiB window, the scanout's second buffer), so its pinned bytes lie about 100 MiB above Linux's
//! 85.9 MiB on this card (spec section 7, `info-pinned`). GTT's pinned bytes are 0: no kernel object of the card
//! lies in GTT yet (Linux's `gart_pin_size`, amdgpu_kms.c:838 and :874; the rings' GTT pages of FR and RT will
//! count there). The CPU sees all of VRAM: the heap places every object top-down, so a BAR0 smaller than VRAM
//! (no resized BAR) would leave no object the CPU can reach, and `new` refuses it with a plain line (spec section
//! 7, `bar0-full`); visible = total, as `amdgpu_gmc_vram_full_visible`.

use super::attach::BarFact;
use super::cardcarve::{CardCarve, CardSlabs, HdpFlush, SharedHeap};
use crate::hw::bo::GttPool;
use crate::hw::heap::{CarveIo, Heaps};
use alloc::boxed::Box;
use alloc::sync::Arc;
use amdgpu_fmt::addr::Carveout;
use core::sync::atomic::{AtomicU64, Ordering};
use drm::gpu::MemoryState;

/// The page-table reserve on day one: a 4 GiB scattered mapping's tables twice, as the 780M's floor (`hw::heap`).
/// The client VM's sizing may change it (`Heaps::with_reserve`).
pub const TABLE_RESERVE: u64 = 16 << 20;
/// `AMDGPU_VM_RESERVED_VRAM` (amdgpu_vm.h:150): what a program's object may not take of VRAM
/// (amdgpu_vram_mgr.c:458-460).
pub const VM_RESERVED_VRAM: u64 = 8 << 20;

/// GFX 12's DCC alignment (`gmc_v12_0_get_dcc_alignment`, gmc_v12_0.c:556-571) from the texture channel caches
/// (DEV_INFO's `num_tcc_blocks`): 256 KiB with this card's 32.
pub fn dcc_alignment(tcc: u32) -> u64 {
    let tcc = u64::from(tcc);
    let a = if tcc.is_power_of_two() { tcc / 4 } else { tcc.next_power_of_two() };
    a * tcc * 1024
}

/// The card's memory once the chain ran: the heap the stages used, the slab heaps and GTT.
pub struct CardMem {
    pub heap: SharedHeap,
    pub heaps: Arc<Heaps>,
    pub gtt: Arc<GttPool>,
    pub visible: u64,
    pub dcc_align: u64,
}

/// What `CardMem::new` takes.
pub struct CardInputs {
    pub heap: SharedHeap,
    pub bar0: BarFact,
    /// VRAM's MC base (`MMMC_VM_FB_LOCATION_BASE`, the `gmc` stage's layout).
    pub mc_base: u64,
    /// BAR0 through the CPU (`ownerio::OwnerIo` over the kept owner on the card, a fake in tests).
    pub raw: Arc<dyn CarveIo>,
    pub hdp: Arc<dyn HdpFlush>,
    pub table_reserve: u64,
    /// Linux's `ttm_tt_pages_limit`: half of RAM (`gtt_size`).
    pub gtt_total: u64,
    pub tcc: u32,
}

/// GTT's size as Linux sets it (amdgpu_ttm.c:2188-2221, `ttm_tt_pages_limit`: half of RAM), as for the 780M.
pub fn gtt_size() -> u64 {
    mm_core::frames().map_or(0, |f| f.stats().total_bytes / 2)
}

impl CardMem {
    /// None when VRAM cannot be one carve-out at BAR0 (unaligned, past 48 bits) or BAR0 does not show all of it.
    pub fn new(i: CardInputs) -> Option<CardMem> {
        let bytes = i.heap.lock().vram_bytes();
        if i.bar0.bytes < bytes {
            klog::event!(Error, "gx", "rdna4.vram.bar_small", bar0 = i.bar0.bytes, vram = bytes);
            return None;
        }
        let carve = Carveout::new(i.mc_base, i.bar0.phys, bytes)?;
        let io = Arc::new(CardCarve { heap: i.heap.clone(), bar0: i.bar0, raw: i.raw, hdp: i.hdp });
        let heaps = Heaps::with_reserve(carve, io, Box::new(CardSlabs(i.heap.clone())), i.table_reserve);
        let gtt = Arc::new(GttPool { used: AtomicU64::new(0), total: i.gtt_total });
        Some(CardMem { heap: i.heap, heaps, gtt, visible: bytes, dcc_align: dcc_alignment(i.tcc) })
    }

    /// INFO's memory numbers (`GpuDevice::memory`).
    pub fn memory(&self) -> MemoryState {
        let h = self.heaps.bytes();
        let (total, kernel) = {
            let g = self.heap.lock();
            (g.vram_bytes(), g.kernel_bytes())
        };
        let pinned = kernel + h.table_slabs + h.reserved;
        let used = kernel + h.table_slabs + h.user_used;
        MemoryState {
            vram_total: total,
            vram_visible: self.visible,
            vram_pinned: pinned,
            visible_pinned: pinned,
            vram_usage: used,
            vis_vram_usage: used,
            gtt_total: self.gtt.total,
            gart_pinned: 0,
            gtt_usage: self.gtt.used.load(Ordering::Acquire),
            bytes_moved: 0,
            evictions: 0,
            vram_cpu_page_faults: 0,
        }
    }
}
