//! Wave 46 (GD): a program's GPU address space on the RX 9070 XT behind `drm::GpuVm` (Linux `amdgpu_vm`): one
//! `vmhub::CardVms` VM (wave 45's GFX 12 tables in the card's table heap, Linux's update line by line), its PASID, and
//! what its tables reach kept alive. The 780M's is `hw::vm::HwVm`; this one keeps memory the same way (`hw::vm::Piece`,
//! `touched`, `cut`) and defers an update behind its fences the same way.
//!
//! A mapping's memory decides its place (`vm12::backing_of`): pages inside BAR0 are VRAM at their offset (the
//! card's own objects and a dma-buf of a scanout window alike), and each run of them must lie inside one live GEM
//! object of the heap, one kernel object of it (the scanout windows) or the firmware's picture (`vram_owned`), so no
//! client reaches the card's tables, rings, firmware or another client's object; any other page is a system page
//! that must be one of the kernel's own data frames (`owned`, the page allocator's look) within the card's 44 bits;
//! a system page with no place the card reaches yet (TTM_PL_SYSTEM) is written invalid as Linux writes it. The
//! object's GEM flags give DCC (bit 58) and UNCACHED (MTYPE UC), `gmc_v12_0_get_vm_pte`; a userptr of read-only
//! memory maps without WRITEABLE (`Exporter::read_only`, `amdgpu_ttm_tt_pte_flags`).
//!
//! What the tables no longer reach (cut memory, unlinked tables) stays until no job that began before the change
//! runs (`job`, the job half's hold on the VM: Linux's page tables and memory wait on the root's fences); a job that
//! begins after it flushes its VMID first (BitsOS's rule: every job's frame flushes its VMID). A VM with no job
//! gives everything back at once. A table store the runtime's `Hw` refused leaves the card's tables and the VM's
//! view apart: the VM answers EIO from then on and is never changed again. So does every VM once the card hung
//! (`Hang`): no table store, no flush, no reclaim of tables reaches a lost card.

use super::cardgpu::{CardGpu, CardIo};
use super::vm12::{self, VmStop};
use super::vmhub::{Gone, HubStop};
use crate::hw::vm::{Piece, cut, touched};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use amdgpu_fmt::pte12::{BoFlags, Place};
use amdgpu_fmt::vm12::Backing;
use amdgpu_fmt::walk12::{Miss, Translation};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use drm::fence::{self, Fence, FenceCb, Registration};
use drm::gem::AMDGPU_GEM_CREATE_GFX12_DCC;
use drm::dma_buf::Exporter;
#[cfg(not(test))]
use drm::dma_buf::PagesExporter;
use drm::gpu::{BoPlace, GpuShared, GpuVm, PtOp, VmFault, VmUpdate};
#[cfg(not(test))]
use mm::dma_pages::DmaPages;
use drm::uapi::*;
use ksync::{Mutex, SpinLock};
use linux::errno::{EFAULT, EINVAL, EIO, ENOMEM, ENOSPC, ESRCH};
use rdna4_core::hub41::Kind;
use vfs::Errno;

use crate::bo::PAGE;
const PAGE_SHIFT: u32 = PAGE.trailing_zeros();

/// Whether a system page is one of the kernel's own data frames (a GTT object's, a program's, the page cache's):
/// the page allocator's look on the kernel; the host tests' objects live at made-up addresses from 4 GiB.
#[cfg(not(test))]
pub fn owned(phys: u64) -> bool {
    mm_core::is_data_frame(phys)
}
#[cfg(test)]
pub fn owned(phys: u64) -> bool {
    (1 << 32..1 << 40).contains(&phys)
}

/// A zeroed page of the kernel's for a VM's work area; the host tests' at made-up addresses from 960 GiB, inside
/// what `owned` takes there.
#[cfg(not(test))]
fn work_area_page() -> Result<Arc<dyn Exporter>, Errno> {
    let pages = DmaPages::alloc(1, Default::default()).map_err(|_| ENOMEM)?;
    Ok(Arc::new(PagesExporter { pages, name: "amdgpu-work-area" }))
}
#[cfg(test)]
fn work_area_page() -> Result<Arc<dyn Exporter>, Errno> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    Ok(Arc::new(TestPage(0xF0_0000_0000 + NEXT.fetch_add(1, Ordering::Relaxed) * PAGE)))
}

#[cfg(test)]
struct TestPage(u64);

