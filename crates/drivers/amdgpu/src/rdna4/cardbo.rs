//! Wave 45 (MM): a GEM object's memory on the card with the flags radeonsi sets on day one (the trace's 648
//! `amdgpu_bo_create` events): what `GpuDevice::bo_memory` will call for the card (wave 46, GD), with the flags the
//! trait does not carry yet. VRAM: a contiguous range of the GEM heap, cleared by the CPU through the
//! write-combined window and flushed through HDP before the card can read it (`hw::bo::VramBo`: Linux clears
//! VRAM_CLEARED objects with SDMA at create, amdgpu_object.c:721-733, and wipes WIPE_ON_RELEASE ones at release;
//! here every object is cleared at create, the same promise that nobody reads another's data). GTT: the 780M's
//! pool and pages (`hw::bo::SysBo`), write-combined for CPU_GTT_USWC, zeroed by their allocation as TTM's are.
//!
//! The flags and what they do here: CPU_ACCESS_REQUIRED and NO_CPU_ACCESS decide nothing (all of VRAM is visible,
//! and one GEM heap serves both; Linux's only reason to place the first bottom-up is the visible limit), GFX12_DCC
//! raises the alignment to `cardmem::dcc_alignment`, VRAM_CLEARED and WIPE_ON_RELEASE are always kept, CPU_GTT_USWC
//! makes GTT pages write-combined. A program's VRAM object fails, for the uAPI to try the next place, where Linux's
//! manager answers ENOSPC: when VRAM's usage would pass its size less `AMDGPU_VM_RESERVED_VRAM`
//! (amdgpu_vram_mgr.c:458-486; Linux checks the usage before the new object, BitsOS with it).

use super::cardmem::{CardMem, VM_RESERVED_VRAM};
use crate::hw::bo::{SysBo, VramBo};
use alloc::sync::Arc;
use drm::dma_buf::Exporter;
use drm::gem::AMDGPU_GEM_CREATE_GFX12_DCC;
use drm::gpu::BoPlace;
use drm::uapi::AMDGPU_GEM_CREATE_CPU_GTT_USWC;
use linux::errno::ENOMEM;
use mm::dma_pages::PinOwner;
use vfs::Errno;

const PAGE: u64 = 4096;

/// One place's request, as `bo_memory` gets it plus the object's flags (`AMDGPU_GEM_CREATE_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Want {
    pub place: BoPlace,
    pub pages: u64,
    pub align_pages: u32,
    pub flags: u64,
}

impl Want {
    fn has(&self, flag: u64) -> bool {
        self.flags & flag != 0
    }

    /// Whether a GTT or system object's pages are write-combined.
    pub fn gtt_wc(&self) -> bool {
        self.has(u64::from(AMDGPU_GEM_CREATE_CPU_GTT_USWC))
    }

    /// The alignment in pages this object gets in VRAM.
    pub fn vram_align_pages(&self, m: &CardMem) -> u32 {
        let dcc = if self.has(AMDGPU_GEM_CREATE_GFX12_DCC) { m.dcc_align / PAGE } else { 0 };
        u32::try_from(dcc).unwrap_or(u32::MAX).max(self.align_pages)
    }
}

/// The object's memory, or ENOMEM for the uAPI's next place.
pub fn create(m: &CardMem, w: &Want, owner: &Arc<PinOwner>) -> Result<Arc<dyn Exporter>, Errno> {
    match w.place {
        BoPlace::Vram => {
            let bytes = w.pages.checked_mul(PAGE).ok_or(ENOMEM)?;
            let mem = m.memory();
            if mem.vram_usage.saturating_add(bytes) > mem.vram_total.saturating_sub(VM_RESERVED_VRAM) {
                klog::event!(Debug, "gx", "rdna4.vram.full", bytes = bytes, usage = mem.vram_usage);
                return Err(ENOMEM);
            }
            Ok(VramBo::new(&m.heaps, w.pages, w.vram_align_pages(m))?)
        }
        place => {
            let mem: Arc<dyn Exporter> = SysBo::new(&m.gtt, place, w.pages, w.gtt_wc(), owner)?;
            m.heaps.io.system_object(&mem);
            Ok(mem)
        }
    }
}
