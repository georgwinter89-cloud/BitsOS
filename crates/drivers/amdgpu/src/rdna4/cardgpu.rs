//! Wave 46 (GD): the RX 9070 XT behind `drm::GpuDevice` (the 780M's is `hw::HardwareGpu`): the card's render node
//! once the chain passed and its runtime was made (`cardrt`). The uAPI is the drm crate's; what is the card's: GEM
//! memory from the card's heap and GTT (`cardbo`), INFO's memory numbers (`cardmem`), its GFX 12 client VMs
//! (`cardvm` over `vmhub::CardVms`), what the chain learned (`cardinfo`), the PMFW's metrics table (`CardPm`), a
//! read-only look at the display the firmware lit (`kms_topology`). The rings are the job half's (wave 46, JB:
//! `CardJobs`, joined by IN): until one is handed over (`start_jobs`) a CS answers ENODEV, as a device without rings.
//! Georg's hang rule (DECISIONS 20.11.): once the card is lost (`Hang`), no file opens and no ring is ready; nothing
//! recovers it.
//!
//! Every CPU store the backend makes lands in an object it holds: table entries through `runhw::RunHw` (only inside
//! the heap's live objects), the clear of a new VRAM object through the heap's own window (`hw::bo::VramBo`).
//! Registers: the HDP flush (RunHw), the allowed reads of INFO and the TSC pair (`cardinfo::read_register`,
//! `hw::clock_counter`), the display's look (reads). No other register is reached, and nothing is written but the
//! flush. A lost card is neither read nor asked: GB_ADDR_CONFIG answers what the boot read, the clock counter the
//! kernel's clock, every other register EINVAL and the table's sensors nothing.
//!
//! Not reached by the boot yet: wave 47 (BW) builds it after `cardrt::make` and registers the node
//! (`cardnode::start`; plan/CONTRACTS.md 7a).

use super::cardbo::{self, Want};
use super::cardinfo::{self, CardFacts};
use super::cardrt::CardRt;
use super::cardvm::CardGpuVm;
use super::gart12::FlushRegs;
use super::hang::Hang;
use super::runhw::{RegIo, RunHw};
use super::vramio::Vram;
use crate::gpucore::disc::Discovery;
use crate::gpucore::psp::Hw;
use crate::kms::Topology;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use drm::device::{Driver, DriverInfo, PciIdentity};
use drm::dispatch::Desc;
use drm::dma_buf::Exporter;
use drm::fake::{AMDGPU_INFO, AMDGPU_TABLE};
use drm::file::DrmFile;
use drm::gpu::{BoPlace, ChipProfile, Firmware, GpuDevice, GpuShared, GpuVm, MemoryState, Register, Sensor};
use drm::job::Submission;
use drm::profile_9070xt::RADEON_9070XT;
use drm::uapi::*;
use ksync::SpinLock;
use linux::errno::{EINVAL, ENODEV, ENOMEM};
use mm::dma_pages::PinOwner;
use rdna4_core::metrics14::Metrics;
use vfs::Errno;

/// The card's kept mappings as the backend reaches them (the owner's on the card, a model in tests).
pub trait Bars: Send + Sync {
    /// All of VRAM through BAR0, by offset.
    fn vram(&self) -> &dyn Vram;
    /// BAR5 by byte.
    fn regs(&self) -> &dyn RegIo;
    /// The card's hang flag (`owner::Owner::hang`).
    fn hang(&self) -> &Hang;
}

/// One read of the PMFW's metrics table (the thermal taker's gated TransferTableSmu2Dram, `liveih::metrics`), and
/// since wave 50 GFXOFF held off around a register read (`livepm::hold_for`).
pub trait CardPm: Send + Sync {
    fn metrics(&self) -> Result<Metrics, String>;
    /// `f` with the graphics block awake (Linux's `amdgpu_gfx_off_ctrl(adev, false)` around INFO's READ_MMR_REG,
    /// amdgpu_kms.c:911-923); Err when GFXOFF could not be taken back, and then `f` does not run.
    fn awake(&self, f: &mut dyn FnMut()) -> Result<(), String>;
}

/// The job half (JB): the rings behind `GpuDevice::submit`. It finds a job's VM by `GpuVm::as_any` as a
/// `cardvm::CardGpuVm` (its PASID, page directory and `job`), frames each job with `jobframe::schedule` and the
/// VMID managers of `CardVms`, and decides how a client's IBs are checked (spec section 6, "What wave 46 takes").
pub trait CardJobs: Send + Sync {
    /// `GpuDevice::submit`'s contract (`drm::job::Submission`); on Err the fences are ended already.
    fn submit(&self, sub: Submission) -> Result<(), Errno>;
    fn kick(&self);
    /// Lines for the round's view (wave 47, RD): each ring, what went wrong, the counts.
    fn describe(&self) -> Vec<String>;
}

