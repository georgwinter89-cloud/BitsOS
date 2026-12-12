//! Wave 46 (GD): the card's backend as a node on the fake card (`ktests_rdna4gd`'s rig): a CS through the job half's
//! seam (`CardJobs`: here a test double that holds each job's VM through `CardGpuVm::job` and ends its fences, the
//! seam IN joins with JB's job half), ENODEV without one and on a lost card; the dma-buf round trip and the import
//! of a foreign buffer whose pages lie in BAR0 (a scanout window) as VRAM or in RAM as GTT, and the system pages a
//! VM refuses; the node's registration with Linux's sysfs identity and its removal; the proof before the node.

use crate::ktests_hw::{BASE, KERNEL, KMem, gem, va};
use crate::ktests_rdna4gd::{M, P, Rig, file, rig};
use crate::rdna4::cardcheck;
use crate::rdna4::cardgpu::CardJobs;
use crate::rdna4::cardnode::{self, CardNode};
use crate::rdna4::cardvm::CardGpuVm;
use crate::rdna4::vramheap::Use;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use amdgpu_fmt::walk12::Miss;
use core::sync::atomic::{AtomicU32, Ordering};
use drm::device;
use drm::dma_buf::{DmaBuf, Exporter};
use mm::device::Aperture;
use drm::file::MinorKind;
use drm::gpu::{BoPlace, GpuDevice, GpuVm, PtOp};
use drm::job::Submission;
use drm::node::{OpenDrm, open_device};
use drm::uapi::*;
use drm::wire::Wire;
use ksync::SpinLock;
use ktest::kassert;
use linux::errno::{EFAULT, EINVAL, ENODEV};
use vfs::Errno;

const V: u64 = 1 << 34;
const RWX: u32 = AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_PAGE_WRITEABLE | AMDGPU_VM_PAGE_EXECUTABLE;

/// The job half's stand-in: each job's VM held as the job half holds it while the job runs, its fences ended.
struct Double {
    /// (PASID, page directory, IBs) of every job.
    seen: SpinLock<Vec<(u32, u64, usize)>>,
    kicks: AtomicU32,
}

impl Default for Double {
    fn default() -> Double {
        Double { seen: SpinLock::named("amdgpu.rdna4.gd.seen", Vec::new()), kicks: AtomicU32::new(0) }
    }
}

impl CardJobs for Double {
    fn submit(&self, sub: Submission) -> Result<(), Errno> {
        let Some(vm) = sub.vm.as_any().and_then(|a| a.downcast_ref::<CardGpuVm>()) else {
            sub.cancel(EINVAL);
            return Err(EINVAL);
        };
        for j in &sub.jobs {
            let hold = vm.job()?;
            self.seen.lock().push((hold.pasid, hold.pd, j.ibs.len()));
            j.scheduled.signal();
            j.finished.signal();
            drop(hold);
        }
        Ok(())
    }
    fn kick(&self) {
        self.kicks.fetch_add(1, Ordering::Relaxed);
    }
    fn describe(&self) -> Vec<String> {
        alloc::vec![alloc::format!("jobs: the test's double, {} seen", self.seen.lock().len())]
    }
}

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
    let id = m.0.lock()[..4].try_into().map(u32::from_le_bytes).map_err(|_| String::from("decode"))?;
    Ok(id)
}

/// One CS with one GFX IB of `dw` dwords at `ib`: the chunk pointer at 64, its header at 72, the IB chunk at 88.
fn cs(f: &OpenDrm, m: &KMem, ctx_id: u32, ib: u64, dw: u32) -> Result<i64, Errno> {
    put(m, 64, &(BASE + 72).to_le_bytes());
    let chunk = drm_amdgpu_cs_chunk_ib { _pad: 0, flags: 0, va_start: ib, ib_bytes: dw * 4, ip_type: AMDGPU_HW_IP_GFX, ip_instance: 0, ring: 0 };
    let cb = bytes(&chunk);
    put(m, 72, &bytes(&drm_amdgpu_cs_chunk { chunk_id: AMDGPU_CHUNK_ID_IB, length_dw: cb.len() as u32 / 4, chunk_data: BASE + 88 }));
    put(m, 88, &cb);
    let mut a = drm_amdgpu_cs::ZERO;
    let _ = drm_amdgpu_cs_in { ctx_id, bo_list_handle: 0, num_chunks: 1, flags: 0, chunks: BASE + 64 }.encode(&mut a.bytes);
    put(m, 0, &bytes(&a));
    f.ioctl_as(DRM_IOCTL_AMDGPU_CS, BASE, m, KERNEL)
}

