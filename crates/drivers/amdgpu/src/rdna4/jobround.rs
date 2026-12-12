//! Wave 46, item JB: one round of the job thread (`jobhalf`): the look at the rings (fences, the CP's fault
//! entries, VM faults, the watch), the ends of jobs, and what a hang or a stopped queue ends. Placing jobs is
//! `jobplace`'s.
//!
//! A ring's fence slot is read when the IH hooks counted an entry of the ring (`gfx_v12_0_eop_irq`,
//! `sdma_v7_0_process_trap_irq` -> `amdgpu_fence_process`), and at the latest half a second after its last read
//! while jobs run (`fence_drv.fallback_timer`, AMDGPU_FENCE_JIFFIES_TIMEOUT = HZ/2, amdgpu_fence.c:190-193:
//! Linux's own fence driver, no switch): a lost entry costs half a second, not the card. Every job ending in
//! fence order: the user fence copied out of the slot the ring wrote it into, `finished`, and the VM's side (the
//! backend's hold `CardVmJob` dropped: its count in `CardVms` and what no running job reaches given back).
//!
//! The watch is `amdgpu_fmt::watch::RingWatch` with Linux 7.3.1's 2 s: a ring with jobs whose fences and read
//! pointer did not move for that long hung (Linux's timer is per scheduler and restarts at a job's end; the watch
//! counts read-pointer movement as progress too, so a ring of many small packets is not called hung: row
//! `job-timeout-rule`).

use super::cardrt::CardRt;
use super::hang::Hang;
use super::jobcard::JobCard;
use super::jobhalf::{CLOSE_US, Round, Shared};
use super::jobpick::{Attached, Pend};
use super::jobpriv::{PrivHook, WORDS};
use super::jobring::{JobRing, OnRing, Queue, TIMEOUT_US, ended};
use super::jobvm::Live;
use super::nbregs::NbRegs;
use super::sdmaq::{QStop, sys_read64};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use amdgpu_fmt::watch::{RingState, Sample};
use core::sync::atomic::Ordering;
use drm::job::Entity;
use linux::ab::errno_more::ECANCELED;
use linux::errno::{EIO, ETIME};
use rdna4_core::fault12::st;
use rdna4_core::hub41::Kind;

/// `fence_drv.fallback_timer`'s half second.
pub const FALLBACK_US: u64 = 500_000;
/// How long a compute queue may show no progress after a VM fault of its front job before it counts as stopped
/// there (the 780M's `JobCfg::stall_grace_us`).
pub const STALL_GRACE_US: u64 = 5_000;
/// `gfxhub_client_ids`: the compute CP, the client that stops at a fault (CONTRACTS 6b, the 780M's).
const CID_CPC: u32 = 5;

/// A compute queue seen at a VM fault of its front job.
#[derive(Clone, Copy, Debug)]
struct Stall {
    at_us: u64,
    seq: u32,
}

pub struct Inner<'r> {
    pub(super) shared: Arc<Shared>,
    pub rt: &'r CardRt,
    pub card: Box<dyn JobCard + 'r>,
    pub hang: &'r Hang,
    /// The card's index, for the hang's line.
    pub index: usize,
    pub n: NbRegs,
    /// NBIF's HDP flush (done, request) dwords.
    pub hdp: (u32, u32),
    /// MES's piece (the kernel queues' rings and slots, its write-back pool) and SDMA's, taken out of the session.
    pub mes: super::messtage::Up,
    pub sdma: super::sdmastage::Up,
    pub rings: Vec<JobRing>,
    pub privs: Arc<PrivHook>,
    pub live: Live,
    /// Per entity: how many of its jobs are on a ring.
    pub sticky: BTreeMap<u64, u32>,
    /// The entities' run queues (Linux's scores), and the entities themselves while they live.
    pub attached: Attached,
    pub(super) entities: BTreeMap<u64, Weak<Entity>>,
    pub(super) queue: Vec<Pend>,
    /// Jobs told to have ended that the card may still run: what they reach stays until the restart.
    pub grave: Vec<OnRing>,
    faults_seen: u64,
    last_fault: Option<(u64, u32)>,
    stalls: Vec<Option<Stall>>,
    /// When each ring's slot was last read (or its first job went on it: the fallback's start, as
    /// `amdgpu_fence_enable_signaling` arms the timer), and the read pointer then.
    pub(super) looked: Vec<(u64, u64)>,
    close_at: Option<u64>,
    pub last_hang: Option<String>,
}

