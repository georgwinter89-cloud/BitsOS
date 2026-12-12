//! Wave 46, item JB: the rig of the job half's tests (`ktests_rdna4jobhalf`, `ktests_rdna4jobedge`,
//! `ktests_rdna4jobbound`, host tests `rdna4jobhalf`): GD's backend over the fake card after RT's start ran the
//! whole chain (`ktests_rdna4gd::rig`: the runtime made by `cardrt::make`, the model as the card's mappings), its
//! hooks registered (`cardrt::register`) in a table of the rig's own, the job half started over the session's rings
//! (`jobstart::take`, `jobstart::start`: the rungs first) on the same model (`jobfake::FakeCard`), and the client
//! VMs, IBs and submissions the tests run. Every VM is the backend's (`CardGpuVm`), so a job is counted in
//! `CardVms` only by the backend's hold, as on the card.
//!
//! The job half borrows the runtime, the hooks' table and the hang flag, so a test keeps the rig in a box and the
//! half on its own frame (`Rig::half`). No thread: the tests run the rounds themselves (`settle`).

use crate::ktests_hw_jobs::{Ends, job};
use crate::ktests_rdna4join::regs;
use crate::gpucore::psp::Hw;
use crate::rdna4::cardgpu::CardGpu;
use crate::rdna4::cardrt::{self, CardRt};
use crate::rdna4::cardvm::CardGpuVm;
use crate::rdna4::hang::Hang;
use crate::rdna4::ihhooks::Table;
use crate::rdna4::jobfake::{FakeBars, FakeCard};
use crate::rdna4::jobhalf::{JobHalf, Round};
use crate::rdna4::jobstart::{self, Start};
use crate::rdna4::nbregs::NbRegs;
use crate::rdna4::vramheap::Use;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use amdgpu_fmt::pte12::{BoFlags, Place, uapi};
use amdgpu_fmt::vm12::Backing;
use core::ops::Range;
use core::sync::atomic::AtomicBool;
use drm::fence::{self, Fence};
use drm::job::{Entity, JobIb, ResetSnaps, SchedPriority, Submission, UserFence};
use ktest::kassert;

pub(crate) const P: u64 = 4096;
/// A test VM's window: the IBs' page, then the targets' page, then a page nothing writes (the stuck IBs' wait).
pub(crate) const VA: u64 = 0x2_0000_0000;
pub(crate) const PAGES: u64 = 3;

/// What the job half borrows, and what the tests look at.
pub(crate) struct Rig {
    pub g: crate::ktests_rdna4gd::Rig,
    pub rt: Arc<CardRt>,
    pub table: Table,
    pub n: NbRegs,
    pub hdp: (u32, u32),
}

/// The booted fake with its backend, the runtime's hooks in the rig's table.
#[inline(never)]
pub(crate) fn rig(key: u8) -> Result<Box<Rig>, String> {
    let g = crate::ktests_rdna4gd::rig(key)?;
    let rt = g.gpu.io().rt.clone();
    let table = Table::new("amdgpu.rdna4.jobs.hooks");
    cardrt::register(&rt, g.c.key, &table);
    let (n, hdp) = regs(&g.c.fake.att)?;
    Ok(Box::new(Rig { g, rt, table, n, hdp }))
}

/// What a test holds while the job half runs: the rig's parts, borrowed apart.
pub(crate) struct Parts<'r> {
    pub s: &'r mut crate::rdna4::stage::Session,
    pub rt: &'r CardRt,
    pub table: &'r Table,
    pub hang: &'r Hang,
    pub n: NbRegs,
    pub hdp: (u32, u32),
    pub key: crate::devs::Key,
    /// The HDP flush's register (byte offset): what makes a CPU store into VRAM visible to the card.
    pub hdp_reg: u32,
    pub bars: &'static FakeBars,
    pub gpu: &'r Arc<CardGpu>,
    mc_base: u64,
}

impl Rig {
    /// The rig's parts borrowed apart.
    pub(crate) fn split(&mut self) -> Result<Parts<'_>, String> {
        let hdp_reg = self.g.c.fake.s.flush_regs(&self.n).ok_or("no HDP flush register")?.hdp;
        let mc_base = self.g.c.fake.s.layout.as_ref().ok_or("no layout")?.mc_base;
        let bars = self.g.bars;
        Ok(Parts { s: &mut self.g.c.fake.s, rt: &self.rt, table: &self.table, hang: &bars.hang, n: self.n.clone(), hdp: self.hdp, key: self.g.c.key, hdp_reg, bars, gpu: &self.g.gpu, mc_base })
    }
}

