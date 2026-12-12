//! Wave 45, item RT: the card's kept runtime owner. One for the card that shows the picture, made at its first
//! stage call and kept for the life of the boot: BAR5 (the registers) and BAR2's kernel doorbells mapped uncached,
//! BAR0 (all of VRAM) mapped write-combined, as Linux maps them at probe (BAR5 `ioremap`, amdgpu_device.c:3902-3917;
//! the doorbell BO in `AMDGPU_PL_DOORBELL` with `ttm_uncached`, amdgpu_ttm.c:672-676; the aperture `ioremap_wc`,
//! amdgpu_ttm.c:2157-2164).
//! Every path that reaches the card on the running system takes these: the stages (`livestage`), the IH thread
//! and the thermal taker (`liveih`), the Reload hooks (`livegc`, `livecp`, `livemes`, `livering`, `livesdma`,
//! `liveih`). Before wave 45 each mapped its own (a stage BAR5 per call, BAR0 per memory access), and
//! `hal::mmio::map_device` never unmaps.
//!
//! The read-only attach keeps its own uncached BAR5 window and its few BAR0 reads (`live`): it runs before any
//! stage and on the card nobody drives. The hang flag (`hang`) lives here, so whoever drives the card sees it.
//!
//! Only the card that shows the picture has one (`of` refuses the second card before it looks at a BAR): the second
//! card stays untouched, and a write-combined mapping would let the CPU read its VRAM speculatively. Its look
//! `state` maps BAR5 for the call, as before wave 45.
//!
//! The mappings are not guarded: the stages reach them only behind their guard (`stage::run`); a later user (the
//! memory manager, the page tables, the jobs of wave 46) brings its own rule for what it writes.
//!
//! Made under the slot's own lock, which may sleep for the kernel's vmap lock: never under the session's lock or a
//! PCI lock. A make that failed is kept as its refusal: it is not tried again in this boot (each try could keep a
//! mapping `map_device` never gives back, and a card whose start failed needs a restart anyway). Once made it is
//! plain data behind a `&'static`: the Reload hooks read it with no lock.

use super::attach::BarFact;
use super::hang::Hang;
use super::vramio::Vram;
use crate::devs::{Device, Key};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use hal::drv_gx::CarveWindow;
use hal::mmio::IoMem;
use hal::paging::CacheType;
use ksync::Mutex;

/// Linux's highest kernel doorbell index on SOC24 (`AMDGPU_NAVI10_DOORBELL_MAX_ASSIGNMENT << 1`, soc24.c:298;
/// amdgpu_doorbell.h:235: 0x190).
pub const MAX_ASSIGNMENT: u32 = 0x190 << 1;

/// The bytes of BAR2 Linux's kernel doorbells take (amdgpu_doorbell_mgr.c:186-225 and :149-180): `max_assignment
/// + 1` dwords plus a page for the paging queue (Vega10 and later), page-aligned, plus one page for MES.
pub const fn kernel_doorbell_bytes(max_assignment: u32, bar2_bytes: u64) -> u64 {
    let by_bar = bar2_bytes / 4;
    let want = max_assignment as u64 + 1;
    let dwords = (if by_bar < want { by_bar } else { want }) + 0x400;
    (dwords * 4).next_multiple_of(4096) + 4096
}

/// Whether a doorbell store of `bytes` at dword `index_dw` lies inside a doorbell mapping of `size` bytes.
pub fn rings_within(size: usize, index_dw: u32, bytes: usize) -> bool {
    (index_dw as usize).checked_mul(4).and_then(|b| b.checked_add(bytes)).is_some_and(|end| end <= size)
}

/// The card's mappings for the boot, its hang flag, and (once the chain passed) its runtime.
pub struct Owner {
    bar5: IoMem,
    doorbells: IoMem,
    vram: CarveWindow,
    pub hang: Hang,
    rt: ksync::Once<Result<alloc::sync::Arc<super::cardrt::CardRt>, String>>,
}

impl Owner {
    /// BAR5, all of it, uncached.
    pub fn bar5(&self) -> &IoMem {
        &self.bar5
    }
    /// BAR2's kernel doorbells (`kernel_doorbell_bytes`), uncached.
    pub fn doorbells(&self) -> &IoMem {
        &self.doorbells
    }
    /// All of VRAM through BAR0, write-combined.
    pub fn vram(&self) -> &dyn Vram {
        &self.vram
    }
    /// The card's runtime (`cardrt`), made by the first call after the chain passed (wave 47's boot runner) and
    /// kept, like a failed make, for the boot.
    pub fn runtime(&self, make: impl FnOnce() -> Result<super::cardrt::CardRt, String>) -> Result<&super::cardrt::CardRt, &String> {
        self.rt.get_or_init(|| make().map(alloc::sync::Arc::new)).as_ref().map(|r| &**r)
    }
    /// The runtime if the call after the chain made it (a look only: nothing is made; wave 46's backend holds it).
    pub fn runtime_if_made(&self) -> Option<alloc::sync::Arc<super::cardrt::CardRt>> {
        self.rt.get().and_then(|r| r.as_ref().ok()).cloned()
    }
    /// The same runtime borrowed for as long as the owner lives (the boot, for the kept owner): the job half's.
    pub fn runtime_made(&self) -> Option<&super::cardrt::CardRt> {
        self.rt.get().and_then(|r| r.as_ref().ok()).map(|r| &**r)
    }
}

