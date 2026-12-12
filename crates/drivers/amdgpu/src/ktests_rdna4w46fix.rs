//! Wave 46 (IN fix) on the fake card, over GD's backend (`ktests_rdna4gd`'s rig): a client VM writes nothing to a
//! lost card (no table store, no HDP flush) and keeps what its tables reach; a userptr of read-only memory maps
//! without WRITEABLE, as Linux's `amdgpu_ttm_tt_pte_flags` (amdgpu_ttm.c:1471-1483); gopfb's one flip slot stays the
//! 780M's at boot and the card's `cardflip::install` answers a plain Err there until wave 47 decides who holds it.

use crate::ktests_rdna4gd::rig;
use crate::rdna4::cardvm::CardGpuVm;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use drm::dma_buf::Exporter;
use drm::gpu::{BoPlace, GpuDevice, GpuVm, PtOp};
use drm::uapi::*;
use ktest::kassert;
use linux::errno::EIO;
use mm::device::Aperture;
use vfs::Errno;

const V: u64 = 1 << 34;
const P: u64 = 4096;
const RW: u32 = AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_PAGE_WRITEABLE;

fn as_card(v: &Arc<dyn GpuVm>) -> Result<&CardGpuVm, String> {
    v.as_any().and_then(|a| a.downcast_ref::<CardGpuVm>()).ok_or_else(|| String::from("not the card's VM"))
}