#[cfg(test)]
impl Exporter for TestPage {
    fn name(&self) -> &'static str {
        "test-work-area"
    }
    fn size(&self) -> u64 {
        PAGE
    }
    fn aperture(&self) -> Option<mm::device::Aperture> {
        None
    }
    fn page_phys(&self, page: u64) -> Option<u64> {
        (page == 0).then_some(self.0)
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        out.fill(0);
        off + out.len() as u64 <= PAGE
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        off + data.len() as u64 <= PAGE
    }
}

/// One `update_after` that could not run at once.
struct Deferred {
    ops: Vec<PtOp>,
    dep: Option<Arc<Fence>>,
    done: Arc<Fence>,
    _reg: Option<Registration>,
}

#[derive(Default)]
struct State {
    /// Start page -> what the card can reach (keeps the memory).
    held: BTreeMap<u64, Piece>,
    /// Pieces a Clear cut off, with the VM's `tlb_seq` after that change.
    garbage: VecDeque<(u64, Piece)>,
    deferred: VecDeque<Deferred>,
    broken: bool,
}

pub struct CardGpuVm {
    me: Weak<CardGpuVm>,
    io: Arc<CardIo>,
    shared: Arc<GpuShared>,
    client: u64,
    pasid: u32,
    st: Mutex<State>,
    /// The `tlb_seq`s running jobs began at, with their counts.
    jobs: SpinLock<BTreeMap<u64, u32>>,
    pumping: AtomicBool,
    fence_ctx: u64,
    fence_seq: AtomicU64,
    live: Arc<AtomicU64>,
    /// This VM's own page at the gfx queue's work-area address (`CardRt::work_area`): the CP writes the area in the
    /// VMID of the job it runs (round 5, 11.12.2026), and below the 64 KiB no program maps it meets nothing else.
    work_area: Option<Arc<dyn Exporter>>,
}

/// A job's hold on its VM (the job half takes it when it hands the job to a ring, `CardVms::job_begin`): the VM and
/// what its tables reach stay until it drops, which says the job's fence signalled (thread context: it frees what
/// the job kept). `pd` is the page-table base the job's VMID must load, `seq` the tables' sequence it saw.
pub struct CardVmJob {
    vm: Arc<CardGpuVm>,
    pub pasid: u32,
    pub pd: u64,
    pub seq: u64,
}

impl Drop for CardVmJob {
    fn drop(&mut self) {
        let vm = &self.vm;
        if let Err(e) = vm.io.rt.vms.lock().job_done(vm.pasid) {
            klog::event!(Error, "gx", "rdna4.vm_job_done_failed", pasid = vm.pasid, why = alloc::format!("{e:?}").as_str());
        }
        {
            let mut j = vm.jobs.lock();
            if let Some(n) = j.get_mut(&self.seq) {
                *n -= 1;
                if *n == 0 {
                    j.remove(&self.seq);
                }
            }
        }
        let gone = vm.reclaim(&mut vm.st.lock());
        drop(gone);
    }
}

/// Runs the queue when a dependency signals (the VM may be gone by then).
struct Wake(Weak<CardGpuVm>);

impl FenceCb for Wake {
    fn call(&self) {
        if let Some(vm) = self.0.upgrade() {
            vm.pump();
        }
    }
}

fn hub_errno(e: &HubStop) -> Errno {
    match e {
        HubStop::NoPasid => ENOSPC,
        HubStop::Vm(VmStop::Vm(v)) => Errno::from(v.errno()),
        HubStop::Vm(VmStop::Mixed) => EINVAL,
        HubStop::Vm(VmStop::NotOwned(_)) => EFAULT,
        HubStop::Vm(VmStop::Store(_) | VmStop::Reg(_)) | HubStop::NoVm(_) | HubStop::NoJob(_) => EIO,
    }
}

/// Whether every VRAM run (offset, pages) lies inside one live GEM object of the user heap, one kernel object of the
/// card's heap (a scanout window: the flip's second buffer, DF's) or the firmware's picture. Linux maps as VRAM only
/// its own BOs (`get_user_pages` refuses device memory, a dma-buf of amdgpu is the BO itself); everything else of
/// BAR0 (the table heap's slabs, the chain's ranges, the secure processor's and the firmware's regions) is the card's.
fn vram_owned(m: &super::cardmem::CardMem, runs: &[(u64, u64)]) -> bool {
    use super::vram::Kept;
    use super::vramheap::Use;
    runs.iter().all(|&(off, n)| {
        let Some(r) = n.checked_mul(PAGE).and_then(|len| off.checked_add(len)).map(|end| off..end) else { return false };
        let window = {
            let h = m.heap.lock();
            h.objects().holding(&r).and_then(|k| h.object(k)).is_some_and(|x| x.use_ == Use::Kernel)
                || h.kept().iter().any(|(k, x)| *k == Kept::Picture && x.start <= r.start && r.end <= x.end)
        };
        window || m.heaps.user_holds(&r)
    })
}

