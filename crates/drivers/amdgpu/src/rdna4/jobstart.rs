//! Wave 46, item JB: the job half's start once the chain passed and the runtime was made (`cardrt::make`).
//!
//! 1. `take`: MES's piece (the five kernel queues' rings and slots, its write-back pool) and SDMA's go out of the
//!    session with the rings' write pointers and fence numbers, once, so no job path takes the session's lock (the
//!    IH thread takes it at every pass). From here on the session holds no live ring: a stage that needs MES or
//!    SDMA finds none and stops with its plain line, as one that needs VRAM after `cardrt::make` does.
//! 2. The hooks: `jobpriv::PrivHook` for the CP's three faults and `jobpriv::WakeHook` for every source the thread
//!    reads, into the card's table (`ihhooks::HOOKS` on the card).
//! 3. The rungs (`jobrungs::run_on`), the job half's first caller: one job of a client VM on each of the six rings
//!    before any program's, over a window of the runtime (a heap object and a VM of `CardVms`, given back when all
//!    passed) and the hooks' counts. A failed rung ends the start; nothing of it is given back.
//! 4. The six rings (`jobring`) at the place the rungs left them, and the job half.
//!
//! Wave 47 (BW) calls it on the boot (`cardnode::start` through `on_card`, after `cardrt::make` and
//! `cardrt::register`) and spawns the thread (`up`, `JobHalf::spawn`); the fake card's boot ktest takes the same `up`.

use super::cardrt::CardRt;
use super::hang::Hang;
use super::ihhooks::{IvHook, Table};
use super::jobcard::JobCard;
use super::jobfuncs;
use super::jobguard::Engine;
use super::jobhalf::JobHalf;
use super::jobpriv::{self, PrivHook, WakeHook};
use super::jobring::{Funcs, JobRing, Queue};
use super::jobround::Inner;
use super::jobrungs::{self, Entries, Plan, Rings, VA};
use super::meskq::KernelQueue;
use super::nbregs::NbRegs;
use super::ringstage::ring_name;
use super::stage::Session;
use super::vramheap::Use;
use crate::devs::Key;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use amdgpu_fmt::jobframe::RingNow;
use amdgpu_fmt::pte12::{BoFlags, Place, uapi};
use amdgpu_fmt::ring::Kind;
use amdgpu_fmt::vm12::Backing;
use rdna4_core::mes12::Kq;
use rdna4_core::pte12::PAGE;

/// What the job half takes out of the session.
pub struct Parts {
    pub mes: super::messtage::Up,
    pub sdma: super::sdmastage::Up,
    pub wptr: [u64; 5],
    pub seq: [u32; 5],
    pub mc_base: u64,
}

/// The rings out of a session whose chain and rungs (`ringtest`, `sdmatest`) passed.
pub fn take(s: &mut Session) -> Result<Parts, String> {
    let rings_ok = s.rings.eop_on && !s.rings.rungs.is_empty() && s.rings.rungs.iter().all(|r| r.1);
    let sdma_ok = !s.sdma.rungs.is_empty() && s.sdma.rungs.iter().all(|r| r.1);
    if !(rings_ok && sdma_ok) {
        return Err(String::from("the job half stands on ringtest and sdmatest of this boot, every rung passed"));
    }
    let mc_base = s.layout.as_ref().map(|l| l.mc_base).ok_or("no layout in this boot")?;
    let (Some(mes), Some(sdma)) = (s.mes.up.take(), s.sdma.up.take()) else {
        return Err(String::from("MES or SDMA is not up in this boot, or the job half took them already"));
    };
    Ok(Parts { mes, sdma, wptr: s.rings.wptr, seq: s.rings.seq, mc_base })
}

/// The rungs' entries: the fence hook's counts, read after the card's pump (the IH thread's work on the card).
struct Hooked<'a> {
    fences: &'a super::jobih::FenceHook,
    card: &'a dyn JobCard,
}

impl Entries for Hooked<'_> {
    fn poll(&mut self, card: &mut dyn super::host::Card) {
        self.card.pump_on(card);
    }
    fn eops(&self, k: &Kq) -> u64 {
        self.fences.eops(k.me, k.pipe, k.queue)
    }
    fn traps(&self, i: u32) -> u64 {
        self.fences.traps(i)
    }
}

