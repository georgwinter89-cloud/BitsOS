//! Wave 46 (GD): the card's client VMs through the backend on the fake card (`ktests_rdna4gd`'s rig): GEM_VA maps
//! of radeonsi's objects that the tables in VRAM resolve as GFX 12 must (VRAM local and NC, GTT snooped, USWC not,
//! DCC's bit, UNCACHED as UC, COHERENT as NC unlike GFX 11), REPLACE, PRT, a CLEAR's hole, a job of the VM on the
//! fake card's GFXHUB that walks the backend's tables; and the VM's lifetimes: memory a running job may reach stays,
//! a deferred update waits for its fence and ends with ESRCH when its VM goes, a store the card did not take breaks
//! the VM.

use crate::ktests_hw::{BASE, KERNEL, KMem, gem, va};
use crate::ktests_rdna4gd::{M, P, Rig, file, rig};
use crate::rdna4::cardvm::CardGpuVm;
use crate::rdna4::cardrt;
use crate::rdna4::guard::Mc;
use crate::rdna4::ihhooks::Table;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use amdgpu_fmt::gfx12;
use amdgpu_fmt::jobframe::Ib;
use amdgpu_fmt::pte12::{self, MTYPE_NC, MTYPE_UC};
use amdgpu_fmt::walk12::Miss;
use drm::device;
use drm::fence::{self, Fence};
use drm::gem::AMDGPU_GEM_CREATE_GFX12_DCC;
use drm::gpu::{BoPlace, GpuDevice, GpuVm, PtOp};
use drm::node::OpenDrm;
use drm::uapi::*;
use ktest::kassert;

const V: u64 = 1 << 34;
const RW: u32 = AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_PAGE_WRITEABLE;
const RWX: u32 = RW | AMDGPU_VM_PAGE_EXECUTABLE;

/// The file's VM as the backend's type.
fn card_vm(f: &OpenDrm) -> Result<Arc<dyn GpuVm>, String> {
    f.drm_file().vm.backend_vm().ok_or_else(|| String::from("no VM"))
}

fn as_card(v: &Arc<dyn GpuVm>) -> Result<&CardGpuVm, String> {
    v.as_any().and_then(|a| a.downcast_ref::<CardGpuVm>()).ok_or_else(|| String::from("not the card's VM"))
}

/// What a page must walk to: VRAM offset or DMA address of the object's page, system, snooped, memory type, DCC.
struct Want {
    handle: u32,
    system: bool,
    snooped: bool,
    mtype: u64,
    dcc: bool,
    write: bool,
}

fn check(r: &Rig, f: &OpenDrm, vm: &CardGpuVm, at: u64, pages: u64, w: &Want, what: &str) -> ktest::TestResult {
    check_from(r, f, vm, at, 0, pages, w, what)
}

/// `pages` pages at `at` walk to the object's pages from its page `first` on.
#[allow(clippy::too_many_arguments)]
fn check_from(r: &Rig, f: &OpenDrm, vm: &CardGpuVm, at: u64, first: u64, pages: u64, w: &Want, what: &str) -> ktest::TestResult {
    let bo = f.drm_file().bo(w.handle).ok_or("no object")?;
    let base = r.gpu.io().rt.mem.heaps.carve.phys_base();
    for k in 0..pages {
        let (t, leaf) = vm.walk(at + k * P + 0x40).ok_or("the VM is gone")?;
        let t = t.map_err(|e| format!("{what}: page {k}: {e:?}"))?;
        let phys = bo.memory().page_phys(first + k).ok_or("no frame")?;
        let want = if w.system { phys } else { phys - base } + 0x40;
        kassert!(
            t.addr == want && t.system == w.system && t.snooped == w.snooped && t.mtype == w.mtype && (leaf & pte12::DCC != 0) == w.dcc && t.readable && t.writeable == w.write,
            "{what}: page {k}: {t:?} leaf {leaf:#x}, want {want:#x}"
        );
    }
    Ok(())
}