/// The place a mapping's entries name, from where its memory lies and the uAPI's place of the object.
fn place_of(b: &Backing, place: Option<BoPlace>, uswc: bool) -> Result<Place, Errno> {
    Ok(match (b, place) {
        (Backing::Vram(_), _) => Place::Vram { bus_cached: false },
        (Backing::System(_), Some(BoPlace::Gtt)) => Place::Gtt { cached: !uswc },
        (Backing::System(_), Some(BoPlace::System) | None) => Place::Cpu,
        (Backing::System(_), Some(BoPlace::Vram)) | (Backing::Prt, _) => return Err(EINVAL),
    })
}

impl CardGpuVm {
    pub(super) fn new(gpu: &CardGpu, client: u64) -> Result<Arc<CardGpuVm>, Errno> {
        let io = gpu.io().clone();
        let work_area = match io.rt.work_area {
            Some(_) => Some(work_area_page()?),
            None => None,
        };
        let pasid = io.with_hw(|hw| io.rt.vms.lock().create(hw)).map_err(|e| {
            klog::event!(Warn, "gx", "rdna4.vm_create_failed", why = alloc::format!("{e:?}").as_str());
            hub_errno(&e)
        })?;
        gpu.vms.fetch_add(1, Ordering::AcqRel);
        klog::event!(Debug, "gx", "rdna4.vm_created", pasid = pasid, client = client);
        let vm = Arc::new_cyclic(|me| CardGpuVm {
            me: me.clone(),
            io,
            shared: gpu.shared.clone(),
            client,
            pasid,
            st: Mutex::named("amdgpu.rdna4.cardvm", State::default()),
            jobs: SpinLock::named("amdgpu.rdna4.cardvm_jobs", BTreeMap::new()),
            pumping: AtomicBool::new(false),
            fence_ctx: fence::context_alloc(1),
            fence_seq: AtomicU64::new(0),
            live: gpu.vms.clone(),
            work_area,
        });
        if let (Some(va), Some(mem)) = (vm.io.rt.work_area, vm.work_area.clone()) {
            let op = PtOp::Map { va, pages: 1, mem, first: 0, place: Some(BoPlace::Gtt), uswc: false, flags: AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_PAGE_WRITEABLE, bo_flags: 0 };
            if let Some(e) = vm.update(&[op]).error {
                klog::event!(Error, "gx", "rdna4.vm_work_area_failed", pasid = vm.pasid, errno = e; "a program's VM got no page at the gfx queue's work area: the VM is refused");
                return Err(e);
            }
        }
        Ok(vm)
    }

    pub fn pasid(&self) -> u32 {
        self.pasid
    }
    /// The file's client id (`GpuShared::reserved_vmid_owner` names the file whose jobs get the reserved VMID).
    pub fn client(&self) -> u64 {
        self.client
    }
    pub fn holds_reserved_vmid(&self) -> bool {
        self.shared.reserved_vmid_owner() == Some(self.client)
    }
    /// Whether any file of the card holds the reserved VMID (the managers keep it out of the round robin then).
    pub fn reserved_vmid_held(&self) -> bool {
        self.shared.reserved_vmid_owner().is_some()
    }

    /// The job half's hold on the VM for one job it hands to a ring (`CardVms::job_begin`).
    pub fn job(&self) -> Result<CardVmJob, Errno> {
        let vm = self.me.upgrade().ok_or(ESRCH)?;
        let g = self.st.lock();
        if g.broken {
            return Err(EIO);
        }
        let (pd, seq) = {
            let mut v = self.io.rt.vms.lock();
            let pd = v.pd_addr(self.pasid).ok_or(EIO)?;
            let (seq, _) = v.seq_and_jobs(self.pasid).ok_or(EIO)?;
            v.job_begin(self.pasid).map_err(|e| hub_errno(&e))?;
            (pd, seq)
        };
        *self.jobs.lock().entry(seq).or_insert(0) += 1;
        drop(g);
        Ok(CardVmJob { vm, pasid: self.pasid, pd, seq })
    }