fn map(vm: &Arc<dyn GpuVm>, va: u64, mem: &Arc<dyn Exporter>, place: BoPlace) -> Result<(), Errno> {
    let u = vm.update(&[PtOp::Map { va, pages: 1, mem: mem.clone(), first: 0, place: Some(place), uswc: false, flags: RW, bo_flags: 0 }]);
    match u.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// A VM mapped before the hang: afterwards a map and a clear answer EIO, no register is written, the tables still
/// reach the page they reached.
#[inline(never)]
pub(crate) fn lost_vm() -> ktest::TestResult {
    let r = rig(0xD8)?;
    let owner = mm::dma_pages::PinOwner::new(50);
    let vram = r.gpu.bo_memory(BoPlace::Vram, 1, 1, false, &owner).map_err(|e| format!("VRAM: errno {e}"))?;
    let v = r.gpu.vm_create(7).map_err(|e| format!("vm: errno {e}"))?;
    map(&v, V, &vram, BoPlace::Vram).map_err(|e| format!("map before the hang: errno {e}"))?;
    let before = as_card(&v)?.walk(V).ok_or("the VM is gone")?.0.map_err(|e| format!("{e:?}"))?;
    kassert!(r.bars.hang.lost(0, "test"), "the hang flag");
    let writes = r.bars.lend(|m| m.writes.len())?;
    kassert!(map(&v, V + P, &vram, BoPlace::Vram) == Err(EIO), "a map on a lost card");
    let clear = v.update(&[PtOp::Clear { va: V, pages: 1 }]);
    kassert!(clear.done == 0 && clear.error == Some(EIO), "a clear on a lost card: {} done, {:?}", clear.done, clear.error);
    let after = r.bars.lend(|m| m.writes.len())?;
    kassert!(after == writes, "{} register writes reached the lost card", after - writes);
    let still = as_card(&v)?.walk(V).ok_or("the VM is gone")?.0.map_err(|e| format!("{e:?}"))?;
    kassert!(still.addr == before.addr, "the tables changed after the hang: {still:?}, before {before:?}");
    kassert!(matches!(as_card(&v)?.walk(V + P), Some((Err(_), _))), "the map after the hang reached the tables");
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.lost_vm", Safe, lost_vm);

/// A GTT object's pages handed out as a userptr of read-only memory would be.
struct ReadOnly(Arc<dyn Exporter>);

impl Exporter for ReadOnly {
    fn name(&self) -> &'static str {
        "amdgpu"
    }
    fn size(&self) -> u64 {
        self.0.size()
    }
    fn aperture(&self) -> Option<Aperture> {
        None
    }
    fn page_phys(&self, page: u64) -> Option<u64> {
        self.0.page_phys(page)
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        self.0.read(off, out)
    }
    fn write(&self, _off: u64, _data: &[u8]) -> bool {
        false
    }
    fn read_only(&self) -> bool {
        true
    }
}

/// The same pages map writeable as an object of their own and read-only as a read-only userptr, whatever the VA
/// asked.
#[inline(never)]
pub(crate) fn userptr_readonly() -> ktest::TestResult {
    let r = rig(0xD9)?;
    let owner = mm::dma_pages::PinOwner::new(50);
    let gtt = r.gpu.bo_memory(BoPlace::Gtt, 1, 1, false, &owner).map_err(|e| format!("GTT: errno {e}"))?;
    let ro: Arc<dyn Exporter> = Arc::new(ReadOnly(gtt.clone()));
    let v = r.gpu.vm_create(8).map_err(|e| format!("vm: errno {e}"))?;
    map(&v, V, &gtt, BoPlace::Gtt).map_err(|e| format!("map: errno {e}"))?;
    map(&v, V + P, &ro, BoPlace::Gtt).map_err(|e| format!("map read-only: errno {e}"))?;
    let vm = as_card(&v)?;
    let w = vm.walk(V).ok_or("the VM is gone")?.0.map_err(|e| format!("{e:?}"))?;
    let o = vm.walk(V + P).ok_or("the VM is gone")?.0.map_err(|e| format!("{e:?}"))?;
    kassert!(w.writeable && w.readable, "the object's own mapping: {w:?}");
    kassert!(!o.writeable && o.readable && o.addr == w.addr, "the read-only userptr's mapping: {o:?}, the object's {w:?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.userptr_readonly", Safe, userptr_readonly);

/// Wave 47: gopfb's one flip engine is the driver's whose GPU shows the console (`consoleslot`), on every machine as
/// the boot left it: in QEMU no GPU does and the slot is empty; on the Gaming-PC it is the card's (behind the hang's
/// door) once its start took it, on the Mini-PC the 780M's, never the other's. No device of this machine that shows
/// no picture, and none made here, reaches the slot: their install is not even called.
pub(crate) fn flip_slot() -> ktest::TestResult {
    static CALLED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    fn never() -> Result<(), &'static str> {
        CALLED.store(true, core::sync::atomic::Ordering::SeqCst);
        Err("a device that shows no picture asked for gopfb's slot")
    }
    let reg = crate::devs::registry();
    let slot = gopfb::fbdev::flip::get();
    let cards = slot.is_some_and(|e| core::ptr::addr_eq(e, &crate::rdna4::flipoff::ENGINE));
    match reg.display().map(|d| d.family) {
        None => kassert!(slot.is_none(), "a flip engine in gopfb's slot on a machine no GPU of which shows the console"),
        Some(crate::devs::Family::Rdna4) => kassert!(slot.is_none() || cards, "gopfb's slot holds another engine than the card's, which shows the console"),
        Some(f) => kassert!(!cards, "the card's engine in gopfb's slot, but the {f:?} shows the console"),
    }
    let made = [crate::devs::Family::Rdna4, crate::devs::Family::Phoenix].map(|family| crate::devs::Device::detached(crate::devs::Key::new(0, 0xEA, 0, 0), 0, family, false));
    for dev in reg.all().iter().copied().filter(|d| !d.display).chain(made) {
        let r = crate::consoleslot::take(dev, never);
        kassert!(r.as_ref().is_err_and(|e| e.contains("does not show the firmware's picture")), "{:?} {}: {r:?}", dev.family, dev.key);
    }
    kassert!(!CALLED.load(core::sync::atomic::Ordering::SeqCst), "the install of a device that shows no picture was called");
    kassert!(gopfb::fbdev::flip::get().is_some() == slot.is_some(), "gopfb's slot changed");
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.flip_slot", Safe, flip_slot);