/// What `CardGpu::new` takes.
pub struct Inputs {
    pub rt: Arc<CardRt>,
    pub bars: Arc<dyn Bars>,
    pub pm: Arc<dyn CardPm>,
    pub facts: CardFacts,
    /// VRAM's MC base and the HDP flush's registers (`gmc`'s layout, `Session::flush_regs`).
    pub mc_base: u64,
    pub flush: FlushRegs,
    pub pci: PciIdentity,
    /// The display's look: the discovery table, VRAM's size, the firmware picture (VRAM offset, bytes).
    pub disc: Discovery,
    pub vram_bytes: u64,
    pub gop: Option<(u64, u64)>,
}

/// The card as the backend and its VMs reach it.
pub struct CardIo {
    pub rt: Arc<CardRt>,
    pub bars: Arc<dyn Bars>,
    pub mc_base: u64,
    pub flush: FlushRegs,
}

impl CardIo {
    /// The runtime's `Hw` over the card's mappings for one change (`runhw`'s rule: VRAM writes only inside the
    /// heap's live objects, the HDP flush the one register).
    pub fn with_hw<R>(&self, f: impl FnOnce(&mut dyn Hw) -> R) -> R {
        let mut hw = RunHw::new(self.bars.vram(), self.bars.regs(), self.mc_base, &self.flush, &self.rt.mem.heap);
        let r = f(&mut hw);
        if hw.refused + hw.refused_mem > 0 {
            klog::event!(Error, "gx", "rdna4.backend.refused", registers = hw.refused, memory = hw.refused_mem; "the backend asked the card for something outside the runtime's rule: refused");
        }
        r
    }
}

pub struct CardGpu {
    info: DriverInfo,
    pci: PciIdentity,
    facts: CardFacts,
    pub(super) shared: Arc<GpuShared>,
    pub(super) io: Arc<CardIo>,
    pm: Arc<dyn CardPm>,
    look: Box<(Discovery, u64, Option<(u64, u64)>)>,
    open: AtomicUsize,
    pub(super) vms: Arc<AtomicU64>,
    pstate: AtomicU32,
    jobs: SpinLock<Option<Arc<dyn CardJobs>>>,
    /// The last metrics read and when (ns): `smu_cmn_get_metrics_table`'s cache.
    cached: SpinLock<Option<(u64, Metrics)>>,
}

/// How long a metrics read serves the next ones (`smu_cmn_get_metrics_table`, smu_cmn.c:1205-1218: 1 ms).
pub const METRICS_CACHE_NS: u64 = 1_000_000;

/// The cached read while it is younger than `METRICS_CACHE_NS` at `now` (ns), else a new one through `read`, kept
/// when it came through.
pub fn cached_metrics(cache: &SpinLock<Option<(u64, Metrics)>>, now: Option<u64>, read: impl FnOnce() -> Result<Metrics, String>) -> Result<Metrics, String> {
    let last = *cache.lock();
    if let (Some(now), Some((at, m))) = (now, last)
        && now.wrapping_sub(at) < METRICS_CACHE_NS
    {
        return Ok(m);
    }
    let m = read()?;
    if let Some(now) = now {
        *cache.lock() = Some((now, m));
    }
    Ok(m)
}

/// BAR5 as INFO's register reads take it.
struct Bar5Reads<'a>(&'a dyn RegIo);

impl crate::hw::RegIo for Bar5Reads<'_> {
    fn read(&self, byte: u32) -> Option<u32> {
        self.0.read32(byte)
    }
}

impl CardGpu {
    pub fn new(i: Inputs) -> Arc<CardGpu> {
        klog::event!(Info, "gx", "rdna4.backend", line = i.facts.chip.describe().as_str());
        Arc::new(CardGpu {
            info: AMDGPU_INFO,
            pci: i.pci,
            facts: i.facts,
            shared: Arc::new(GpuShared::new()),
            io: Arc::new(CardIo { rt: i.rt, bars: i.bars, mc_base: i.mc_base, flush: i.flush }),
            pm: i.pm,
            look: Box::new((i.disc, i.vram_bytes, i.gop)),
            open: AtomicUsize::new(0),
            vms: Arc::new(AtomicU64::new(0)),
            pstate: AtomicU32::new(AMDGPU_CTX_STABLE_PSTATE_NONE),
            jobs: SpinLock::named("amdgpu.rdna4.jobs_slot", None),
            cached: SpinLock::named("amdgpu.rdna4.metrics_cache", None),
        })
    }

    pub fn facts(&self) -> &CardFacts {
        &self.facts
    }
    pub fn io(&self) -> &Arc<CardIo> {
        &self.io
    }
    pub fn open_files(&self) -> usize {
        self.open.load(Ordering::Acquire)
    }
    pub fn vms_alive(&self) -> u64 {
        self.vms.load(Ordering::Acquire)
    }

