//! Wave 46 (GD): the proof the card's backend passes before its node appears (the 780M's is `hw::check`), the same
//! on the card and on the fake card: an object per kind of memory (VRAM, GTT, write-combined GTT, a DCC object), its
//! CPU view (cleared, written, read back), one VM with every page mapped and walked through the tables in VRAM as
//! GFXHUB walks them (GFX 12's entries: VRAM local and NC, GTT snooped, USWC uncached, DCC's bit), the high half of
//! the address space, a PRT range, a CLEAR's hole, then everything given back: the heap's used bytes, GTT, the VMs.
//! The card runs none of it. The job half's part (a job of a client VM on each ring) is JB's (`jobs` comes with it).

use super::cardgpu::CardGpu;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use amdgpu_fmt::pte12::{self, MTYPE_NC, MTYPE_UC};
use amdgpu_fmt::walk12::{Miss, Translation};
use drm::dma_buf::Exporter;
use drm::gem::AMDGPU_GEM_CREATE_GFX12_DCC;
use drm::gpu::{BoPlace, GpuDevice, GpuVm, PtOp};
use drm::uapi::*;
use mm::dma_pages::PinOwner;

use crate::bo::PAGE;
/// Where in a page the walks look (any offset inside it: the walk keeps it).
const PROBE: u64 = 0x18;
/// Where the check maps (nothing else uses this VM).
const AT: u64 = 1 << 34;
/// A page in the upper half (DEV_INFO's `high_va_offset` with the hole taken out).
const HIGH: u64 = 0x8000_0001_0000;
const RW: u32 = AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_PAGE_WRITEABLE;
const PIN_SHARE: u64 = 50;

struct Case {
    what: &'static str,
    mem: Arc<dyn Exporter>,
    place: BoPlace,
    uswc: bool,
    flags: u32,
    bo_flags: u64,
    /// The walk's system bit, snoop bit and memory type, and whether the leaf carries DCC.
    system: bool,
    snooped: bool,
    mtype: u64,
    dcc: bool,
}

/// `Ok(lines)`: all as it must be; nothing stays behind either way.
pub fn run(g: &CardGpu) -> Result<Vec<String>, String> {
    given_back(g, checked)
}

/// What the backend holds that the proof, and a program that ended, give back: the heaps' used bytes, GTT, the VMs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Holds {
    pub user_used: u64,
    pub table_used: u64,
    pub gtt: u64,
    pub vms: usize,
}

pub(crate) fn holds(g: &CardGpu) -> Holds {
    let b = g.io().rt.mem.heaps.bytes();
    Holds { user_used: b.user_used, table_used: b.table_used, gtt: g.memory().gtt_usage, vms: g.io().rt.vms.lock().len() }
}

/// `check`'s lines once the heap's used bytes, GTT and the VMs are as before it (the ktests hand in a check that
/// keeps something).
pub(crate) fn given_back(g: &CardGpu, check: impl FnOnce(&CardGpu) -> Result<Vec<String>, String>) -> Result<Vec<String>, String> {
    let before = holds(g);
    let r = check(g);
    let after = holds(g);
    let mut lines = r?;
    if after != before {
        return Err(format!("not everything came back: {before:?} before, {after:?} after"));
    }
    let after = g.io().rt.mem.heaps.bytes();
    lines.push(format!("backend check: everything given back ({} MiB of GEM slabs, {} MiB of table slabs stay with the heaps)", after.user_slabs >> 20, after.table_slabs >> 20));
    Ok(lines)
}

fn vram_offset(g: &CardGpu, mem: &Arc<dyn Exporter>, page: u64) -> Option<u64> {
    mem.page_phys(page)?.checked_sub(g.io().rt.mem.heaps.carve.phys_base())
}

fn walk_all(g: &CardGpu, vm: &super::cardvm::CardGpuVm, c: &Case, at: u64) -> Result<(), String> {
    for k in 0..c.mem.size() / PAGE {
        let va = at + k * PAGE + PROBE;
        let (t, leaf) = vm.walk(va).ok_or("the VM is gone")?;
        let t: Translation = t.map_err(|e| format!("{}: page {k}: {e:?}", c.what))?;
        let want = if c.system { c.mem.page_phys(k) } else { vram_offset(g, &c.mem, k) }.ok_or("no frame")? + PROBE;
        let ok = t.addr == want && t.system == c.system && t.snooped == c.snooped && t.mtype == c.mtype && t.readable && t.writeable == (c.flags & AMDGPU_VM_PAGE_WRITEABLE != 0) && (leaf & pte12::DCC != 0) == c.dcc;
        if !ok {
            return Err(format!("{}: page {k} walks to {t:?} (leaf {leaf:#x}), want {want:#x}", c.what));
        }
    }
    Ok(())
}