impl<'r> Inner<'r> {
    #[allow(clippy::too_many_arguments)] // what `jobstart` hands over, once
    pub fn new(rt: &'r CardRt, card: Box<dyn JobCard + 'r>, hang: &'r Hang, index: usize, n: NbRegs, hdp: (u32, u32), mes: super::messtage::Up, sdma: super::sdmastage::Up, rings: Vec<JobRing>, privs: Arc<PrivHook>) -> Inner<'r> {
        let k = rings.len();
        Inner {
            shared: Arc::new(Shared::new()),
            rt,
            card,
            hang,
            index,
            n,
            hdp,
            mes,
            sdma,
            rings,
            privs,
            live: Live::default(),
            sticky: BTreeMap::new(),
            attached: Attached::default(),
            entities: BTreeMap::new(),
            queue: Vec::new(),
            grave: Vec::new(),
            faults_seen: 0,
            last_fault: None,
            stalls: alloc::vec![None; k],
            looked: alloc::vec![(0, 0); k],
            close_at: None,
            last_hang: None,
        }
    }

    pub(super) fn lost(&self) -> bool {
        self.shared.lost.load(Ordering::Acquire) || self.hang.is_lost()
    }

    pub(super) fn round(&mut self) -> Round {
        // The fake card's stand-in for the IH thread first, so the hooks' counts are this round's.
        let card = &self.card;
        let mut now = 0;
        card.with(&mut |c| {
            card.pump_on(c);
            now = c.hw().now_us();
        });
        if self.hang.is_lost() && !self.shared.lost.load(Ordering::Acquire) {
            self.give_up(None, "the card's hang flag was raised");
        }
        self.take_faults(now);
        for i in 0..self.rings.len() {
            if !self.lost() {
                self.look(i, now);
            }
        }
        let closing = self.shared.closing.load(Ordering::Acquire);
        if closing || self.lost() {
            self.cancel_queued();
        } else {
            self.pump(now);
        }
        let busy = self.rings.iter().any(|r| !r.on.is_empty());
        if closing {
            if !busy {
                return Round::Exit;
            }
            if now >= *self.close_at.get_or_insert(now + CLOSE_US) {
                self.abandon();
                return Round::Exit;
            }
        }
        if busy { Round::Busy } else { Round::Idle }
    }

    fn cancel_queued(&mut self) {
        self.take_new();
        let q = core::mem::take(&mut self.queue);
        if !q.is_empty() {
            klog::event!(Info, "gx", "rdna4.jobs_canceled", submissions = q.len(); "the card hung or the job half stops: queued jobs end unrun");
        }
        for p in q {
            p.sub.cancel(ECANCELED);
        }
    }

    /// One ring's fences, its CP fault entries, a stall at a VM fault, its watch.
    fn look(&mut self, i: usize, now: u64) {
        if self.rings[i].dead.is_some() {
            return;
        }
        // The counts even of an idle ring: a fault entry that came with no job stopped the queue all the same.
        let (entries, fault) = self.counts(i);
        if self.rings[i].on.is_empty() {
            self.rings[i].entries = entries;
            self.stalls[i] = None;
            if let Some(k) = fault {
                self.retire(i, WORDS[k]);
            }
            return;
        }
        let due = entries != self.rings[i].entries || fault.is_some() || self.stalls[i].is_some() || now >= self.looked[i].0 + FALLBACK_US;
        self.rings[i].entries = entries;
        let mut n_ended = 0;
        if due {
            let mut got = None;
            {
                let Inner { rings, card, mes, sdma, .. } = self;
                let r = &rings[i];
                card.with(&mut |c| got = Some((r.fence(c, &mes.place, sdma), r.rptr_hw(c, &mes.place, sdma))));
            }
            let (slot, rptr) = got.unwrap_or((Err(QStop::Mem { at: 0 }), Err(QStop::Mem { at: 0 })));
            self.unread(i, &slot, &rptr);
            self.looked[i] = (now, rptr.unwrap_or(self.looked[i].1));
            if let Ok(s) = slot {
                let r = &mut self.rings[i];
                r.signalled = s;
                let mut done = Vec::new();
                while r.on.front().is_some_and(|o| ended(s, o.seq)) {
                    done.extend(r.on.pop_front());
                }
                n_ended = done.len() as u64;
                for on in done {
                    self.finish(i, on);
                }
            }
        }
        if let Some(k) = fault {
            self.retire(i, WORDS[k]);
            return;
        }
        if let Some(st) = self.stalls[i] {
            match self.rings[i].on.front() {
                Some(f) if f.seq == st.seq && now >= st.at_us + STALL_GRACE_US => {
                    self.retire(i, "the compute engine stopped at a VM fault of the job");
                    return;
                }
                Some(f) if f.seq == st.seq => {}
                _ => self.stalls[i] = None,
            }
        }
        let r = &mut self.rings[i];
        let sample = Sample { rptr_hw: self.looked[i].1, fence: r.watch.timeline().signalled() + n_ended };
        let p = r.watch.poll(now, sample);
        if p.fence_garbage.is_some() || p.rptr_garbage.is_some() {
            klog::event!(Debug, "gx", "rdna4.job.garbage", ring = r.name.as_str(), fence = p.fence_garbage.unwrap_or(0), rptr = p.rptr_garbage.unwrap_or(0));
        }
        if let RingState::Hung(cause) = p.state {
            let unread = suffix(", and ", &r.unread);
            let why = format!("ring {}: a job did not end within {} ms ({cause:?}){unread}", r.name, TIMEOUT_US / 1000);
            self.give_up(Some(i), &why);
        }
    }

    /// A read of the ring's slots that failed is not "no progress": said once, and again when it reads again.
    fn unread(&mut self, i: usize, slot: &Result<u32, QStop>, rptr: &Result<u64, QStop>) {
        let why = match (slot, rptr) {
            (Err(e), _) => Some(format!("its fence slot could not be read ({e:?})")),
            (_, Err(e)) => Some(format!("its read pointer could not be read ({e:?})")),
            _ => None,
        };
        let r = &mut self.rings[i];
        match (&r.unread, &why) {
            (None, Some(w)) => klog::event!(Warn, "gx", "rdna4.job.unread", ring = r.name.as_str(), why = w.as_str(); "the ring's slots could not be read: its jobs cannot end until they can"),
            (Some(_), None) => klog::event!(Info, "gx", "rdna4.job.read_again", ring = r.name.as_str()),
            _ => {}
        }
        r.unread = why;
    }

    /// The ring's entry count (end-of-pipe or trap) and which CP fault source moved since the last look.
    fn counts(&mut self, i: usize) -> (u64, Option<usize>) {
        let r = &mut self.rings[i];
        match r.queue {
            Queue::Cp(q) => {
                let k = q.kq;
                let mut moved = None;
                for (s, seen) in r.faults.iter_mut().enumerate() {
                    let now = self.privs.count(s, k.me, k.pipe, k.queue);
                    if now != *seen {
                        *seen = now;
                        moved = moved.or(Some(s));
                    }
                }
                (self.rt.fences.eops(k.me, k.pipe, k.queue), moved)
            }
            Queue::Sdma(me) => (self.rt.fences.traps(me), None),
        }
    }

    /// New page faults: each told to the VM with a job in that VMID, and a compute queue whose front job it is
    /// watched for a stall (CPC stops at a fault; CPG and SDMA drop the access and their job goes on).
    fn take_faults(&mut self, now: u64) {
        let total = self.rt.faults.count();
        if total == self.faults_seen {
            return;
        }
        let new = (total - self.faults_seen) as usize;
        self.faults_seen = total;
        self.shared.faults.fetch_add(new as u64, Ordering::Relaxed);
        let notes = self.rt.faults.noted();
        for f in notes.iter().skip(notes.len().saturating_sub(new)) {
            if f.hub != Kind::Gc {
                klog::event!(Warn, "gx", "rdna4.job.mm_fault", vmid = f.vmid, pasid = f.pasid, page = klog::Hex(f.addr); "a fault on MMHUB, where the job half has no ring");
                continue;
            }
            let owner = self.rings.iter().flat_map(|r| r.on.iter()).find(|o| o.vmid == f.vmid && o.pasid == u32::from(f.pasid));
            // The job's VM reads the IH's notes by its PASID itself (`GpuVm::last_fault`).
            if owner.is_none() {
                klog::event!(Warn, "gx", "rdna4.job.fault_no_job", vmid = f.vmid, pasid = f.pasid, page = klog::Hex(f.addr); "a fault in a VMID with no job on a ring");
            }
            // A program that faults at every draw must not fill the log: one line per place.
            if self.last_fault != Some((f.addr, f.status)) {
                self.last_fault = Some((f.addr, f.status));
                klog::event!(Warn, "gx", "rdna4.job.vm_fault", vmid = f.vmid, pasid = f.pasid, status = klog::Hex(u64::from(f.status)), page = klog::Hex(f.addr), write = f.write);
                // Round 3 (Georg's yes to a debug line): where every ring stood when a new place faulted, to name the
                // packet behind faults at 0 that come with the desktop's frames and no job of the faulting VMID.
                let rings = self.rings_now();
                klog::event!(Info, "gx", "rdna4.job.fault_rings", rings = rings.as_str(); "the rings at a new fault place");
            }
            if st::CID.get(f.status) == CID_CPC {
                for (i, r) in self.rings.iter().enumerate() {
                    let compute = matches!(r.queue, Queue::Cp(q) if !q.kq.gfx);
                    if let Some(front) = r.on.front().filter(|o| compute && o.vmid == f.vmid) {
                        self.stalls[i].get_or_insert(Stall { at_us: now, seq: front.seq });
                    }
                }
            }
        }
    }

    /// Every ring as it stands: its jobs (the front one's fence number and VMID), its fence slot, its engine's read
    /// pointer and the write pointer the half gave it.
    fn rings_now(&mut self) -> String {
        let mut out = Vec::new();
        for i in 0..self.rings.len() {
            let mut got = None;
            {
                let Inner { rings, card, mes, sdma, .. } = self;
                let r = &rings[i];
                card.with(&mut |c| got = Some((r.fence(c, &mes.place, sdma), r.rptr_hw(c, &mes.place, sdma))));
            }
            let r = &self.rings[i];
            let (slot, rptr) = got.unwrap_or((Err(QStop::Mem { at: 0 }), Err(QStop::Mem { at: 0 })));
            let front = r.on.front().map_or(String::from("none"), |o| format!("seq {} vmid {}", o.seq, o.vmid));
            let slot = slot.map_or(String::from("unread"), |v| format!("{v}"));
            let rptr = rptr.map_or(String::from("unread"), |v| format!("{v:#x}"));
            out.push(format!("{}: {} jobs (front {front}), fence {slot}, rptr {rptr}, wptr {:#x}", r.name, r.on.len(), r.now.wptr));
        }
        out.join("; ")
    }

    /// A job's fence signalled: the user fence, `finished`, the VM's count and its freed tables. A user fence that
    /// did not arrive ends the job EIO: the program would otherwise wait on a value that never comes (row
    /// `job-user-fence-copy`).
    pub(super) fn finish(&mut self, i: usize, mut on: OnRing) {
        let j = &on.hold.sub.jobs[on.member];
        let mut lost = None;
        if let (Some(slot), Some(uf)) = (on.uf, on.hold.sub.user_fence.as_ref()) {
            let at = self.slot_at(i, slot).0;
            let mut v = None;
            self.card.with(&mut |c| v = Some(sys_read64(c, at)));
            // The ring wrote the 64 bits (RELEASE_MEM, SDMA's two FENCE packets) into the slot; the CPU hands them
            // on before `finished`.
            lost = match v {
                Some(Ok(x)) if x != uf.value => Some(format!("the slot holds {x:#x}, the ring was told {:#x}", uf.value)),
                Some(Ok(_)) if !uf.mem.write(uf.offset, &uf.value.to_le_bytes()) => Some(String::from("the program's object took no write")),
                Some(Ok(_)) => None,
                Some(Err(e)) => Some(format!("the slot could not be read ({e:?})")),
                None => Some(String::from("the card was not reached")),
            };
            self.free_slot(i, slot);
        }
        // The job left its ring before this, and only that ends its fence (here or in `bury`), so "already
        // signalled" cannot be the answer: the bool says nothing.
        match &lost {
            Some(why) => {
                klog::event!(Error, "gx", "rdna4.job.user_fence", ring = self.rings[i].name.as_str(), why = why.as_str(); "a job's user fence did not arrive: the job ends with an error");
                let _ = j.finished.signal_error(EIO as i32);
            }
            None => {
                let _ = j.finished.signal();
            }
        }
        self.vm_done(&mut on);
        self.unstick(&on);
        self.shared.jobs_done.fetch_add(1, Ordering::Relaxed);
    }

    /// The VM's side of a job's end: the backend's hold drops (`CardVmJob`: the VM's count, and what no job still
    /// running reaches back to the heap), with no lock of the card or of `CardVms` held, as it takes both.
    fn vm_done(&mut self, on: &mut OnRing) {
        drop(on.vm.take());
        self.live.end(on.serial);
    }

    pub(super) fn unstick(&mut self, on: &OnRing) {
        let id = on.hold.sub.jobs[on.member].entity.id();
        if let Some(n) = self.sticky.get_mut(&id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.sticky.remove(&id);
            }
        }
    }