    /// Frees what no running job can reach; the memory drops in the caller, outside the locks.
    fn reclaim(&self, g: &mut State) -> Vec<Piece> {
        let mut v = self.io.rt.vms.lock();
        let Some((now, _)) = v.seq_and_jobs(self.pasid) else { return Vec::new() };
        let safe = self.jobs.lock().keys().next().copied().unwrap_or(now);
        if !g.broken
            && !self.lost()
            && let Err(e) = self.io.with_hw(|hw| v.reclaim(hw, self.pasid, safe))
        {
            klog::event!(Error, "gx", "rdna4.vm_reclaim_failed", pasid = self.pasid, why = alloc::format!("{e:?}").as_str());
        }
        drop(v);
        let mut gone = Vec::new();
        while g.garbage.front().is_some_and(|(s, _)| *s <= safe) {
            if let Some((_, p)) = g.garbage.pop_front() {
                gone.push(p);
            }
        }
        gone
    }

    /// The entries of one Map: one snapshot of the memory's frames (a userptr object can change them at any time).
    fn map(&self, op: &PtOp) -> Result<Arc<dyn drm::dma_buf::Exporter>, Errno> {
        let PtOp::Map { va, pages, mem, first, place, uswc, flags, bo_flags } = op else { return Err(EINVAL) };
        // Asked of the object, not of its frames: a userptr's frames are the address space's pages.
        let readonly = mem.read_only();
        let mem = mem.frames().unwrap_or_else(|| mem.clone());
        let n = usize::try_from(*pages).map_err(|_| ENOMEM)?;
        let mut phys = Vec::new();
        phys.try_reserve_exact(n).map_err(|_| ENOMEM)?;
        for i in 0..*pages {
            phys.push(first.checked_add(i).and_then(|k| mem.page_phys(k)).ok_or(EFAULT)?);
        }
        let carve = self.io.rt.mem.heaps.carve;
        let backing = vm12::backing_of(&carve, &phys, &owned).map_err(|e| hub_errno(&HubStop::Vm(e)))?;
        drop(phys);
        if let Backing::Vram(runs) = &backing
            && !vram_owned(&self.io.rt.mem, runs)
        {
            klog::event!(Warn, "gx", "rdna4.vm_vram_refused", pasid = self.pasid, runs = runs.len(); "pages in BAR0 outside every GEM object and scanout window: not mapped");
            return Err(EFAULT);
        }
        let p = place_of(&backing, *place, *uswc)?;
        let bo = BoFlags { dcc: bo_flags & AMDGPU_GEM_CREATE_GFX12_DCC != 0, uncached: bo_flags & u64::from(AMDGPU_GEM_CREATE_UNCACHED) != 0, readonly, tmz: false };
        let len = pages.checked_mul(PAGE).ok_or(EINVAL)?;
        self.io.with_hw(|hw| self.io.rt.vms.lock().map(hw, self.pasid, *va, len, backing, p, bo, *flags)).map_err(|e| self.stop(&e))?;
        Ok(mem)
    }

    /// A refused change; a store or flush the card did not take breaks the VM.
    fn stop(&self, e: &HubStop) -> Errno {
        if matches!(e, HubStop::Vm(VmStop::Store(_) | VmStop::Reg(_))) {
            klog::event!(Error, "gx", "rdna4.vm_store_failed", pasid = self.pasid, why = alloc::format!("{e:?}").as_str(); "a page-table store or its flush did not reach the card: the VM answers EIO from now on");
        }
        hub_errno(e)
    }

    /// The card hung (Georg's rule): nothing more is written to it, its tables included.
    fn lost(&self) -> bool {
        self.io.bars.hang().is_lost()
    }