/// A CS reaches the job half through `GpuDevice::submit`, with its VM as the backend's; ENODEV before one is
/// handed over and on a lost card, whose node then takes no file and has no ring ready.
#[inline(never)]
pub(crate) fn submit() -> ktest::TestResult {
    let r = rig(0x64)?;
    let (dev, f) = file(&r)?;
    let res = submit_checks(&r, &dev, &f);
    drop(f);
    device::unregister(&dev);
    res
}

fn submit_checks(r: &Rig, dev: &Arc<device::Device>, f: &OpenDrm) -> ktest::TestResult {
    let m = KMem::new();
    let h = gem(f, &m, 2 * P, AMDGPU_GEM_DOMAIN_GTT, 0)?;
    va(f, &m, h, AMDGPU_VA_OP_MAP, RWX, V, 0, 2 * P)?;
    let c = ctx(f, &m)?;
    kassert!(cs(f, &m, c, V, 8) == Err(ENODEV), "a CS with no job half");
    let d = Arc::new(Double::default());
    r.gpu.start_jobs(d.clone()).map_err(|e| format!("start_jobs: {e}"))?;
    kassert!(r.gpu.start_jobs(Arc::new(Double::default())).is_err(), "a second job half");
    cs(f, &m, c, V, 8).map_err(|e| format!("CS: errno {e}"))?;
    let v = f.drm_file().vm.backend_vm().ok_or("no VM")?;
    let vm = v.as_any().and_then(|a| a.downcast_ref::<CardGpuVm>()).ok_or("not the card's VM")?;
    let seen = d.seen.lock().clone();
    kassert!(seen == [(vm.pasid(), vm.pd_addr().ok_or("no directory")?, 1)] && d.kicks.load(Ordering::Relaxed) == 1, "{seen:?}, kicks {}", d.kicks.load(Ordering::Relaxed));
    kassert!(r.gpu.io().rt.vms.lock().seq_and_jobs(vm.pasid()).map(|x| x.1) == Some(0), "the job's hold on its VM stayed");
    // Georg's hang rule: no CS, no ring, no new file; nothing recovers it.
    kassert!(r.bars.hang.lost(0, "test"), "the hang flag");
    // No ring is ready: the uAPI refuses the CS before the backend (EINVAL, the context finds no ring); a CS
    // that got past it would meet the backend's ENODEV.
    let lost = cs(f, &m, c, V, 8);
    kassert!(lost == Err(EINVAL) && r.gpu.rings_ready(AMDGPU_HW_IP_GFX) == 0, "a lost card's CS: {lost:?}, rings {}", r.gpu.rings_ready(AMDGPU_HW_IP_GFX));
    let sub = r.gpu.submit(Submission { jobs: Vec::new(), vm: f.drm_file().vm.backend_vm().ok_or("no VM")?, deps: Vec::new(), user_fence: None, bos: Vec::new(), generation: 0 });
    kassert!(sub == Err(ENODEV), "the backend took a submission of a lost card: {sub:?}");
    let refused = open_device(dev.clone(), MinorKind::Render, false).err();
    kassert!(refused == Some(ENODEV), "a lost card's node opened: {refused:?}");
    kassert!(d.seen.lock().len() == 1 && r.gpu.reset_counter() == 0, "after the hang");
    drop(v);
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.submit", Safe, submit);

/// A buffer of another exporter, at the pages given (a scanout window in BAR0, frames in RAM).
struct Foreign {
    pages: Vec<u64>,
    /// What keeps the pages.
    _keep: Option<Arc<dyn Exporter>>,
}

impl Exporter for Foreign {
    fn name(&self) -> &'static str {
        "gd-foreign"
    }
    fn size(&self) -> u64 {
        self.pages.len() as u64 * P
    }
    fn aperture(&self) -> Option<Aperture> {
        None
    }
    fn page_phys(&self, page: u64) -> Option<u64> {
        self.pages.get(usize::try_from(page).ok()?).copied()
    }
    fn read(&self, _off: u64, _out: &mut [u8]) -> bool {
        false
    }
    fn write(&self, _off: u64, _data: &[u8]) -> bool {
        false
    }
}

fn prime(f: &OpenDrm, m: &KMem, fds: &Arc<vfs::fd::FdTable>, cmd: u32, h: drm_prime_handle) -> Result<drm_prime_handle, String> {
    m.put(&h);
    f.ioctl_with(cmd, BASE, m, KERNEL, Some(fds.clone())).map_err(|e| format!("PRIME {cmd:#x}: errno {e}"))?;
    m.take::<drm_prime_handle>().ok_or_else(|| String::from("decode"))
}

