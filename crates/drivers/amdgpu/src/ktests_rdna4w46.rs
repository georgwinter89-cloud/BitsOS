//! Wave 46, IN: the join of GD's backend and JB's job half on the fake card after RT's start ran the whole chain,
//! with the runtime made by `cardrt::make` and every hook in `ihhooks::HOOKS` (the rig: `ktests_rdna4w46card`). What
//! the tests check cannot be seen on the screen:
//!
//! - `submit`: CS ioctls of a program's file reach the job half through `GpuDevice::submit` (GD's `CardJobs`): a
//!   job of the file's client VM on gfx and on compute runs through the backend's tables, a copy job (SDMA0) is
//!   refused at the uAPI and at the backend until Georg answered `job-sdma-priv-hang`, the gfx job's user fence arrives, each job held its VM through `CardGpuVm::job` and gave it back at its end; memory a CLEAR
//!   cut stays while a job that began before it runs and goes back after; a VM that is not the card's ends ENODEV;
//!   a file's reserved VMID carries its next job and goes back to the round robin after the file let it go;
//! - `vmid_wait`: with every VMID busy a backend VM's job waits holding nothing of its VM and runs once its VMID is
//!   free;
//! - `fault`: a compute job at an unmapped address stops its queue there, the VM's last fault (GD's, from the
//!   runtime's fault hook in `HOOKS`) names the address, and the job stays held with its VM;
//! - `hang`: a job past Linux's 2 s raises the owner's hang flag (JB's watch, GD's `Bars::hang`): the backend then
//!   takes no CS and no file, no ring is ready, no register is read, the PMFW is not asked, nothing more is written
//!   or rung, and the hung job keeps its VM, so nothing it may still reach goes back to the heap.
//!
//! Each phase in a function of its own and every part in a box: the release run holds a test to 48 KiB.

use crate::ktests_hw::{BASE, KERNEL, KMem, gem, va};
use crate::ktests_hw_jobs::{Ends, job};
use crate::ktests_rdna4gd::file;
use crate::ktests_rdna4jobrig::{Ctx, P, RAN, VA, sdma_ib, status, stuck_ib, write_ib};
use crate::ktests_rdna4w46card::{Joined, joined};
use crate::rdna4::cardvm::CardGpuVm;
use crate::rdna4::jobhalf::Round;
use crate::rdna4::jobpick::{COMP_HIGH, GFX, SDMA0};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use drm::device;
use drm::fence;
use drm::file::MinorKind;
use drm::gpu::{GpuDevice, GpuVm, PtOp, Register, Sensor, VmUpdate};
use drm::job::{Entity, JobIb, SchedPriority, Submission};
use drm::node::{OpenDrm, open_device};
use drm::uapi::*;
use drm::wire::Wire;
use ktest::kassert;
use linux::ab::errno_more::ECANCELED;
use linux::errno::{ENODEV, ETIME};
use rdna4_core::mes12::KERNEL_QUEUES;

const RWX: u32 = AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_PAGE_WRITEABLE | AMDGPU_VM_PAGE_EXECUTABLE;
/// The client VM's object: the IBs' page, the targets', the stuck IBs' waits, a spare page.
const PAGES: u64 = 4;
const SDMA_VALUE: u32 = 0x5D7A_0046;
/// Where the CS's arguments lie in `KMem`: the chunk pointers, the chunk headers, the chunks' data.
const PTRS: usize = 64;
const HEADS: usize = 128;
const DATA: usize = 256;

fn bytes<T: Wire>(v: &T) -> Vec<u8> {
    let mut b = alloc::vec![0u8; T::SIZE];
    let _ = v.encode(&mut b);
    b
}

fn put(m: &KMem, at: usize, b: &[u8]) {
    m.0.lock()[at..at + b.len()].copy_from_slice(b);
}