/// Each card's object, made once and kept (leaked) for the boot. The kernel's owners are `OWNERS`; tests make
/// their own slot.
pub struct Slot<T: 'static> {
    made: Mutex<Vec<(Key, Result<&'static T, String>)>>,
}

impl<T: Sync + 'static> Slot<T> {
    pub const fn new(name: &'static str) -> Slot<T> {
        Slot { made: Mutex::named(name, Vec::new()) }
    }

    pub fn get(&self, key: Key) -> Option<&'static T> {
        self.made.lock().iter().find(|(k, _)| *k == key).and_then(|(_, t)| t.as_ref().ok().copied())
    }

    /// The card's object, made by `make` if this is the first call for it (a second caller meanwhile waits and
    /// gets the same). A failed `make` is kept: every later call gets its refusal and `make` never runs again.
    pub fn get_or_make(&self, key: Key, make: impl FnOnce() -> Result<T, String>) -> Result<&'static T, String> {
        let mut made = self.made.lock();
        if let Some((_, t)) = made.iter().find(|(k, _)| *k == key) {
            return t.clone().map_err(|e| format!("{e} (at the first try in this boot; not tried again)"));
        }
        let t = make().map(|t| &*Box::leak(Box::new(t)));
        made.push((key, t.clone()));
        t
    }
}

static OWNERS: Slot<Owner> = Slot::new("amdgpu.rdna4.owner");

/// The card's owner if a stage call made it (never maps).
pub fn get(key: Key) -> Option<&'static Owner> {
    OWNERS.get(key)
}

/// The refusal of the second card, before any look at its BARs.
pub const NOT_DISPLAY: &str = "not the card that shows the picture: the second card keeps no mappings (it stays untouched)";

/// The card's owner, made on first use from the BARs the PCI scan recorded (thread context, no driver lock held).
pub fn of(dev: &Device) -> Result<&'static Owner, String> {
    if !dev.display {
        return Err(String::from(NOT_DISPLAY));
    }
    if let Some(o) = OWNERS.get(dev.key) {
        return Ok(o);
    }
    let card = super::live::card_now(dev).ok_or("the card is not attached")?;
    let (Some(bar0), Some(bar2), Some(bar5)) = (card.facts.bar0, card.facts.bar2, card.facts.bar5) else { return Err(String::from("BAR0, BAR2 or BAR5 missing")) };
    let index = dev.index;
    OWNERS.get_or_make(dev.key, || map(index, bar0, bar2, bar5))
}

/// The three mappings of one card's BARs (`of` keeps them in the kernel's slot; a ktest maps other devices). BAR0
/// first: it is the one likeliest to fail (16 GiB of the kernel's vmap room), and its window unmaps when dropped,
/// where the uncached mappings stay; BAR2's few pages last.
pub fn map(index: usize, bar0: BarFact, bar2: BarFact, bar5: BarFact) -> Result<Owner, String> {
    let vram = CarveWindow::map(bar0.phys, bar0.bytes, CacheType::WriteCombining).map_err(|e| format!("BAR0 write-combined ({} bytes): {e:?}", bar0.bytes))?;
    let uc = |b: BarFact, bytes: u64, what: &str| hal::mmio::map_device(b.phys, bytes as usize, CacheType::Uncached).map_err(|e| format!("{what}: {e:?}"));
    let regs = uc(bar5, bar5.bytes, "BAR5")?;
    let bells = kernel_doorbell_bytes(MAX_ASSIGNMENT, bar2.bytes).min(bar2.bytes);
    let doorbells = uc(bar2, bells, "BAR2")?;
    klog::event!(Info, "gx", "rdna4.owner", card = index, bar5 = klog::Hex(bar5.phys), doorbells = klog::Hex(bar2.phys), doorbell_bytes = bells, vram = klog::Hex(bar0.phys), vram_bytes = bar0.bytes;
        "the card's registers, kernel doorbells and VRAM are mapped for the boot");
    Ok(Owner { bar5: regs, doorbells, vram, hang: Hang::new(), rt: ksync::Once::new() })
}