fn checked(g: &CardGpu) -> Result<Vec<String>, String> {
    let e = |what: &'static str| move |x: i64| format!("{what}: errno {x}");
    let mut lines = Vec::new();
    let owner = PinOwner::new(PIN_SHARE);
    let dcc = AMDGPU_GEM_CREATE_GFX12_DCC;
    let vram = g.bo_memory(BoPlace::Vram, 512 + 16, 1, false, &owner).map_err(e("VRAM object"))?;
    let dccobj = g.bo_memory_flags(BoPlace::Vram, 64, 1, false, dcc, &owner).map_err(e("DCC object"))?;
    let gtt = g.bo_memory(BoPlace::Gtt, 64, 1, false, &owner).map_err(e("GTT object"))?;
    let wc = g.bo_memory(BoPlace::Gtt, 8, 1, true, &owner).map_err(e("write-combined GTT object"))?;
    for off in [0, vram.size() - 8] {
        let mut b = [0xffu8; 8];
        if !vram.read(off, &mut b) || b != [0; 8] {
            return Err(format!("VRAM object at {off:#x} reads {b:x?}, not cleared"));
        }
        let pat = (off | 0x5a5a_0000_0000_0001).to_le_bytes();
        if !vram.write(off, &pat) || !vram.read(off, &mut b) || b != pat {
            return Err(format!("VRAM object at {off:#x}: wrote {pat:x?}, read {b:x?}"));
        }
    }
    let align = g.io().rt.mem.dcc_align;
    if vram_offset(g, &dccobj, 0).is_none_or(|o| !o.is_multiple_of(align)) {
        return Err(format!("the DCC object does not lie on {align:#x}"));
    }
    lines.push(format!("backend check: VRAM object of {} KiB cleared, written and read back through its window; the DCC object on {} KiB", vram.size() >> 10, align >> 10));
    let vm = g.new_vm(0).map_err(e("VM"))?;
    let cases = [
        Case { what: "VRAM", mem: vram.clone(), place: BoPlace::Vram, uswc: false, flags: RW, bo_flags: 0, system: false, snooped: false, mtype: MTYPE_NC, dcc: false },
        Case { what: "VRAM DCC", mem: dccobj.clone(), place: BoPlace::Vram, uswc: false, flags: RW, bo_flags: dcc, system: false, snooped: false, mtype: MTYPE_NC, dcc: true },
        Case { what: "GTT", mem: gtt.clone(), place: BoPlace::Gtt, uswc: false, flags: RW | AMDGPU_VM_PAGE_EXECUTABLE, bo_flags: 0, system: true, snooped: true, mtype: MTYPE_NC, dcc: false },
        Case { what: "GTT USWC", mem: wc.clone(), place: BoPlace::Gtt, uswc: true, flags: AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_MTYPE_UC, bo_flags: 0, system: true, snooped: false, mtype: MTYPE_UC, dcc: false },
    ];
    let mut at = AT;
    for c in &cases {
        let pages = c.mem.size() / PAGE;
        let op = PtOp::Map { va: at, pages, mem: c.mem.clone(), first: 0, place: Some(c.place), uswc: c.uswc, flags: c.flags, bo_flags: c.bo_flags };
        if let Some(err) = vm.update(core::slice::from_ref(&op)).error {
            return Err(format!("{} map: errno {err}", c.what));
        }
        walk_all(g, &vm, c, at)?;
        lines.push(format!("backend check: {}: {pages} pages walk to their memory", c.what));
        at = (at + pages * PAGE).next_multiple_of(2 << 20);
    }
    let high = Case { what: "GTT in the upper half", mem: gtt.clone(), place: BoPlace::Gtt, uswc: false, flags: RW, bo_flags: 0, system: true, snooped: true, mtype: MTYPE_NC, dcc: false };
    let op = PtOp::Map { va: HIGH, pages: 64, mem: gtt.clone(), first: 0, place: Some(BoPlace::Gtt), uswc: false, flags: RW, bo_flags: 0 };
    if let Some(err) = vm.update(core::slice::from_ref(&op)).error {
        return Err(format!("upper half map: errno {err}"));
    }
    walk_all(g, &vm, &high, HIGH)?;
    if let Some(err) = vm.update(&[PtOp::Prt { va: at, pages: 512 + 8, flags: AMDGPU_VM_PAGE_PRT }]).error {
        return Err(format!("PRT map: errno {err}"));
    }
    if !matches!(vm.walk(at + (512 + 7) * PAGE), Some((Err(Miss::Prt), _))) {
        return Err(String::from("the PRT range does not walk as PRT"));
    }
    // A CLEAR in the middle of the first mapping: a hole, the rest stays; the memory stays until it ran.
    if let Some(err) = vm.update(&[PtOp::Clear { va: AT + PAGE, pages: 2 }]).error {
        return Err(format!("clear: errno {err}"));
    }
    let hole = matches!(vm.walk(AT + PAGE), Some((Err(Miss::InvalidPte(_) | Miss::InvalidPde(_)), _)));
    if !hole || !matches!(vm.walk(AT + 3 * PAGE), Some((Ok(_), _))) {
        return Err(String::from("the CLEAR left the wrong walk"));
    }
    lines.push(format!("backend check: the upper half, PRT and CLEAR walk as they must; PASID {}", vm.pasid()));
    drop(vm);
    Ok(lines)
}