    /// Into the grave: ended for the program with `errno`, held for the card.
    fn bury(&mut self, on: OnRing, errno: i64) {
        on.hold.sub.jobs[on.member].finished.signal_error(errno as i32);
        self.live.end(on.serial);
        self.unstick(&on);
        self.grave.push(on);
    }

    /// The ring's queue stopped at a fault of its front job (`why`, Linux's words): that job ends ETIME and its
    /// context is guilty (Linux's `drm_sched_fault` -> `amdgpu_job_timedout`), the jobs behind it ECANCELED; the
    /// ring takes none again until the restart. Nothing is reset and the other rings go on (row `job-priv-ring`).
    fn retire(&mut self, i: usize, why: &'static str) {
        let r = &mut self.rings[i];
        r.dead = Some(String::from(why));
        let jobs: Vec<OnRing> = r.on.drain(..).collect();
        self.stalls[i] = None;
        klog::event!(Warn, "gx", "rdna4.job.queue_stopped", ring = self.rings[i].name.as_str(), why = why, jobs = jobs.len(); "a job stopped its queue: it ends with an error, the queue takes no more jobs until the restart");
        for (k, on) in jobs.into_iter().enumerate() {
            if k == 0 {
                on.hold.sub.jobs[on.member].entity.blame(0);
            }
            self.bury(on, if k == 0 { ETIME } else { ECANCELED });
        }
    }