fn ctx(f: &OpenDrm, m: &KMem) -> Result<u32, String> {
    let mut a = drm_amdgpu_ctx::ZERO;
    a.set_in(&drm_amdgpu_ctx_in { op: AMDGPU_CTX_OP_ALLOC_CTX, flags: 0, ctx_id: 0, priority: 0 });
    m.put(&a);
    f.ioctl_as(DRM_IOCTL_AMDGPU_CTX, BASE, m, KERNEL).map_err(|e| format!("CTX: errno {e}"))?;
    m.0.lock()[..4].try_into().map(u32::from_le_bytes).map_err(|_| String::from("decode"))
}

/// An IB chunk of `dw` dwords at `va` for `ip`.
fn ib(ip: u32, va: u64, dw: usize) -> (u32, Vec<u8>) {
    (AMDGPU_CHUNK_ID_IB, bytes(&drm_amdgpu_cs_chunk_ib { _pad: 0, flags: 0, va_start: va, ib_bytes: dw as u32 * 4, ip_type: ip, ip_instance: 0, ring: 0 }))
}

/// One CS of `chunks`: its sequence number.
fn cs(f: &OpenDrm, m: &KMem, ctx_id: u32, chunks: &[(u32, Vec<u8>)]) -> Result<u64, String> {
    for (i, (id, data)) in chunks.iter().enumerate() {
        put(m, PTRS + 8 * i, &(BASE + (HEADS + 16 * i) as u64).to_le_bytes());
        put(m, HEADS + 16 * i, &bytes(&drm_amdgpu_cs_chunk { chunk_id: *id, length_dw: data.len() as u32 / 4, chunk_data: BASE + (DATA + 64 * i) as u64 }));
        put(m, DATA + 64 * i, data);
    }
    let mut a = drm_amdgpu_cs::ZERO;
    let _ = drm_amdgpu_cs_in { ctx_id, bo_list_handle: 0, num_chunks: chunks.len() as u32, flags: 0, chunks: BASE + PTRS as u64 }.encode(&mut a.bytes);
    put(m, 0, &bytes(&a));
    f.ioctl_as(DRM_IOCTL_AMDGPU_CS, BASE, m, KERNEL).map_err(|e| format!("CS: errno {e}"))?;
    m.0.lock()[..8].try_into().map(u64::from_le_bytes).map_err(|_| String::from("decode"))
}

/// The file's VM as the backend's type.
pub(crate) fn card_vm(f: &OpenDrm) -> Result<Arc<dyn GpuVm>, String> {
    f.drm_file().vm.backend_vm().ok_or_else(|| String::from("no VM"))
}

fn as_card(v: &Arc<dyn GpuVm>) -> Result<&CardGpuVm, String> {
    v.as_any().and_then(|a| a.downcast_ref::<CardGpuVm>()).ok_or_else(|| String::from("not the card's VM"))
}

/// The client VM's object, mapped at `VA`.
pub(crate) struct Window {
    bo: Arc<drm::gem::Bo>,
}

pub(crate) fn window(f: &OpenDrm, m: &KMem) -> Result<Window, String> {
    let h = gem(f, m, PAGES * P, AMDGPU_GEM_DOMAIN_VRAM, AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED)?;
    va(f, m, h, AMDGPU_VA_OP_MAP, RWX, VA, 0, PAGES * P)?;
    let bo = f.drm_file().bo(h).ok_or("no object")?;
    Ok(Window { bo })
}

/// The window's addresses free again for the next phase.
fn unmap(f: &OpenDrm, m: &KMem) -> ktest::TestResult {
    va(f, m, 0, AMDGPU_VA_OP_CLEAR, 0, VA, 0, PAGES * P)
}

impl Window {
    /// An IB of `words` at slot `k` of the IBs' page, written by the CPU through the object's window.
    pub(crate) fn ib(&self, k: u64, words: &[u32]) -> Result<JobIb, String> {
        let b: Vec<u8> = words.iter().flat_map(|d| d.to_le_bytes()).collect();
        kassert!(self.bo.write(k * 64, &b), "IB {k} through the object's window");
        Ok(JobIb { va: VA + k * 64, len_dw: words.len() as u32, flags: 0 })
    }
    fn get(&self, off: u64) -> u32 {
        let mut b = [0u8; 4];
        let _ = self.bo.read(off, &mut b);
        u32::from_le_bytes(b)
    }
    /// The target `k` holds the ring test's value.
    fn wrote(&self, k: u64) -> bool {
        self.get(P + k * 16) == amdgpu_fmt::gfx12::RING_TEST_VALUE
    }
}