    /// The job half, once (JB's; joined by IN). A second answers an error: one job half per card.
    pub fn start_jobs(&self, jobs: Arc<dyn CardJobs>) -> Result<(), String> {
        let mut slot = self.jobs.lock();
        if slot.is_some() {
            return Err(String::from("the card's job half runs already"));
        }
        *slot = Some(jobs);
        Ok(())
    }

    /// The job half out of the backend (the node's removal); what its rings still run is the job half's.
    pub fn stop_jobs(&self) -> Option<Arc<dyn CardJobs>> {
        self.jobs.lock().take()
    }

    /// The job half, if it runs: the backend's own submit, and the copy-engine check (`copycheck`), whose job is
    /// the kernel's and passes by `submit`'s refusal of a program's copy job.
    pub(super) fn jobs(&self) -> Option<Arc<dyn CardJobs>> {
        self.jobs.lock().clone()
    }

    /// A client VM as its concrete type (the job half's and the tests').
    pub fn new_vm(&self, client: u64) -> Result<Arc<CardGpuVm>, Errno> {
        CardGpuVm::new(self, client)
    }

    /// The display as the firmware lit it, read now through BAR5 (`livedcn::look_on`, `dcnkms::view`): the node's
    /// KMS resources for a later KMS view. The node is a render node; the full display is wave 48's.
    pub fn kms_topology(&self) -> Option<Topology> {
        let (disc, vram_bytes, gop) = &*self.look;
        let (lit, _) = super::livedcn::look_on(&mut super::livedcn::LookHw(self.io.bars.regs()), disc, *vram_bytes, *gop);
        lit.map(|l| super::dcnkms::view(&l))
    }

    fn lost(&self) -> bool {
        self.io.bars.hang().is_lost()
    }

    /// The metrics table for the sensors and the sampler, logged when it does not come; nothing goes to a lost
    /// card's SMU (Georg's hang rule: the card is given up, so nothing asks it any more).
    fn metrics(&self) -> Option<Metrics> {
        if self.lost() {
            return None;
        }
        let r = cached_metrics(&self.cached, drm::fence::now(), || self.pm.metrics());
        r.inspect_err(|e| klog::event!(Debug, "gx", "rdna4.sensor_failed", why = e.as_str())).ok()
    }
}

impl Driver for CardGpu {
    fn info(&self) -> &DriverInfo {
        &self.info
    }
    fn pci(&self) -> &PciIdentity {
        &self.pci
    }
    fn ioctls(&self) -> &'static [Option<Desc>] {
        &AMDGPU_TABLE
    }
    fn gpu(&self) -> Option<&dyn GpuDevice> {
        Some(self)
    }
    /// A lost card takes no new file (drm_open of an unplugged device): the desktop then goes on without the GPU.
    fn open(&self, _file: &DrmFile) -> Result<(), Errno> {
        if self.lost() {
            klog::event!(Debug, "gx", "rdna4.open_refused"; "the card is lost");
            return Err(ENODEV);
        }
        self.open.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
    fn postclose(&self, _file: &DrmFile) {
        self.open.fetch_sub(1, Ordering::AcqRel);
    }
    fn fdinfo(&self, file: &DrmFile, out: &mut String) {
        drm::vm_ioctl::fdinfo(file, out);
    }
}