    /// The card hung (Georg 20.11.): the owner's flag with its one line, every job ends (the hung ring's front
    /// ETIME and guilty, every other ECANCELED), nothing recovers and nothing is switched off.
    pub(super) fn give_up(&mut self, hung: Option<usize>, why: &str) {
        self.hang.lost(self.index, why);
        self.shared.lost.store(true, Ordering::Release);
        self.last_hang = Some(String::from(why));
        for i in 0..self.rings.len() {
            let jobs: Vec<OnRing> = self.rings[i].on.drain(..).collect();
            for (k, on) in jobs.into_iter().enumerate() {
                let culprit = hung == Some(i) && k == 0;
                if culprit {
                    on.hold.sub.jobs[on.member].entity.blame(0);
                }
                self.bury(on, if culprit { ETIME } else { ECANCELED });
            }
        }
        self.cancel_queued();
    }

    /// `stop`'s time ran out: what is on a ring ends ECANCELED and stays held.
    pub(super) fn abandon(&mut self) {
        for i in 0..self.rings.len() {
            let jobs: Vec<OnRing> = self.rings[i].on.drain(..).collect();
            for on in jobs {
                klog::event!(Warn, "gx", "rdna4.job_abandoned", ring = self.rings[i].name.as_str(), seq = on.seq);
                self.bury(on, ECANCELED);
            }
        }
    }

    pub(super) fn describe(&self) -> Vec<String> {
        let ring = |r: &JobRing| {
            let stopped = suffix(", stopped: ", &r.dead);
            format!("jobs {}: wptr {:#x}, fence {} of {}, {} on the ring{stopped}", r.name, r.now.wptr, r.signalled, r.now.sync_seq, r.on.len())
        };
        let mut v: Vec<String> = self.rings.iter().map(ring).collect();
        v.push(format!("jobs: {} queued, {} held, {} faults", self.queue.len(), self.grave.len(), self.faults_seen));
        if let Some(h) = &self.last_hang {
            v.push(format!("jobs: the card hung: {h}"));
        }
        v
    }
}

/// `prefix` and the text, or nothing.
fn suffix(prefix: &str, v: &Option<String>) -> String {
    v.as_ref().map(|t| format!("{prefix}{t}")).unwrap_or_default()
}