impl<'r> Parts<'r> {
    /// The fake card over the model, the IH taken out of the session and read for the hooks of the rig's table.
    pub(crate) fn card(&mut self) -> Result<FakeCard<'r>, String> {
        let ih = self.s.nb.ih.take().ok_or("no IH in the session")?;
        Ok(FakeCard::new(self.bars, self.mc_base, ih, self.n.clone(), self.table, self.key))
    }

    /// The job half started on `card` over the session's rings: the rungs' lines with it.
    #[inline(never)]
    pub(crate) fn half<'c>(&mut self, card: &'c FakeCard<'r>) -> Result<(JobHalf<'c>, Vec<String>), String>
    where
        'r: 'c,
    {
        let parts = jobstart::take(self.s)?;
        let s = Start { rt: self.rt, card: Box::new(card), hang: self.hang, index: 0, n: self.n.clone(), hdp: self.hdp, table: self.table, key: self.key };
        jobstart::start(parts, s).map_err(|(e, lines)| format!("{e}\n{}", lines.join("\n")))
    }
}

/// A client VM's window: its VRAM (a heap object) mapped at `VA`, written as the program's CPU writes it.
#[derive(Clone)]
pub(crate) struct Window {
    pub data: Range<u64>,
    hdp_reg: u32,
}

/// A client VM: the backend's VM with the window mapped. The window is mapped straight in `CardVms` under the VM's
/// PASID (the job half reads only the tables; GD's tests map through GEM).
pub(crate) struct Vm {
    pub pasid: u32,
    pub w: Window,
    pub vm: Arc<CardGpuVm>,
}

impl core::ops::Deref for Vm {
    type Target = Window;
    fn deref(&self) -> &Window {
        &self.w
    }
}

#[inline(never)]
pub(crate) fn vm(p: &Parts) -> Result<Vm, String> {
    let rt = p.rt;
    let (_, data) = rt.mem.heap.lock().create("job test", PAGES * P, P, Use::Kernel).map_err(|e| format!("{e:?}"))?;
    let vm = p.gpu.new_vm(0).map_err(|e| format!("VM: errno {e}"))?;
    let rwx = uapi::PAGE_READABLE | uapi::PAGE_WRITEABLE | uapi::PAGE_EXECUTABLE;
    let backing = Backing::Vram(alloc::vec![(data.start, PAGES)]);
    p.gpu.io().with_hw(|hw| rt.vms.lock().map(hw, vm.pasid(), VA, PAGES * P, backing, Place::Vram { bus_cached: false }, BoFlags::default(), rwx)).map_err(|e| format!("map: {e:?}"))?;
    Ok(Vm { pasid: vm.pasid(), w: Window { data, hdp_reg: p.hdp_reg }, vm })
}

impl Window {
    /// Words into the window at `off`, as the program's CPU writes them, with the HDP flush that makes them the
    /// card's.
    pub(crate) fn put(&self, card: &FakeCard, off: u64, words: &[u32]) -> Result<(), String> {
        let b: Vec<u8> = words.iter().flat_map(|d| d.to_le_bytes()).collect();
        let at = self.data.start + off;
        let ok = card.model(|m| m.mem_write(at, &b) && m.reg_write(self.hdp_reg, 0));
        if ok { Ok(()) } else { Err(format!("VRAM at {at:#x}")) }
    }
    pub(crate) fn get(&self, card: &FakeCard, off: u64) -> u32 {
        let mut b = [0u8; 4];
        card.model(|m| m.mem_read(self.data.start + off, &mut b));
        u32::from_le_bytes(b)
    }
    /// An IB of `words` at slot `k` of the IBs' page (64 bytes each).
    pub(crate) fn ib(&self, card: &FakeCard, k: u64, words: &[u32]) -> Result<JobIb, String> {
        self.put(card, k * 64, words)?;
        Ok(JobIb { va: VA + k * 64, len_dw: words.len() as u32, flags: 0 })
    }
}

/// A context: entities share its guilty flag.
pub(crate) struct Ctx {
    pub guilty: Arc<AtomicBool>,
    pub snaps: Arc<ResetSnaps>,
}