/// The rungs' window as the runtime gives it: two pages of a heap object mapped at `VA` in a VM of its own.
fn window(rt: &CardRt, card: &dyn JobCard, mc_base: u64) -> Result<(u32, u32, Plan), String> {
    let (h, data) = rt.mem.heap.lock().create("job rungs", 2 * PAGE, PAGE, Use::Kernel).map_err(|e| format!("the rungs' pages: {e:?}"))?;
    let mut made = Err(String::from("the card could not be had"));
    card.with(&mut |c| {
        let mut v = rt.vms.lock();
        let rwx = uapi::PAGE_READABLE | uapi::PAGE_WRITEABLE | uapi::PAGE_EXECUTABLE;
        made = v.create(c.hw()).map_err(|e| format!("the rungs' VM: {e:?}")).and_then(|pasid| {
            v.map(c.hw(), pasid, VA, 2 * PAGE, Backing::Vram(alloc::vec![(data.start, 2)]), Place::Vram { bus_cached: false }, BoFlags::default(), rwx).map(|_| pasid).map_err(|e| format!("the rungs' map: {e:?}"))
        });
    });
    let pasid = match made {
        Ok(p) => p,
        Err(e) => {
            rt.mem.heap.lock().release(h);
            return Err(e);
        }
    };
    let pd = rt.vms.lock().pd_addr(pasid).ok_or("the rungs' VM is gone")?;
    Ok((h, pasid, Plan { vram: data.clone(), tables: 0..0, pd, va: VA, mc: mc_base + data.start, bytes: 2 * PAGE }))
}

/// The window back: the VM unmapped and destroyed, the object released.
fn give_back(rt: &CardRt, card: &dyn JobCard, h: u32, pasid: u32) -> Result<(), String> {
    let mut r = Err(String::from("the card could not be had"));
    card.with(&mut |c| {
        let mut v = rt.vms.lock();
        r = v.unmap(c.hw(), pasid, VA).and_then(|_| v.destroy(pasid)).map(|_| ()).map_err(|e| format!("the rungs' VM back: {e:?}"));
    });
    r?;
    rt.mem.heap.lock().release(h).then_some(()).ok_or_else(|| String::from("the rungs' pages were not the heap's"))
}

/// The six rings at the place the rungs left them (their context the rungs' client one).
fn rings(p: &Parts, n: &NbRegs, hdp: (u32, u32)) -> Result<Vec<JobRing>, String> {
    let mut v = Vec::new();
    for i in 0..5 {
        let q = KernelQueue::of(&p.mes, i).ok_or("no such kernel queue")?;
        let f = jobfuncs::cp(n, hdp, &q.kq).ok_or("GFXHUB's or the IH's registers have no place in BAR5")?;
        let now = RingNow { wptr: p.wptr[i], sync_seq: p.seq[i], current_ctx: jobrungs::CTX, fence_addr: p.mes.place.slot_mc(q.slots.fence), cond_exe_addr: p.mes.place.slot_mc(q.slots.cond_exe) };
        let e = Engine::Cp { gfx: q.kq.gfx, me: q.kq.me, pipe: q.kq.pipe, queue: q.kq.queue };
        v.push(JobRing::new(ring_name(&q.kq), Queue::Cp(q), e, Funcs::Cp(f), now, i as u32).ok_or("the ring's watch")?);
    }
    let q = &p.sdma.q[0];
    let burst = matches!(q.kind(), Kind::Sdma { burst_nop: true });
    let f = jobfuncs::sdma(n, hdp, 0, burst).ok_or("GFXHUB's or the IH's registers have no place in BAR5")?;
    let now = RingNow { wptr: q.wptr(), sync_seq: q.seq, current_ctx: jobrungs::CTX, fence_addr: p.sdma.place.slot_mc(q.slots.fence), cond_exe_addr: p.sdma.place.slot_mc(q.slots.cond_exe) };
    v.push(JobRing::new(String::from("sdma0"), Queue::Sdma(0), Engine::Sdma { me: 0 }, Funcs::Sdma(f), now, 5).ok_or("the ring's watch")?);
    Ok(v)
}

/// What the start needs beside the parts.
pub struct Start<'r> {
    pub rt: &'r CardRt,
    pub card: Box<dyn JobCard + 'r>,
    pub hang: &'r Hang,
    /// The card's index, for the hang's line.
    pub index: usize,
    pub n: NbRegs,
    /// NBIF's HDP flush (done, request) dwords.
    pub hdp: (u32, u32),
    /// The card's hook table (`ihhooks::HOOKS` on the card) and its key.
    pub table: &'r Table,
    pub key: Key,
}