/// The dma-bufs: a VRAM object's round trip on the same device, a foreign buffer in BAR0 mapped as VRAM, one in
/// RAM as GTT, and the system pages a VM refuses.
#[inline(never)]
pub(crate) fn dma_bufs() -> ktest::TestResult {
    let r = rig(0x65)?;
    let (dev, a) = file(&r)?;
    let b = open_device(dev.clone(), MinorKind::Render, false).map_err(|e| format!("open: errno {e}"))?;
    let fds = Arc::new(vfs::fd::FdTable::new());
    let res = dma_checks(&r, &a, &b, &fds);
    fds.close_all();
    drop((a, b));
    device::unregister(&dev);
    res?;
    refused_pages(&r)
}

fn walks_to(r: &Rig, f: &OpenDrm, at: u64, phys: u64, system: bool) -> ktest::TestResult {
    let v = f.drm_file().vm.backend_vm().ok_or("no VM")?;
    let vm = v.as_any().and_then(|x| x.downcast_ref::<CardGpuVm>()).ok_or("not the card's VM")?;
    let (t, _) = vm.walk(at).ok_or("the VM is gone")?;
    let t = t.map_err(|e| format!("{at:#x}: {e:?}"))?;
    let base = r.gpu.io().rt.mem.heaps.carve.phys_base();
    let want = if system { phys } else { phys - base };
    kassert!(t.addr == want && t.system == system, "{at:#x}: {t:?}, want {want:#x} system {system}");
    Ok(())
}

fn dma_checks(r: &Rig, a: &OpenDrm, b: &OpenDrm, fds: &Arc<vfs::fd::FdTable>) -> ktest::TestResult {
    let m = KMem::new();
    let h = gem(a, &m, 4 * P, AMDGPU_GEM_DOMAIN_VRAM, 0)?;
    let out = prime(a, &m, fds, DRM_IOCTL_PRIME_HANDLE_TO_FD, drm_prime_handle { handle: h, flags: DRM_CLOEXEC | DRM_RDWR, fd: -1 })?;
    let back = prime(b, &m, fds, DRM_IOCTL_PRIME_FD_TO_HANDLE, drm_prime_handle { handle: 0, flags: 0, fd: out.fd })?;
    let (ba, bb) = (a.drm_file().bo(h).ok_or("no object")?, b.drm_file().bo(back.handle).ok_or("no import")?);
    kassert!(Arc::ptr_eq(&ba, &bb), "the same device's import is the object itself");
    va(b, &m, back.handle, AMDGPU_VA_OP_MAP, RWX, V, 0, 4 * P)?;
    walks_to(r, b, V, ba.memory().page_phys(0).ok_or("no frame")?, false)?;
    // A scanout window (a kernel object of the heap in BAR0, as the flip's second buffer) exported by another
    // driver: VRAM at its offset, though the uAPI imports it as GTT.
    let (_, win) = r.gpu.io().rt.mem.heap.lock().create("gd window", 8 * P, P, Use::Kernel).map_err(|e| format!("{e:?}"))?;
    let base = r.gpu.io().rt.mem.heaps.carve.phys_base();
    let window: Arc<dyn Exporter> = Arc::new(Foreign { pages: (0..8).map(|k| base + win.start + k * P).collect(), _keep: None });
    let ram = r.gpu.bo_memory(BoPlace::Gtt, 8, 1, false, &mm::dma_pages::PinOwner::new(50)).map_err(|e| format!("GTT: errno {e}"))?;
    let sys: Arc<dyn Exporter> = Arc::new(Foreign { pages: (0..8).map(|k| ram.page_phys(k).unwrap_or(0)).collect(), _keep: Some(ram) });
    for (i, (what, e, system)) in [("window", window, false), ("RAM", sys, true)].into_iter().enumerate() {
        let buf = DmaBuf::export(e.clone(), None).map_err(|x| format!("{what}: export errno {x}"))?;
        let fd = buf.install(Some(fds), true).map_err(|x| format!("{what}: install errno {x}"))?;
        let got = prime(a, &m, fds, DRM_IOCTL_PRIME_FD_TO_HANDLE, drm_prime_handle { handle: 0, flags: 0, fd })?;
        kassert!(a.drm_file().bo(got.handle).is_some_and(|o| o.place() == Some(BoPlace::Gtt)), "{what}: imported as GTT");
        let at = V + (4 + 4 * i as u64) * M;
        va(a, &m, got.handle, AMDGPU_VA_OP_MAP, RWX, at, 0, 8 * P)?;
        walks_to(r, a, at + 5 * P, e.page_phys(5).ok_or("no page")?, system)?;
    }
    Ok(())
}