impl GpuDevice for CardGpu {
    fn profile(&self) -> &ChipProfile {
        &RADEON_9070XT
    }
    fn shared(&self) -> &GpuShared {
        &self.shared
    }
    fn dev_info(&self) -> drm_amdgpu_info_device {
        self.facts.chip.dev_info
    }
    fn firmware(&self, fw_type: u32, index: u32) -> Option<Firmware> {
        self.facts.chip.firmware.iter().find(|f| f.fw_type == fw_type && f.index == index).copied()
    }
    fn rings_ready(&self, ty: u32) -> u32 {
        if self.lost() {
            return 0;
        }
        self.facts.chip.rings.get(ty as usize).copied().unwrap_or(0)
    }
    fn memory(&self) -> MemoryState {
        self.io.rt.mem.memory()
    }
    /// A hung card's registers are not read (a read of a hung card can stall the CPU on the bus): GB_ADDR_CONFIG
    /// still answers its cached value, every other one EINVAL.
    fn read_register(&self, reg: &Register, _se: Option<u32>, _sh: Option<u32>) -> Option<u32> {
        if reg.indexed {
            return None;
        }
        let mut v = None;
        let held = self.pm.awake(&mut || v = cardinfo::read_register(&Bar5Reads(self.io.bars.regs()), &self.facts, reg.offset, self.lost()));
        if let Err(e) = held {
            klog::event!(Warn, "gx", "rdna4.read_register", offset = klog::Hex(u64::from(reg.offset)), why = e.as_str(); "INFO's register read answers EINVAL");
        }
        v
    }
    /// SMUIO's TSC pair, the kernel's clock at the same rate when it does not answer or the card is lost.
    fn gpu_clock_counter(&self) -> u64 {
        let tsc = self.facts.tsc.filter(|_| !self.lost());
        crate::hw::clock_counter(&Bar5Reads(self.io.bars.regs()), tsc, self.facts.chip.dev_info.gpu_counter_freq)
    }
    /// `adev->pm.dpm_enabled`: the backend exists only after the power controller's start passed (`cardinfo::facts`).
    fn dpm_enabled(&self) -> bool {
        true
    }
    /// One metrics transfer per millisecond at most, as `smu_cmn_get_metrics_table` with its cache; the pstates
    /// need none.
    fn sensor(&self, s: Sensor) -> Option<u32> {
        let m = if cardinfo::needs_table(s) { Some(self.metrics()?) } else { None };
        cardinfo::sensor(s, m.as_ref(), &self.facts.pstates)
    }
    /// One read for every sysfs and hwmon value.
    fn pm_sample(&self) -> Option<drm::pm::PmSample> {
        let m = self.metrics()?;
        Some(drm::pm::from_sensors(|s| cardinfo::sensor(s, Some(&m), &self.facts.pstates)))
    }
    /// Nothing recovers the card (Georg's hang rule): no reset ever counts.
    fn reset_counter(&self) -> u32 {
        0
    }
    fn vram_lost_counter(&self) -> u32 {
        0
    }
    fn stable_pstate(&self) -> u32 {
        self.pstate.load(Ordering::Acquire)
    }
    /// Linux's AUTO only, as the 780M: a forced level is noted, nothing goes to the card (no SMU message beyond the
    /// metrics transfer is sent at run time).
    fn force_stable_pstate(&self, pstate: u32) -> Result<(), Errno> {
        klog::event!(Debug, "gx", "rdna4.pstate_noted", pstate = pstate);
        self.pstate.store(pstate, Ordering::Release);
        Ok(())
    }
    fn bo_memory(&self, place: BoPlace, pages: u64, align_pages: u32, wc: bool, owner: &Arc<PinOwner>) -> Result<Arc<dyn Exporter>, Errno> {
        let flags = if wc { u64::from(AMDGPU_GEM_CREATE_CPU_GTT_USWC) } else { 0 };
        self.bo_memory_flags(place, pages, align_pages, wc, flags, owner)
    }
    /// `cardbo::create` with the object's flags: GFX12_DCC's alignment, CPU_GTT_USWC's write-combined GTT pages.
    fn bo_memory_flags(&self, place: BoPlace, pages: u64, align_pages: u32, wc: bool, flags: u64, owner: &Arc<PinOwner>) -> Result<Arc<dyn Exporter>, Errno> {
        if pages == 0 {
            return Err(ENOMEM);
        }
        let usw = u64::from(AMDGPU_GEM_CREATE_CPU_GTT_USWC);
        let flags = if wc { flags | usw } else { flags & !usw };
        cardbo::create(&self.io.rt.mem, &Want { place, pages, align_pages, flags }, owner)
    }
    /// GFX 12: only UNCACHED objects map uncached (gmc_v12_0.c:545-546); COHERENT ones keep the VA's type.
    fn uc_bo_flags(&self) -> u64 {
        u64::from(AMDGPU_GEM_CREATE_UNCACHED)
    }
    fn vm_create(&self, client: u64) -> Result<Arc<dyn GpuVm>, Errno> {
        Ok(self.new_vm(client)?)
    }
    /// A program's DMA job is refused while Georg has not answered `job-sdma-priv-hang`
    /// (`cardinfo::PROGRAM_COPY_JOBS`): the uAPI already finds no DMA ring, this holds if anything got past it.
    fn submit(&self, sub: Submission) -> Result<(), Errno> {
        if !cardinfo::PROGRAM_COPY_JOBS && sub.jobs.iter().any(|j| j.entity.ip_type == AMDGPU_HW_IP_DMA) {
            klog::event!(Debug, "gx", "rdna4.copy_job_refused", jobs = sub.jobs.len(); "programs' copy jobs wait for Georg's answer (job-sdma-priv-hang)");
            sub.cancel(EINVAL);
            return Err(EINVAL);
        }
        match self.jobs() {
            Some(j) if !self.lost() => j.submit(sub),
            _ => {
                sub.cancel(ENODEV);
                Err(ENODEV)
            }
        }
    }
    fn kick(&self) {
        if let Some(j) = self.jobs() {
            j.kick();
        }
    }
}