fn hole(vm: &CardGpuVm, at: u64) -> bool {
    matches!(vm.walk(at), Some((Err(Miss::InvalidPte(_) | Miss::InvalidPde(_)), _)))
}

/// GEM_VA of every kind of object radeonsi makes, walked through the tables in VRAM.
#[inline(never)]
pub(crate) fn va_maps() -> ktest::TestResult {
    let mut r = rig(0x62)?;
    let (dev, f) = file(&r)?;
    let res = va_checks(&mut r, &f);
    drop(f);
    device::unregister(&dev);
    res?;
    let h = r.gpu.io().rt.mem.heaps.bytes();
    kassert!(h.user_used == 0 && h.table_used == 0 && r.gpu.vms_alive() == 0 && r.gpu.io().rt.vms.lock().is_empty(), "left: {h:?}, {} VMs", r.gpu.vms_alive());
    Ok(())
}

fn va_checks(r: &mut Rig, f: &OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let (vram, gtt) = (AMDGPU_GEM_DOMAIN_VRAM, AMDGPU_GEM_DOMAIN_GTT);
    let dcc = AMDGPU_GEM_CREATE_GFX12_DCC as u32;
    let o = [
        ("VRAM", gem(f, &m, 2 * M + 16 * P, vram, AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED)?, false, false, MTYPE_NC, false),
        ("GTT", gem(f, &m, 16 * P, gtt, 0)?, true, true, MTYPE_NC, false),
        ("GTT USWC", gem(f, &m, 8 * P, gtt, AMDGPU_GEM_CREATE_CPU_GTT_USWC)?, true, false, MTYPE_NC, false),
        ("DCC", gem(f, &m, 64 * P, vram, dcc)?, false, false, MTYPE_NC, true),
        ("UNCACHED", gem(f, &m, 16 * P, vram, AMDGPU_GEM_CREATE_UNCACHED)?, false, false, MTYPE_UC, false),
        // GFX 12 has no COHERENT rule (gmc_v12_0_get_vm_pte): NC, where GFX 11 maps it UC.
        ("COHERENT", gem(f, &m, 16 * P, vram, AMDGPU_GEM_CREATE_COHERENT)?, false, false, MTYPE_NC, false),
    ];
    let mut at = V;
    let mut placed = Vec::new();
    for (what, h, system, snooped, mtype, d) in o {
        let size = f.drm_file().bo(h).ok_or("no object")?.size();
        va(f, &m, h, AMDGPU_VA_OP_MAP, RWX, at, 0, size)?;
        placed.push((what, h, at, size / P, Want { handle: h, system, snooped, mtype, dcc: d, write: true }));
        at = (at + size).next_multiple_of(2 * M);
    }
    let v = card_vm(f)?;
    let vm = as_card(&v)?;
    for (what, _, at, pages, w) in &placed {
        check(r, f, vm, *at, *pages, w, what)?;
    }
    // The VA's own types: UC asked of a GTT object, read-only.
    let (_, g, gat, _, _) = &placed[1];
    va(f, &m, *g, AMDGPU_VA_OP_REPLACE, AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_MTYPE_UC, *gat, 0, 4 * P)?;
    check(r, f, vm, *gat, 4, &Want { handle: *g, system: true, snooped: true, mtype: MTYPE_UC, dcc: false, write: false }, "REPLACE with UC, read-only")?;
    let rest = Want { handle: *g, system: true, snooped: true, mtype: MTYPE_NC, dcc: false, write: true };
    check_from(r, f, vm, gat + 4 * P, 4, 12, &rest, "the GTT mapping's rest after REPLACE")?;
    // PRT, and a CLEAR's hole in the VRAM mapping with the rest kept.
    va(f, &m, 0, AMDGPU_VA_OP_MAP, AMDGPU_VM_PAGE_PRT, at, 0, 8 * P)?;
    kassert!(matches!(vm.walk(at + 3 * P), Some((Err(Miss::Prt), _))), "PRT");
    va(f, &m, 0, AMDGPU_VA_OP_CLEAR, 0, V + P, 0, 2 * P)?;
    kassert!(hole(vm, V + P) && hole(vm, V + 2 * P), "the CLEAR's hole");
    let kept = Want { handle: placed[0].1, system: false, snooped: false, mtype: MTYPE_NC, dcc: false, write: true };
    check_from(r, f, vm, V, 0, 1, &kept, "the VRAM mapping's first page after the CLEAR")?;
    check_from(r, f, vm, V + 3 * P, 3, 8, &kept, "the VRAM mapping after the CLEAR")?;
    gpu_walks(r, f, vm, placed[0].1, V + 3 * P)?;
    drop(v);
    for (_, h, ..) in placed {
        m.put(&drm_gem_close { handle: h, pad: 0 });
        f.ioctl_as(DRM_IOCTL_GEM_CLOSE, BASE, &m, KERNEL).map_err(|e| format!("GEM_CLOSE: errno {e}"))?;
    }
    Ok(())
}