    fn apply(&self, g: &mut State, op: &PtOp) -> Result<(), Errno> {
        if g.broken {
            return Err(EIO);
        }
        // What the tables reach stays held as it is: a hung engine may still walk them.
        if self.lost() {
            g.broken = true;
            return Err(EIO);
        }
        let r = match op {
            PtOp::Clear { va, pages } => {
                let len = pages.checked_mul(PAGE).ok_or(EINVAL)?;
                let (s, e) = (va >> PAGE_SHIFT, (va >> PAGE_SHIFT) + pages);
                // The room first: once the tables changed the memory must find its way to the garbage.
                g.garbage.try_reserve(touched(&g.held, s, e)).map_err(|_| ENOMEM)?;
                let r = self.io.with_hw(|hw| self.io.rt.vms.lock().clear(hw, self.pasid, *va, len));
                let seq = self.io.rt.vms.lock().seq_and_jobs(self.pasid).map_or(0, |x| x.0);
                // A clear that stopped half-way has cut what it cleared: the memory waits for the flush either way.
                if !matches!(r, Err(HubStop::Vm(VmStop::Vm(_)))) {
                    cut(&mut g.held, s, e, &mut g.garbage, seq);
                }
                r.map(|_| ()).map_err(|e| self.stop(&e))
            }
            PtOp::Prt { va, pages, flags } => {
                let len = pages.checked_mul(PAGE).ok_or(EINVAL)?;
                let r = self.io.with_hw(|hw| self.io.rt.vms.lock().map(hw, self.pasid, *va, len, Backing::Prt, Place::Cpu, BoFlags::default(), *flags));
                r.map_err(|e| self.stop(&e)).map(|_| {
                    g.held.insert(va >> PAGE_SHIFT, Piece { pages: *pages, mem: None, first: 0 });
                })
            }
            PtOp::Map { va, pages, first, .. } => self.map(op).map(|mem| {
                g.held.insert(va >> PAGE_SHIFT, Piece { pages: *pages, mem: Some(mem), first: *first });
            }),
        };
        if r == Err(EIO) {
            g.broken = true;
        }
        r
    }

    fn apply_all(&self, g: &mut State, ops: &[PtOp]) -> VmUpdate {
        let mut done = 0;
        let mut error = None;
        for op in ops {
            if let Err(e) = self.apply(g, op) {
                let (va, pages) = op.range();
                klog::event!(Warn, "gx", "rdna4.vm_update_failed", pasid = self.pasid, va = klog::Hex(va), pages = pages, errno = e);
                error = Some(e);
                break;
            }
            done += 1;
        }
        VmUpdate { done, error, fence: None }
    }

    /// The queue's head while its dependency signalled, each update in one piece under the lock.
    fn drain(&self) {
        loop {
            let (d, error, gone) = {
                let mut g = self.st.lock();
                match g.deferred.front() {
                    Some(h) if h.dep.as_ref().is_none_or(fence::is_signaled) => {}
                    _ => return,
                }
                let Some(d) = g.deferred.pop_front() else { return };
                let r = self.apply_all(&mut g, &d.ops);
                let gone = self.reclaim(&mut g);
                (d, r.error, gone)
            };
            drop(gone);
            match error {
                Some(e) => {
                    klog::event!(Error, "gx", "rdna4.vm_deferred_failed", ops = d.ops.len(), errno = e; "a deferred page-table update failed: its fence ends with the error");
                    d.done.signal_error(e as i32);
                }
                None => {
                    d.done.signal();
                }
            }
        }
    }

    /// A dependency signalled: a fence callback runs in the signaller's thread, so a thread of its own writes the
    /// tables. Host tests have no threads; a failed spawn runs them here (late is worse than slow).
    fn pump(&self) {
        if self.pumping.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(me) = self.me.upgrade() else {
            self.pumping.store(false, Ordering::Release);
            return;
        };
        #[cfg(test)]
        me.pump_run();
        #[cfg(not(test))]
        if let Err(e) = sched::spawn("amdgpu-cardvm", sched::Class::Normal, move || me.pump_run()) {
            klog::event!(Warn, "gx", "rdna4.vm_pump_spawn_failed", why = alloc::format!("{e:?}").as_str());
            self.pump_run();
        }
    }

    fn pump_run(&self) {
        loop {
            self.drain();
            self.pumping.store(false, Ordering::Release);
            let ready = self.st.lock().deferred.front().is_some_and(|h| h.dep.as_ref().is_none_or(fence::is_signaled));
            if !ready || self.pumping.swap(true, Ordering::AcqRel) {
                return;
            }
        }
    }

    /// `va` (index space) as GFXHUB walks this VM's tables in VRAM, with the leaf's raw entry.
    pub fn walk(&self, va: u64) -> Option<(Result<Translation, Miss>, u64)> {
        self.io.with_hw(|hw| self.io.rt.vms.lock().walk(hw, self.pasid, va))
    }

    pub fn pd_addr(&self) -> Option<u64> {
        self.io.rt.vms.lock().pd_addr(self.pasid)
    }

    /// Tests: mappings held, garbage pieces, deferred updates, and whether the VM broke.
    pub fn counts(&self) -> (usize, usize, usize, bool) {
        let g = self.st.lock();
        (g.held.len(), g.garbage.len(), g.deferred.len(), g.broken)
    }
}