/// Rounds of the job half until `done` (at most `rounds`).
fn settle(j: &Joined, rounds: u32, done: impl Fn() -> bool) -> ktest::TestResult {
    for _ in 0..rounds {
        if done() || j.half.round() == Round::Exit {
            break;
        }
    }
    kassert!(done(), "not done in {rounds} rounds:\n{}", j.half.describe().join("\n"));
    Ok(())
}

/// One job of `e` with `ibs` in the file's VM, through the backend's `GpuDevice::submit`.
fn submit(j: &Joined, vm: &Arc<dyn GpuVm>, e: Arc<Entity>, ibs: Vec<JobIb>) -> Result<Ends, String> {
    let (jb, ends) = job(e, ibs);
    j.r.gpu.submit(Submission { jobs: alloc::vec![jb], vm: vm.clone(), deps: Vec::new(), user_fence: None, bos: Vec::new(), generation: 0 }).map_err(|e| format!("submit: errno {e}"))?;
    j.r.gpu.kick();
    Ok(ends)
}

/// The CP queue at `doorbell` runs again from where it waits (the model's runs only at a doorbell).
fn repoll(j: &Joined, doorbell: u32) -> Result<bool, String> {
    j.model(|m| {
        let w = m.cp.doorbells.iter().rev().find(|d| d.0 == doorbell).map(|d| d.1);
        w.is_some_and(|w| crate::gpucore::psp::Hw::doorbell_write64(m, doorbell, w))
    })
}