/// The job half over `p`: hooks, rungs, rings. The rungs' lines come back with it, or with the refusal.
pub fn start<'r>(mut p: Parts, s: Start<'r>) -> Result<(JobHalf<'r>, Vec<String>), (String, Vec<String>)> {
    let mut out = Vec::new();
    let privs = Arc::new(PrivHook::default());
    for (c, src) in jobpriv::SOURCES {
        s.table.register(s.key, c, src, privs.clone() as Arc<dyn IvHook>);
    }
    let (h, pasid, plan) = window(s.rt, &*s.card, p.mc_base).map_err(|e| (e, Vec::new()))?;
    let (done, res) = {
        let mut res = None;
        let mut entries = Hooked { fences: &s.rt.fences, card: &*s.card };
        let Parts { mes, sdma, wptr, seq, .. } = &mut p;
        let (n, hdp) = (&s.n, s.hdp);
        s.card.with(&mut |c| res = Some(jobrungs::run_on(Rings { mes, wptr, seq, sdma }, &mut entries, c, n, hdp, &plan, &mut out)));
        res.ok_or_else(|| (String::from("the card could not be had for the rungs"), Vec::new()))?
    };
    if let Err(e) = res {
        return Err((format!("{} ({})", e.0, e.1), out));
    }
    if done.len() != jobrungs::RUNGS.len() {
        return Err((format!("{} of {} rungs ran", done.len(), jobrungs::RUNGS.len()), out));
    }
    give_back(s.rt, &*s.card, h, pasid).map_err(|e| (e, Vec::new()))?;
    out.push(format!("given back: the rungs' VM (PASID {pasid}) and its pages vram {:#x}..{:#x}", plan.vram.start, plan.vram.end));
    let mut rings = rings(&p, &s.n, s.hdp).map_err(|e| (String::from(e), Vec::new()))?;
    // The rungs' entries are counted already: a ring's first look starts from them.
    for r in &mut rings {
        r.entries = match r.queue {
            Queue::Cp(q) => s.rt.fences.eops(q.kq.me, q.kq.pipe, q.kq.queue),
            Queue::Sdma(me) => s.rt.fences.traps(me),
        };
    }
    let Parts { mes, sdma, .. } = p;
    let inner = Inner::new(s.rt, s.card, s.hang, s.index, s.n, s.hdp, mes, sdma, rings, privs);
    let half = JobHalf::new(inner);
    let wake: Arc<dyn IvHook> = Arc::new(WakeHook(half.waker()));
    for (c, src) in jobpriv::wake_sources() {
        s.table.register(s.key, c, src, wake.clone());
    }
    Ok((half, out))
}

/// The job half on the card that shows the picture, its thread started: wave 47's boot calls it after
/// `cardrt::make` and `cardrt::register`, with the parts `take` took under the session's lock and the session's
/// HDP flush (`Session::flush_regs`); the lock is not held here, so the IH thread reads on while the rungs run.
#[allow(clippy::too_many_arguments)] // the card, its runtime, and what the session gave
pub fn on_card(dev: &'static crate::devs::Device, owner: &'static super::owner::Owner, rt: &'static CardRt, p: Parts, flush: super::gart12::FlushRegs, n: NbRegs, hdp: (u32, u32)) -> Result<(Arc<JobHalf<'static>>, Vec<String>), String> {
    let card = super::jobcard::LiveCard::new(dev, owner, p.mc_base, flush, rt.mem.heap.clone());
    let s = Start { rt, card: Box::new(card), hang: &owner.hang, index: dev.index, n, hdp, table: &super::ihhooks::HOOKS, key: dev.key };
    up(p, s)
}

/// `start`, then the job half's thread: what the boot runs on the card (`on_card`) and its ktest on the fake.
pub fn up(p: Parts, s: Start<'static>) -> Result<(Arc<JobHalf<'static>>, Vec<String>), String> {
    let index = s.index;
    let (half, lines) = start(p, s).map_err(|(e, lines)| format!("{e}\n{}", lines.join("\n")))?;
    let half = Arc::new(half);
    half.spawn()?;
    klog::event!(Info, "gx", "rdna4.jobs_up", card = index, rings = half.with_inner(|i| i.rings.len()); "the card's job half runs: six rings, the job rungs passed");
    Ok((half, lines))
}