impl GpuVm for CardGpuVm {
    fn update(&self, ops: &[PtOp]) -> VmUpdate {
        self.update_after(ops, &[])
    }
    /// The answer comes when no other writer of this VM runs; the writes are CPU stores, so `fence` is None unless
    /// a dependency is pending (then the deferred queue and its fence, as the 780M's).
    fn update_after(&self, ops: &[PtOp], deps: &[Arc<Fence>]) -> VmUpdate {
        let pending: Vec<&Arc<Fence>> = deps.iter().filter(|f| !fence::is_signaled(f)).collect();
        if pending.is_empty() {
            let (r, gone) = {
                let mut g = self.st.lock();
                if g.deferred.is_empty() {
                    let r = self.apply_all(&mut g, ops);
                    let gone = self.reclaim(&mut g);
                    (Some(r), gone)
                } else {
                    (None, Vec::new())
                }
            };
            drop(gone);
            if let Some(r) = r {
                return r;
            }
        }
        let mut copy = Vec::new();
        if copy.try_reserve_exact(ops.len()).is_err() {
            return VmUpdate { done: 0, error: Some(ENOMEM), fence: None };
        }
        copy.extend(ops.iter().cloned());
        let dep = (!pending.is_empty()).then(|| fence::merge(&pending));
        let reg = dep.as_ref().and_then(|d| fence::add_callback(d, Arc::new(Wake(self.me.clone()))));
        let seq = self.fence_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let done = Fence::new(self.fence_ctx, seq, "amdgpu", "vm");
        {
            let mut g = self.st.lock();
            if g.deferred.try_reserve(1).is_err() {
                return VmUpdate { done: 0, error: Some(ENOMEM), fence: None };
            }
            g.deferred.push_back(Deferred { ops: copy, dep, done: done.clone(), _reg: reg });
        }
        klog::event!(Debug, "gx", "rdna4.vm_deferred", ops = ops.len(), deps = pending.len());
        if self.st.lock().deferred.front().is_some_and(|h| h.dep.as_ref().is_none_or(fence::is_signaled)) {
            self.pump();
        }
        VmUpdate { done: ops.len(), error: None, fence: Some(done) }
    }
    /// The VM's last fault as the IH reader noted it (`jobih::FaultHook`, by PASID): `vm->fault_info`. The status
    /// is GFX 12's L2 protection fault status as the reader read it (spec section 7, `vm-fault-status`).
    fn last_fault(&self) -> Option<VmFault> {
        let n = self.io.rt.faults.noted().into_iter().rev().find(|f| u32::from(f.pasid) == self.pasid)?;
        let vmhub = match n.hub {
            Kind::Gc => AMDGPU_VMHUB_TYPE_GFX,
            Kind::Mm => AMDGPU_VMHUB_TYPE_MM0,
        };
        Some(VmFault { addr: n.addr, status: n.status, vmhub })
    }
    fn as_any(&self) -> Option<&dyn core::any::Any> {
        Some(self)
    }
}

impl Drop for CardGpuVm {
    /// `amdgpu_vm_fini`: every job holds an `Arc` of the VM, so none runs any more. A deferred update's waiters
    /// hear ESRCH (an entity's killed jobs do, sched_entity.c:278); the tables and the PASID go back.
    fn drop(&mut self) {
        let g = self.st.get_mut();
        let deferred = core::mem::take(&mut g.deferred);
        let kept = (core::mem::take(&mut g.held), core::mem::take(&mut g.garbage));
        match self.io.rt.vms.lock().destroy(self.pasid) {
            Ok(Gone::Now) => drop(kept),
            Ok(Gone::AfterJobs(n)) => {
                // Jobs the card may still run without this VM's hold: their memory must outlive them, so it stays.
                klog::event!(Error, "gx", "rdna4.vm_gone_with_jobs", pasid = self.pasid, jobs = n; "a VM went while jobs not held through it ran: its memory is kept for the boot");
                core::mem::forget(kept);
            }
            Err(e) => klog::event!(Error, "gx", "rdna4.vm_destroy_failed", pasid = self.pasid, why = alloc::format!("{e:?}").as_str()),
        }
        for d in deferred {
            d.done.signal_error(ESRCH as i32);
        }
        self.live.fetch_sub(1, Ordering::AcqRel);
        klog::event!(Debug, "gx", "rdna4.vm_gone", pasid = self.pasid);
    }
}