/// System pages that are not the kernel's own data frames, or past the card's 44 bits, never reach a table.
fn refused_pages(r: &Rig) -> ktest::TestResult {
    let vm = r.gpu.new_vm(9).map_err(|e| format!("VM: errno {e}"))?;
    for (what, page) in [("a frame nobody handed out", 0x1000), ("past the card's 44 bits", 1 << 44)] {
        let mem: Arc<dyn Exporter> = Arc::new(Foreign { pages: alloc::vec![page], _keep: None });
        let u = vm.update(&[PtOp::Map { va: V, pages: 1, mem, first: 0, place: Some(BoPlace::Gtt), uswc: false, flags: RWX, bo_flags: 0 }]);
        kassert!(u.error == Some(EFAULT) && matches!(vm.walk(V), Some((Err(Miss::InvalidPde(_) | Miss::InvalidPte(_)), _))), "{what}: {:?}", u.error);
    }
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.dma_buf", Safe, dma_bufs);

/// The node: registered at its wished minor with Linux's identity, files counted, a second registration and a stop
/// with a file open refused, removed with nothing left of its VMs.
#[inline(never)]
pub(crate) fn node() -> ktest::TestResult {
    let r = rig(0x66)?;
    let slot = CardNode::default();
    let minor = slot.register(r.gpu.clone(), Some(7))?;
    let res = node_checks(&r, &slot, minor);
    let down = slot.stop();
    res?;
    kassert!(matches!(down, Ok(Some(_))) && slot.minor().is_none() && device::by_render_minor(minor).is_none(), "the node stayed: {down:?}");
    kassert!(r.gpu.vms_alive() == 0 && r.gpu.io().rt.vms.lock().is_empty() && r.gpu.io().rt.mem.heaps.bytes().table_used == 0, "a VM stayed");
    let a = cardnode::of(r.c.key)?;
    kassert!(core::ptr::eq(a, cardnode::of(r.c.key)?) && a.gpu().is_none(), "the card's slot");
    Ok(())
}

fn node_checks(r: &Rig, slot: &CardNode, minor: u32) -> ktest::TestResult {
    kassert!(minor == 128 + 7 && slot.minor() == Some(minor), "renderD{minor}");
    kassert!(slot.register(r.gpu.clone(), None).is_err(), "a second node");
    let dev = device::by_render_minor(minor).ok_or("no device")?;
    let p = dev.driver().pci();
    kassert!((p.vendor, p.device, p.revision, p.subsystem_vendor, p.subsystem_device, p.class, p.driver) == (0x1002, 0x7550, 0xc0, 0x148c, 0x2435, 0x03_0000, "amdgpu"), "{p:?}");
    kassert!(p.slot_name() == format!("{:04x}:{:02x}:{:02x}.0", r.c.fake.facts.key.segment, r.c.fake.facts.key.bus, r.c.fake.facts.key.dev), "{}", p.slot_name());
    let files = drm::sysfs::entries_of(core::slice::from_ref(&dev));
    let text = |name: &str| files.iter().find(|e| e.path.ends_with(name)).and_then(|e| match &e.kind {
        vfs::synth::FlatKind::Text(t) => Some(t.clone()),
        _ => None,
    });
    kassert!(text("/vendor").as_deref() == Some("0x1002\n") && text("/device").as_deref() == Some("0x7550\n") && text("/revision").as_deref() == Some("0xc0\n"), "sysfs: {:?} {:?}", text("/vendor"), text("/device"));
    let f = open_device(dev.clone(), MinorKind::Render, false).map_err(|e| format!("open: errno {e}"))?;
    let m = KMem::new();
    let h = gem(&f, &m, 4 * P, AMDGPU_GEM_DOMAIN_VRAM, 0)?;
    va(&f, &m, h, AMDGPU_VA_OP_MAP, RWX, V, 0, 4 * P)?;
    kassert!(r.gpu.open_files() == 1 && r.gpu.vms_alive() == 1, "files {}, VMs {}", r.gpu.open_files(), r.gpu.vms_alive());
    kassert!(slot.stop().is_err() && slot.minor() == Some(minor), "a stop under an open file");
    drop(f);
    kassert!(r.gpu.open_files() == 0, "files after the close");
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.node", Safe, node);

/// The proof before the node, on the fake card: it passes and leaves the heap, GTT and the VMs as they were, and the
/// next VM's PASID is the next of the cyclic allocator (the proof's own was freed).
#[inline(never)]
pub(crate) fn proof() -> ktest::TestResult {
    let r = rig(0x67)?;
    let lines = cardcheck::run(&r.gpu)?;
    kassert!(lines.len() >= 7 && lines.iter().all(|l| l.starts_with("backend check: ")), "{lines:?}");
    let vm = r.gpu.new_vm(1).map_err(|e| format!("VM: errno {e}"))?;
    let first = r.gpu.new_vm(2).map_err(|e| format!("VM: errno {e}"))?;
    kassert!(first.pasid() == vm.pasid() + 1 && vm.pasid() >= 2, "PASIDs {} and {}", vm.pasid(), first.pasid());
    Ok(())
}
ktest::ktest!("gx.rdna4.gd.proof", Safe, proof);