impl Ctx {
    pub(crate) fn new() -> Ctx {
        Ctx { guilty: Arc::new(AtomicBool::new(false)), snaps: Arc::new(ResetSnaps::new(0)) }
    }
    pub(crate) fn entity(&self, ip: u32, prio: SchedPriority) -> Arc<Entity> {
        Entity::new(ip, 0, prio, self.guilty.clone(), self.snaps.clone())
    }
}

/// One job of `e` with `ibs` in `vm`, submitted.
pub(crate) fn submit(h: &JobHalf, vm: &Vm, e: Arc<Entity>, ibs: Vec<JobIb>, deps: Vec<Arc<Fence>>, uf: Option<UserFence>) -> Result<Ends, String> {
    let (j, ends) = job(e, ibs);
    h.submit(Submission { jobs: alloc::vec![j], vm: vm.vm.clone(), deps, user_fence: uf, bos: Vec::new(), generation: 0 }).map_err(|e| format!("submit: errno {e}"))?;
    Ok(ends)
}

/// Rounds until every fence in `ends` signalled (at most `rounds`).
pub(crate) fn settle(h: &JobHalf, ends: &[&Ends], rounds: u32) -> Result<(), String> {
    for _ in 0..rounds {
        if ends.iter().all(|e| fence::is_signaled(&e.finished)) {
            return Ok(());
        }
        if h.round() == Round::Exit {
            break;
        }
    }
    kassert!(ends.iter().all(|e| fence::is_signaled(&e.finished)), "jobs did not end in {rounds} rounds:\n{}", h.describe().join("\n"));
    Ok(())
}

/// What the model refused and how its queues stand, for a failure's message.
pub(crate) fn model_lines(card: &FakeCard) -> String {
    card.model(|m| {
        let q: Vec<String> = m.cp.queues.iter().map(|q| format!("queue {:#x}: halted {:?}, waits {:?}", q.at.doorbell_dw, q.halted, q.waits)).collect();
        format!("refused {:?}\n{}", m.refused, q.join("\n"))
    })
}

/// The job's end as `dma_fence_get_status` says it: 1 it ran, a negative errno it did not, 0 not yet.
pub(crate) fn status(e: &Ends) -> i32 {
    fence::status(&e.finished)
}

/// It ran to its end.
pub(crate) const RAN: i32 = 1;

/// `gfx12::ib_test`'s write of 0xdeadbeef to target `k` of the window.
pub(crate) fn write_ib(k: u64) -> Result<Vec<u32>, String> {
    let mut v = Vec::new();
    amdgpu_fmt::gfx12::ib_test(&mut v, VA + P + k * 16).map_err(|e| format!("{e:?}"))?;
    Ok(v)
}

/// SDMA's write of `value` to target `k`, padded as Linux pads an SDMA IB.
pub(crate) fn sdma_ib(k: u64, value: u32) -> Result<Vec<u32>, String> {
    let mut v = Vec::new();
    amdgpu_fmt::sdma::write_linear(&mut v, VA + P + k * 16, &[value]).map_err(|e| format!("{e:?}"))?;
    amdgpu_fmt::ring::pad_ib(amdgpu_fmt::ring::Kind::Sdma { burst_nop: true }, &mut v, amdgpu_fmt::ring::SDMA_IB_ALIGN_DW).map_err(|e| format!("{e:?}"))?;
    Ok(v)
}

/// A wait on the window's third page, which nothing writes until the test does: a job that does not end.
pub(crate) fn stuck_ib(k: u64) -> Vec<u32> {
    crate::ktests_hw_jobs::stuck_ib(VA + 2 * P + k * 16)
}

/// What the stuck IB `k` waits for, written: the job can end once its queue runs again.
pub(crate) fn unstick(vm: &Window, card: &FakeCard, k: u64) -> Result<(), String> {
    vm.put(card, 2 * P + k * 16, &[0x1234_5678])
}

/// The CP queue at `doorbell` runs again from where it waits, as the real CP keeps polling (the model's runs only
/// at a doorbell): the queue's own write pointer rung once more.
pub(crate) fn repoll(card: &FakeCard, doorbell: u32) -> bool {
    card.model(|m| {
        let w = m.cp.doorbells.iter().rev().find(|d| d.0 == doorbell).map(|d| d.1);
        w.is_some_and(|w| m.doorbell_write64(doorbell, w))
    })
}

/// A ring's target: 0xdeadbeef once the write IB ran.
pub(crate) fn wrote(vm: &Window, card: &FakeCard, k: u64) -> bool {
    vm.get(card, P + k * 16) == amdgpu_fmt::gfx12::RING_TEST_VALUE
}