#[inline(never)]
pub(crate) fn submit_through_the_backend() -> ktest::TestResult {
    let j = joined(0xD0)?;
    let passed = j.lines.iter().filter(|l| l.starts_with("rung job-") && l.contains(": PASS: ")).count();
    kassert!(passed == 6, "{}", j.lines.join("\n"));
    let (dev, f) = file(&j.r)?;
    let res = jobs(&j, &f).and_then(|_| held(&j, &f)).and_then(|_| reserved(&j, &f));
    drop(f);
    device::unregister(&dev);
    let left = j.stop();
    res?;
    let refused = crate::rdna4::jobcard::JobCard::refused(j.card);
    kassert!(left.is_empty() && refused == 0, "{} jobs held, {refused} accesses refused", left.len());
    let rt = &j.r.gpu.io().rt;
    let h = rt.mem.heaps.bytes();
    kassert!(h.user_used == 0 && h.table_used == 0 && j.r.gpu.vms_alive() == 0 && rt.vms.lock().is_empty(), "left: {h:?}, {} VMs", j.r.gpu.vms_alive());
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.submit", Safe, submit_through_the_backend);

/// Three CS ioctls, one per kind of ring, the gfx one with a user fence. The copy one is refused while Georg has not
/// answered `job-sdma-priv-hang` (`cardinfo::PROGRAM_COPY_JOBS`): no DMA ring for the uAPI (EINVAL before the
/// backend), and the backend's own refusal for a DMA job that got past it; the copy engine sees none of them.
#[inline(never)]
fn jobs(j: &Joined, f: &OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let w = window(f, &m)?;
    let uf = gem(f, &m, P, AMDGPU_GEM_DOMAIN_GTT, 0)?;
    let (g, c, s) = (write_ib(0)?, write_ib(1)?, sdma_ib(2, SDMA_VALUE)?);
    let (ig, ic, is) = (w.ib(0, &g)?, w.ib(1, &c)?, w.ib(2, &s)?);
    let x = ctx(f, &m)?;
    let done = j.half.shared.jobs_done.load(Ordering::Relaxed);
    let fence_chunk = (AMDGPU_CHUNK_ID_FENCE, bytes(&drm_amdgpu_cs_chunk_fence { handle: uf, offset: 8 }));
    let s1 = cs(f, &m, x, &[ib(AMDGPU_HW_IP_GFX, ig.va, g.len()), fence_chunk])?;
    cs(f, &m, x, &[ib(AMDGPU_HW_IP_COMPUTE, ic.va, c.len())])?;
    kassert!(!crate::rdna4::cardinfo::PROGRAM_COPY_JOBS && j.r.gpu.rings_ready(AMDGPU_HW_IP_DMA) == 0, "a DMA ring for programs before Georg's answer");
    let copy = cs(f, &m, x, &[ib(AMDGPU_HW_IP_DMA, is.va, s.len())]);
    kassert!(copy.as_ref().is_err_and(|e| e.contains(&format!("errno {}", linux::errno::EINVAL))), "a program's copy CS: {copy:?}");
    let sdma0 = j.half.with_inner(|i| i.rings[SDMA0].now.wptr);
    let past = submit(j, &card_vm(f)?, Ctx::new().entity(AMDGPU_HW_IP_DMA, SchedPriority::Normal), alloc::vec![w.ib(2, &s)?]);
    kassert!(past.as_ref().is_err_and(|e| e.contains(&format!("errno {}", linux::errno::EINVAL))), "a program's copy job at the backend: {:?}", past.as_ref().err());
    settle(j, 40, || j.half.shared.jobs_done.load(Ordering::Relaxed) == done + 2)?;
    kassert!(w.wrote(0) && w.wrote(1) && w.get(P + 32) != SDMA_VALUE, "the jobs' writes: {:#x} {:#x} {:#x}", w.get(P), w.get(P + 16), w.get(P + 32));
    kassert!(j.half.with_inner(|i| i.rings[SDMA0].now.wptr == sdma0 && i.rings[SDMA0].on.is_empty()), "the copy ring took a program's job");
    let mut b = [0u8; 8];
    kassert!(f.drm_file().bo(uf).ok_or("no fence object")?.read(8, &mut b) && u64::from_le_bytes(b) == s1, "the user fence: {b:x?}, the CS's number {s1}");
    let v = card_vm(f)?;
    let vm = as_card(&v)?;
    kassert!(j.r.gpu.io().rt.vms.lock().seq_and_jobs(vm.pasid()).map(|x| x.1) == Some(0), "a job's hold on its VM stayed");
    kassert!(j.r.gpu.io().rt.faults.count() == 0 && j.half.shared.faults.load(Ordering::Relaxed) == 0, "the jobs faulted: {:?}", j.r.gpu.io().rt.faults.noted());
    // A VM that is not the card's (another device's) ends ENODEV on the job thread, not through the program.
    let other: Arc<dyn GpuVm> = Arc::new(Foreign);
    let e = submit(j, &other, Ctx::new().entity(AMDGPU_HW_IP_GFX, SchedPriority::Normal), alloc::vec![ig])?;
    settle(j, 4, || fence::is_signaled(&e.finished))?;
    kassert!(status(&e) == -(ENODEV as i32), "a foreign VM's job: {}", status(&e));
    unmap(f, &m)
}

/// Another device's VM.
struct Foreign;

impl GpuVm for Foreign {
    fn update(&self, _: &[PtOp]) -> VmUpdate {
        VmUpdate { done: 0, error: Some(ENODEV), fence: None }
    }
}

/// A job that waits holds its VM: a CLEAR of the spare page cuts it off the tables, and its memory stays until the
/// job ended.
#[inline(never)]
fn held(j: &Joined, f: &OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let w = window(f, &m)?;
    let v = card_vm(f)?;
    let vm = as_card(&v)?;
    let cx = Ctx::new();
    let e = submit(j, &v, cx.entity(AMDGPU_HW_IP_GFX, SchedPriority::Normal), alloc::vec![w.ib(3, &stuck_ib(3))?])?;
    j.half.round();
    j.half.round();
    let jobs = |vm: &CardGpuVm| j.r.gpu.io().rt.vms.lock().seq_and_jobs(vm.pasid()).map(|x| x.1);
    kassert!(!fence::is_signaled(&e.finished) && jobs(vm) == Some(1), "the waiting job: {:?} on the VM", jobs(vm));
    va(f, &m, 0, AMDGPU_VA_OP_CLEAR, 0, VA + 3 * P, 0, P)?;
    kassert!(vm.counts().1 == 1, "the cut page went while the job may reach it: {:?}", vm.counts());
    // What it waits for, written; its queue polls again.
    kassert!(w.bo.write(2 * P + 3 * 16, &0x1234_5678u32.to_le_bytes()), "the wait's value");
    kassert!(repoll(j, KERNEL_QUEUES[GFX].doorbell)?, "the gfx queue's doorbell");
    settle(j, 20, || fence::is_signaled(&e.finished))?;
    kassert!(status(&e) == RAN && jobs(vm) == Some(0) && vm.counts().1 == 0, "after the job: {}, {:?}, {:?}", status(&e), jobs(vm), vm.counts());
    unmap(f, &m)
}

fn vm_op(f: &OpenDrm, m: &KMem, op: u32) -> ktest::TestResult {
    let mut a = drm_amdgpu_vm::ZERO;
    let _ = drm_amdgpu_vm_in { op, flags: 0 }.encode(&mut a.bytes);
    m.put(&a);
    f.ioctl_as(DRM_IOCTL_AMDGPU_VM, BASE, m, KERNEL).map(|_| ()).map_err(|e| format!("VM op {op}: errno {e}"))
}

/// The file reserves a VMID: its next job takes it out of GFXHUB's round robin and runs on it; after the file let
/// it go, the next job's grab gives it back.
#[inline(never)]
fn reserved(j: &Joined, f: &OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let w = window(f, &m)?;
    let v = card_vm(f)?;
    let held = || j.r.gpu.io().rt.vms.lock().gfx.reserved();
    vm_op(f, &m, AMDGPU_VM_OP_RESERVE_VMID)?;
    kassert!(held().is_none(), "reserved before a job's grab");
    let e = submit(j, &v, Ctx::new().entity(AMDGPU_HW_IP_GFX, SchedPriority::Normal), alloc::vec![w.ib(3, &stuck_ib(3))?])?;
    j.half.round();
    j.half.round();
    let on = j.half.with_inner(|i| i.rings[GFX].on.front().map(|o| o.vmid));
    kassert!(held().is_some() && on == held(), "the reserving file's job on VMID {on:?}, reserved {:?}", held());
    kassert!(w.bo.write(2 * P + 3 * 16, &0x1234_5678u32.to_le_bytes()), "the wait's value");
    kassert!(repoll(j, KERNEL_QUEUES[GFX].doorbell)?, "the gfx queue's doorbell");
    settle(j, 20, || fence::is_signaled(&e.finished))?;
    kassert!(status(&e) == RAN, "the job on the reserved VMID: {}", status(&e));
    vm_op(f, &m, AMDGPU_VM_OP_UNRESERVE_VMID)?;
    let e = submit(j, &v, Ctx::new().entity(AMDGPU_HW_IP_GFX, SchedPriority::Normal), alloc::vec![w.ib(0, &write_ib(0)?)?])?;
    settle(j, 20, || fence::is_signaled(&e.finished))?;
    kassert!(status(&e) == RAN && held().is_none(), "after the file let the VMID go: {}, reserved {:?}", status(&e), held());
    unmap(f, &m)
}

#[inline(never)]
pub(crate) fn fault_through_the_backend() -> ktest::TestResult {
    let j = joined(0xD2)?;
    let (dev, f) = file(&j.r)?;
    let res = faulted(&j, &f);
    drop(f);
    device::unregister(&dev);
    res?;
    // The stopped queue's job is held for the card, with its VM: nothing it reaches went back with the file.
    let held = j.stop();
    kassert!(held.len() == 1 && j.r.gpu.vms_alive() == 1 && j.r.gpu.io().rt.mem.heaps.bytes().user_used > 0, "{} jobs held, {} VMs", held.len(), j.r.gpu.vms_alive());
    core::mem::forget(held);
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.fault", Safe, fault_through_the_backend);

/// A compute job writes where its VM maps nothing: the queue stops at it, the job ends ETIME, and the VM's last
/// fault (`GpuVm::last_fault`, GD's read of the fault hook's notes) names the address.
#[inline(never)]
fn faulted(j: &Joined, f: &OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let w = window(f, &m)?;
    let v = card_vm(f)?;
    let mut bad = Vec::new();
    amdgpu_fmt::gfx12::ib_test(&mut bad, VA + 16 * P).map_err(|e| format!("{e:?}"))?;
    let cx = Ctx::new();
    let e = submit(j, &v, cx.entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::High), alloc::vec![w.ib(0, &bad)?])?;
    j.half.round();
    j.half.round();
    let seen = v.last_fault();
    kassert!(seen.is_some_and(|x| x.addr == VA + 16 * P && x.vmhub == AMDGPU_VMHUB_TYPE_GFX), "the VM's last fault: {seen:?}");
    j.model(|m| crate::gpucore::psp::Hw::delay_us(m, 6_000))?;
    settle(j, 4, || fence::is_signaled(&e.finished))?;
    kassert!(status(&e) == -(ETIME as i32) && cx.guilty.load(Ordering::Acquire), "the faulted job: {}", status(&e));
    kassert!(!j.r.bars.hang.is_lost() && j.half.with_inner(|i| i.rings[COMP_HIGH].dead.is_some()), "the card was called hung or the queue still takes jobs");
    Ok(())
}

/// A backend VM with an object of `PAGES` pages mapped at `VA`, made straight on the backend (the file's own VM is
/// one; this test needs eight).
struct Bare {
    vm: Arc<CardGpuVm>,
    mem: Arc<dyn drm::dma_buf::Exporter>,
}

fn bare(j: &Joined, client: u64) -> Result<Bare, String> {
    let vm = j.r.gpu.new_vm(client).map_err(|e| format!("VM: errno {e}"))?;
    let owner = mm::dma_pages::PinOwner::new(50);
    let mem = j.r.gpu.bo_memory(drm::gpu::BoPlace::Vram, PAGES, 1, false, &owner).map_err(|e| format!("object: errno {e}"))?;
    let op = PtOp::Map { va: VA, pages: PAGES, mem: mem.clone(), first: 0, place: Some(drm::gpu::BoPlace::Vram), uswc: false, flags: RWX, bo_flags: 0 };
    kassert!(vm.update(core::slice::from_ref(&op)).error.is_none(), "the map");
    Ok(Bare { vm, mem })
}

impl Bare {
    pub(crate) fn ib(&self, k: u64, words: &[u32]) -> Result<JobIb, String> {
        let b: Vec<u8> = words.iter().flat_map(|d| d.to_le_bytes()).collect();
        kassert!(self.mem.write(k * 64, &b), "IB {k}");
        Ok(JobIb { va: VA + k * 64, len_dw: words.len() as u32, flags: 0 })
    }
    fn gpu_vm(&self) -> Arc<dyn GpuVm> {
        self.vm.clone()
    }
    fn jobs(&self, j: &Joined) -> Option<u32> {
        j.r.gpu.io().rt.vms.lock().seq_and_jobs(self.vm.pasid()).map(|x| x.1)
    }
}

/// Every VMID busy: a job of an eighth backend VM waits for one with no hold on its VM (the hold taken for the grab
/// went back outside `CardVms`' lock), and runs once the VMID it waits for is free.
#[inline(never)]
pub(crate) fn vmid_wait_through_the_backend() -> ktest::TestResult {
    let j = joined(0xD5)?;
    let res = vmid_waits(&j);
    let left = j.stop();
    res?;
    kassert!(left.is_empty(), "{} jobs held", left.len());
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.vmid_wait", Safe, vmid_wait_through_the_backend);

#[inline(never)]
fn vmid_waits(j: &Joined) -> ktest::TestResult {
    let cx = Ctx::new();
    let mut vms = Vec::new();
    let mut ends = Vec::new();
    // Seven VMs with a job each that does not end: six on the normal compute rings, one on gfx.
    for k in 0..7u64 {
        let v = alloc::boxed::Box::new(bare(j, 100 + k)?);
        let ip = if k == 6 { AMDGPU_HW_IP_GFX } else { AMDGPU_HW_IP_COMPUTE };
        ends.push(submit(j, &v.gpu_vm(), cx.entity(ip, SchedPriority::Normal), alloc::vec![v.ib(0, &stuck_ib(0))?])?);
        vms.push(v);
    }
    j.half.round();
    let busy: usize = j.half.with_inner(|i| i.rings.iter().map(|r| r.on.len()).sum());
    kassert!(busy == 7, "jobs on rings: {busy}");
    let last = bare(j, 107)?;
    let e8 = submit(j, &last.gpu_vm(), cx.entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::High), alloc::vec![last.ib(0, &write_ib(0)?)?])?;
    for _ in 0..3 {
        j.half.round();
    }
    kassert!(!fence::is_signaled(&e8.scheduled) && last.jobs(j) == Some(0), "the eighth VM's job: scheduled {}, holds {:?}", fence::is_signaled(&e8.scheduled), last.jobs(j));
    // The first VM's job (VMID 7, the first grabbed, on comp_1.1.0) ends: the eighth runs.
    kassert!(vms[0].mem.write(2 * P, &0x1234_5678u32.to_le_bytes()), "the wait's value");
    kassert!(repoll(j, KERNEL_QUEUES[1].doorbell)?, "comp_1.1.0's doorbell");
    settle(j, 20, || fence::is_signaled(&ends[0].finished) && fence::is_signaled(&e8.finished))?;
    kassert!(status(&e8) == RAN && last.mem.read(P, &mut [0u8; 4]), "the eighth job: {}", status(&e8));
    let mut b = [0u8; 4];
    kassert!(last.mem.read(P, &mut b) && u32::from_le_bytes(b) == amdgpu_fmt::gfx12::RING_TEST_VALUE && last.jobs(j) == Some(0), "the eighth job's write {b:x?}");
    // The others end: what they wait for, written, their queues polled again.
    for (k, v) in vms.iter().enumerate().skip(1) {
        kassert!(v.mem.write(2 * P, &0x1234_5678u32.to_le_bytes()), "the wait's value of VM {k}");
    }
    for q in KERNEL_QUEUES {
        let _ = repoll(j, q.doorbell)?;
    }
    settle(j, 40, || ends.iter().all(|e| fence::is_signaled(&e.finished)))?;
    kassert!(ends.iter().all(|e| status(e) == RAN) && vms.iter().all(|v| v.jobs(j) == Some(0)), "the seven: {:?}", ends.iter().map(status).collect::<Vec<_>>());
    Ok(())
}

#[inline(never)]
pub(crate) fn hang_through_the_backend() -> ktest::TestResult {
    let j = joined(0xD1)?;
    let (dev, f) = file(&j.r)?;
    let res = hung(&j, &dev, &f);
    drop(f);
    device::unregister(&dev);
    res?;
    // The hung job keeps its VM and everything it reaches: nothing of the file's memory went back with the file.
    let rt = &j.r.gpu.io().rt;
    kassert!(rt.mem.heaps.bytes().user_used > 0 && j.r.gpu.vms_alive() == 1, "a lost card's held VM gave memory back: {:?}", rt.mem.heaps.bytes());
    let held = j.stop();
    kassert!(held.len() == 2, "{} jobs held for the card", held.len());
    // Held until the restart, as on the card.
    core::mem::forget(held);
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.hang", Safe, hang_through_the_backend);

#[inline(never)]
pub(crate) fn hung(j: &Joined, dev: &Arc<device::Device>, f: &OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let w = window(f, &m)?;
    let v = card_vm(f)?;
    let x = ctx(f, &m)?;
    let (a, b) = (Ctx::new(), Ctx::new());
    let ea = submit(j, &v, a.entity(AMDGPU_HW_IP_GFX, SchedPriority::Normal), alloc::vec![w.ib(0, &stuck_ib(0))?])?;
    j.half.round();
    j.half.round();
    let eb = submit(j, &v, b.entity(AMDGPU_HW_IP_COMPUTE, SchedPriority::Normal), alloc::vec![w.ib(1, &stuck_ib(1))?])?;
    j.half.round();
    j.model(|m| crate::gpucore::psp::Hw::delay_us(m, 1_999_000))?;
    j.half.round();
    kassert!(!j.r.bars.hang.is_lost() && j.r.gpu.rings_ready(AMDGPU_HW_IP_GFX) == 1, "called hung before 2 s");
    j.model(|m| crate::gpucore::psp::Hw::delay_us(m, 2_000))?;
    // The late job's IB is in place before (the CPU's write through the object's window flushes HDP: the test's
    // write, not the backend's or the job half's).
    let late_ib = w.ib(2, &write_ib(2)?)?;
    let (writes, bells, transfers) = j.model(|m| (m.writes.len(), m.cp.doorbells.len(), m.pmfw.thm.transfers))?;
    j.half.round();
    kassert!(j.r.bars.hang.is_lost(), "no hang after 2 s: {}", j.half.describe().join("\n"));
    kassert!(status(&ea) == -(ETIME as i32) && status(&eb) == -(ECANCELED as i32), "the jobs: {} {}", status(&ea), status(&eb));
    // The backend: no CS, no ring, no file, no register read, no question to the PMFW.
    let late = submit(j, &v, b.entity(AMDGPU_HW_IP_GFX, SchedPriority::Normal), alloc::vec![late_ib]);
    kassert!(late.as_ref().is_err_and(|e| e.contains(&format!("errno {ENODEV}"))), "a submission after the hang: {:?}", late.as_ref().err());
    let rings: Vec<u32> = [AMDGPU_HW_IP_GFX, AMDGPU_HW_IP_COMPUTE, AMDGPU_HW_IP_DMA].iter().map(|t| j.r.gpu.rings_ready(*t)).collect();
    kassert!(rings == [0, 0, 0], "rings ready on a lost card: {rings:?}");
    // The uAPI finds no ring before the backend (EINVAL); one that got past it would meet the backend's ENODEV.
    let lost = cs(f, &m, x, &[ib(AMDGPU_HW_IP_GFX, VA, 8)]);
    kassert!(lost.as_ref().is_err_and(|e| e.contains(&format!("errno {}", linux::errno::EINVAL))), "a CS of a lost card: {lost:?}");
    kassert!(open_device(dev.clone(), MinorKind::Render, false).err() == Some(ENODEV), "a lost card's node opened");
    let reg = drm::profile_9070xt::RADEON_9070XT.registers.iter().find(|r| r.offset != drm::profile_9070xt::GB_ADDR_CONFIG).ok_or("no listed register")?;
    kassert!(j.r.gpu.read_register(&Register { offset: reg.offset, indexed: false }, None, None).is_none(), "a lost card's register read");
    kassert!(j.r.gpu.sensor(Sensor::GfxSclk).is_none() && j.r.gpu.pm_sample().is_none(), "a lost card's sensor");
    for _ in 0..4 {
        j.half.round();
    }
    let after = j.model(|m| (m.writes.len(), m.cp.doorbells.len(), m.pmfw.thm.transfers))?;
    let new = j.model(|m| m.writes[writes.min(m.writes.len())..].to_vec())?;
    kassert!(after == (writes, bells, transfers), "writes, doorbells or metrics transfers after the verdict: {:?} -> {after:?}: {new:x?}", (writes, bells, transfers));
    kassert!(j.r.gpu.io().rt.vms.lock().seq_and_jobs(as_card(&v)?.pasid()).map(|x| x.1) == Some(2), "the held jobs' holds on the VM");
    Ok(())
}