/// A job of the VM on the fake card's first kernel queue: its IB (in the VRAM object, written by the CPU through
/// the object's window) writes the ring test's value into the next page, both reached through the backend's tables
/// by GFXHUB with VMID 7 and the VM's PASID.
fn gpu_walks(r: &mut Rig, f: &OpenDrm, vm: &CardGpuVm, h: u32, at: u64) -> ktest::TestResult {
    let bo = f.drm_file().bo(h).ok_or("no object")?;
    let first = (at - V) / P;
    let mut ib = Vec::new();
    gfx12::ib_test(&mut ib, at + P).map_err(|e| format!("{e:?}"))?;
    let words: Vec<u8> = ib.iter().flat_map(|d| d.to_le_bytes()).collect();
    kassert!(bo.write(first * P, &words), "the IB through the object's window");
    let pd = vm.pd_addr().ok_or("no directory")?;
    let table = Table::new("amdgpu.rdna4.gd.hooks");
    cardrt::register(&r.gpu.io().rt, r.c.key, &table);
    let hooks = table.of(r.c.key);
    let l = r.c.fake.s.layout.clone().ok_or("no layout")?;
    let model = r.bars.take().ok_or("no model")?;
    let mut card = Mc { hw: model, base: l.mc_base, bytes: l.vram_bytes };
    let ran = crate::ktests_rdna4join::job(&mut r.c, &mut card, 0, pd, Some(vm.pasid()), Ib { addr: at, len_dw: ib.len() as u32 }, &hooks);
    r.bars.put(Some(card.hw));
    ran?;
    let mut b = [0u8; 4];
    kassert!(bo.read((first + 1) * P, &mut b) && u32::from_le_bytes(b) == gfx12::RING_TEST_VALUE, "the job's write: {b:x?}");
    kassert!(r.gpu.io().rt.faults.count() == 0, "the job faulted: {:?}", r.gpu.io().rt.faults.noted());
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.va", Safe, va_maps);

/// A VM's lifetimes on the backend: a job's hold keeps what a CLEAR cut, a deferred update waits for its fence,
/// a VM that goes ends its deferred updates with ESRCH, a store the card did not take breaks the VM.
#[inline(never)]
pub(crate) fn lifetimes() -> ktest::TestResult {
    let r = rig(0x63)?;
    held_through_a_job(&r)?;
    deferred(&r)?;
    broken(&r)?;
    let h = r.gpu.io().rt.mem.heaps.bytes();
    kassert!(h.user_used == 0 && h.table_used == 0 && r.gpu.io().rt.vms.lock().is_empty(), "left: {h:?}");
    Ok(())
}

fn object(r: &Rig, pages: u64) -> Result<Arc<dyn drm::dma_buf::Exporter>, String> {
    let owner = mm::dma_pages::PinOwner::new(50);
    r.gpu.bo_memory(BoPlace::Vram, pages, 1, false, &owner).map_err(|e| format!("object: errno {e}"))
}

fn map(mem: &Arc<dyn drm::dma_buf::Exporter>, at: u64) -> PtOp {
    PtOp::Map { va: at, pages: mem.size() / P, mem: mem.clone(), first: 0, place: Some(BoPlace::Vram), uswc: false, flags: RW, bo_flags: 0 }
}

fn held_through_a_job(r: &Rig) -> ktest::TestResult {
    let used = |r: &Rig| r.gpu.io().rt.mem.heaps.bytes().user_used;
    let before = used(r);
    let vm = r.gpu.new_vm(1).map_err(|e| format!("VM: errno {e}"))?;
    let mem = object(r, 16)?;
    kassert!(vm.update(&[map(&mem, V)]).error.is_none(), "map");
    drop(mem);
    let job = vm.job().map_err(|e| format!("job: errno {e}"))?;
    let pasid = vm.pasid();
    kassert!(r.gpu.io().rt.vms.lock().seq_and_jobs(pasid).map(|x| x.1) == Some(1), "the job counted in CardVms");
    kassert!(vm.update(&[PtOp::Clear { va: V, pages: 16 }]).error.is_none(), "clear");
    kassert!(vm.counts().1 == 1 && used(r) == before + 16 * P, "a running job's memory went: {:?}, used {:#x}", vm.counts(), used(r));
    // The VM itself goes while the job holds it: nothing is given back yet.
    drop(vm);
    kassert!(r.gpu.io().rt.vms.lock().pd_addr(pasid).is_some() && used(r) == before + 16 * P, "the VM went under its job");
    drop(job);
    kassert!(used(r) == before && r.gpu.io().rt.vms.lock().pd_addr(pasid).is_none(), "after the job: used {:#x}", used(r));
    Ok(())
}

fn deferred(r: &Rig) -> ktest::TestResult {
    let vm = r.gpu.new_vm(2).map_err(|e| format!("VM: errno {e}"))?;
    let mem = object(r, 4)?;
    let dep = Fence::new(fence::context_alloc(1), 1, "gd", "test");
    let u = vm.update_after(&[map(&mem, V)], core::slice::from_ref(&dep));
    let done = u.fence.ok_or("no fence for a deferred update")?;
    kassert!(u.error.is_none() && !fence::is_signaled(&done) && hole(&vm, V), "the update ran before its dependency");
    dep.signal();
    settled(&done)?;
    kassert!(fence::status(&done) == 1 && matches!(vm.walk(V), Some((Ok(_), _))), "after the dependency");
    // A deferred update of a VM that goes: its fence ends with ESRCH, nothing ran.
    let dep = Fence::new(fence::context_alloc(1), 1, "gd", "test");
    let u = vm.update_after(&[PtOp::Clear { va: V, pages: 4 }], core::slice::from_ref(&dep));
    let done = u.fence.ok_or("no fence")?;
    drop(vm);
    settled(&done)?;
    kassert!(fence::status(&done) == -(linux::errno::ESRCH as i32), "a dropped update: {}", fence::status(&done));
    drop(dep);
    Ok(())
}

/// Waits (bounded) for `f`: the VM's pump writes the tables on a thread of its own in the kernel, which also holds
/// the VM until it is done (inline on the host).
fn settled(f: &Arc<Fence>) -> ktest::TestResult {
    let t0 = time::now_ns();
    while !fence::is_signaled(f) {
        kassert!(time::now_ns().saturating_sub(t0) < 5_000_000_000, "a deferred update did not end within 5 s");
        ksync::yield_now();
    }
    Ok(())
}

fn broken(r: &Rig) -> ktest::TestResult {
    let vm = r.gpu.new_vm(3).map_err(|e| format!("VM: errno {e}"))?;
    let mem = object(r, 4)?;
    // The card takes no store (its memory is away): the map's entries do not land.
    let model = r.bars.take();
    let u = vm.update(&[map(&mem, V)]);
    r.bars.put(model);
    kassert!(u.error == Some(linux::errno::EIO) && vm.counts().3, "a store the card did not take: {:?}, {:?}", u.error, vm.counts());
    kassert!(vm.update(&[map(&mem, V + 2 * M)]).error == Some(linux::errno::EIO) && vm.job().err() == Some(linux::errno::EIO), "a broken VM changed again");
    drop(vm);
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.lifetimes", Safe, lifetimes);
