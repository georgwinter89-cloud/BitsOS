//! Wave 46, item JB: putting jobs on the rings, in Linux's order for one job: the VMID's grab
//! (`amdgpu_job_prepare_job`), the run (`amdgpu_job_run`: a guilty or ended context, an old VRAM generation end
//! the job unrun), `amdgpu_vm_flush`'s block and `amdgpu_ib_schedule`'s frame (`jobframe::schedule` with the VM
//! manager's decisions as the job's fields), then `amdgpu_ring_commit`. Before the commit the frame is held to its
//! list (`jobguard`) and the ring's room is read (`jobring::JobRing::room`); a frame that does not fit waits in
//! the queue for the ring to drain, and the ring's oldest job's timeout still runs meanwhile, so a stuck engine
//! ends in the hang's verdict, never in a frame over packets the engine has not read.
//!
//! A gang's members go on their rings together or, when one has no room, no credit, no write-back slot or no
//! VMID, not at all (the 780M's rule, `hw::run`).

use super::jobguard;
use super::jobpick::{self, Pend};
use super::jobring::{CREDIT, Hold, OnRing, Queue};
use super::jobround::Inner;
use super::cardvm::CardVmJob;
use super::jobvm::{self, Granted, NoId};
use super::sdmaq::sys_write;
use alloc::format;
use alloc::sync::Arc;
use alloc::vec::Vec;
use amdgpu_fmt::jobframe::{self, Ib, Job};
use amdgpu_fmt::watch::{JobMeta, Owner};
use amdgpu_fmt::wb::{Slot, WbPool};
use core::sync::atomic::Ordering;
use drm::fence::{self, Fence};
use drm::job::Submission;
use drm::uapi::AMDGPU_IB_FLAG_EMIT_MEM_SYNC;
use linux::ab::errno_more::ECANCELED;
use linux::errno::{EINVAL, EIO, ENODEV, ENOENT};
use vfs::Errno;

/// What became of a submission's try.
enum Tried {
    Done,
    /// Not now: it stays queued.
    Later(Pend),
}

/// Why a member did not go on its ring.
enum Fail {
    /// Nothing of it reached the card: it ends with this errno, its VM's count and VMID back.
    Unrun(Errno),
    /// The card counts as lost and holds it (`grave`).
    Held,
}

/// One member that runs: its ring, its VMID, its serial.
struct Member {
    member: usize,
    ring: usize,
    grant: Result<Granted, Errno>,
    serial: u64,
    /// The backend's hold on the VM, until the job is on its ring.
    vm: Option<CardVmJob>,
}

impl Inner<'_> {
    /// Everything ready goes on the rings; true when something did.
    pub(super) fn pump(&mut self, now: u64) -> bool {
        self.take_new();
        let mut any = false;
        for p in &mut self.queue {
            p.later = false;
        }
        loop {
            let pick = crate::hw::queue::pick(&self.queue, |p, d| self.on_own_ring(p, d));
            let Some(i) = pick else { break };
            let p = self.queue.remove(i);
            match self.place(p, now) {
                Tried::Done => any = true,
                Tried::Later(mut p) => {
                    p.later = true;
                    self.queue.insert(i, p);
                }
            }
        }
        any
    }

    /// What `submit` added since the last look, the lock only for the swap; each job armed on its ring in
    /// submission order, as `drm_sched_job_arm` arms it (row `job-ring-pick`).
    pub(super) fn take_new(&mut self) {
        let new = core::mem::take(&mut *self.shared.pending.lock());
        if new.is_empty() {
            return;
        }
        let ents = &mut self.entities;
        ents.retain(|_, w| w.strong_count() > 0);
        self.attached.sweep(|e| !ents.contains_key(&e));
        for mut p in new {
            let mut rings = Vec::with_capacity(p.sub.jobs.len());
            for j in &p.sub.jobs {
                let e = &j.entity;
                self.entities.entry(e.id()).or_insert_with(|| Arc::downgrade(e));
                let busy = self.sticky.contains_key(&e.id()) || self.queue.iter().any(|q| q.sub.jobs.iter().any(|x| x.entity.id() == e.id()));
                let (rs, queue) = (&self.rings, &self.queue);
                let jobs = |r: usize| rs[r].on.len() as u64 + queue.iter().flat_map(|q| q.rings.iter()).filter(|x| **x == Some(r)).count() as u64;
                rings.push(self.attached.arm(e.id(), jobpick::candidates(e.ip_type, e.priority), busy, |r| rs[r].dead.is_none(), jobs));
            }
            p.rings = rings;
            self.queue.push(p);
        }
    }

    /// The write-back pool a ring's user-fence slots come from: its queue's own (MES's for the CP rings, SDMA's).
    pub fn pool(&mut self, ring: usize) -> &mut WbPool {
        match self.rings[ring].queue {
            Queue::Cp(_) => &mut self.mes.pool,
            Queue::Sdma(_) => &mut self.sdma.pool,
        }
    }

    /// A slot of that pool: its address for the CPU and for the ring.
    pub fn slot_at(&self, ring: usize, s: Slot) -> (u64, u64) {
        match self.rings[ring].queue {
            Queue::Cp(_) => (self.mes.place.slot_sys(s), self.mes.place.slot_mc(s)),
            Queue::Sdma(_) => (self.sdma.place.slot_sys(s), self.sdma.place.slot_mc(s)),
        }
    }

    pub fn free_slot(&mut self, i: usize, slot: Slot) {
        if self.pool(i).free(slot).is_err() {
            klog::event!(Error, "gx", "rdna4.job.slot", slot = slot.index(); "a user fence slot was not the pool's");
        }
    }

    /// The ring job `m` of `p` was armed on, while it takes jobs.
    fn ring_of(&self, p: &Pend, m: usize) -> Option<usize> {
        p.rings.get(m).copied().flatten().filter(|&r| self.rings[r].dead.is_none())
    }

    fn on_own_ring(&self, p: &Pend, d: &Arc<Fence>) -> bool {
        let [_] = &p.sub.jobs[..] else { return false };
        self.ring_of(p, 0).is_some_and(|r| self.rings[r].on.iter().any(|o| Arc::ptr_eq(&o.hold.sub.jobs[o.member].finished, d)))
    }

    /// Credit, room and a user-fence slot for every running member.
    fn fits(&mut self, sub: &Submission, run: &[(usize, usize)]) -> bool {
        let mut need = [(0u64, 0u64); jobpick::RINGS];
        for &(m, r) in run {
            need[r].0 += 1;
            need[r].1 += jobframe::alloc_dw(self.rings[r].funcs.get(), sub.jobs[m].ibs.len());
        }
        let leader_ring = run.iter().find(|(m, _)| *m + 1 == sub.jobs.len()).map(|x| x.1);
        if let (Some(r), Some(_)) = (leader_ring, &sub.user_fence) {
            let pool = self.pool(r);
            if pool.used() >= pool.slots() {
                return false;
            }
        }
        let Inner { rings, card, mes, sdma, .. } = self;
        let mut ok = true;
        card.with(&mut |c| {
            ok = need.iter().enumerate().all(|(r, &(jobs, dw))| jobs == 0 || (rings[r].watch.timeline().in_flight() + jobs <= CREDIT && rings[r].room(c, &mes.place, sdma, dw)));
        });
        ok
    }

    fn place(&mut self, p: Pend, now: u64) -> Tried {
        let generation = self.shared.vram_lost.load(Ordering::Acquire);
        let refused: Vec<Option<Errno>> = p.sub.jobs.iter().map(|j| j.entity.refused().or((p.sub.generation != generation).then_some(ECANCELED))).collect();
        let Some(vm) = jobvm::vm_of(&p.sub) else {
            // A configuration mismatch, not a fault of the program.
            klog::event!(Error, "gx", "rdna4.job.no_vm", jobs = p.sub.jobs.len(); "the submission's VM is not this card's");
            p.sub.cancel(ENODEV);
            return Tried::Done;
        };
        let (pasid, reserved) = (vm.pasid(), jobvm::reserved(vm));
        let mut run = Vec::new();
        let mut no_ring = Vec::new();
        for m in (0..p.sub.jobs.len()).filter(|m| refused[*m].is_none()) {
            match self.ring_of(&p, m) {
                Some(r) => run.push((m, r)),
                None => no_ring.push(m),
            }
        }
        if !self.fits(&p.sub, &run) {
            return Tried::Later(p);
        }
        // The backend's holds first, outside `CardVms`' lock: `CardGpuVm::job` takes the VM's lock, then that one.
        let mut holds = run.iter().map(|_| vm.job()).collect::<Vec<Result<CardVmJob, Errno>>>().into_iter();
        let mut members: Vec<Member> = Vec::new();
        // The hold of a member that waits: it drops after the lock (its drop takes it).
        let mut waiting = None;
        {
            let mut vms = self.rt.vms.lock();
            for (&(m, r), held) in run.iter().zip(holds.by_ref()) {
                let serial = self.live.take();
                let grant = match &held {
                    Err(e) => Err(*e),
                    Ok(_) => match jobvm::grab(&mut vms, &self.live, pasid, r as u32, serial, reserved) {
                        // Handed to its ring from here on: the backend's hold counts it, so the VM's tables stay until
                        // its job ends (`vmhub::Gone`).
                        Ok(g) => Ok(g),
                        Err(NoId::Wait(_)) => {
                            // All of the gang or nothing: the serials taken so far never ran, so they count as ended.
                            self.live.end(serial);
                            for x in &members {
                                self.live.end(x.serial);
                            }
                            waiting = Some(held);
                            break;
                        }
                        Err(NoId::None) => {
                            klog::event!(Error, "gx", "rdna4.job.no_vmid", pasid = pasid; "the VMID managers hold no VMID at all");
                            Err(ENOENT)
                        }
                    },
                };
                members.push(Member { member: m, ring: r, grant, serial, vm: held.ok() });
            }
        }
        if waiting.is_some() {
            // The holds drop here, outside `CardVms`' lock (each takes it).
            drop(members);
            drop(waiting);
            drop(holds);
            return Tried::Later(p);
        }
        drop(holds);
        let explicit_sync = p.sub.deps.iter().any(|d| !fence::is_signaled(d));
        let Pend { sub, regs, .. } = p;
        drop(regs);
        let hold = Arc::new(Hold { sub });
        let sub = &hold.sub;
        for (m, e) in refused.iter().enumerate() {
            if let Some(e) = e {
                klog::event!(Info, "gx", "rdna4.job_unrun", ip = sub.jobs[m].entity.ip_type, errno = *e; "a job of a guilty or ended context ends unrun");
                sub.jobs[m].scheduled.signal();
                sub.jobs[m].finished.signal_error(*e as i32);
            }
        }
        for m in no_ring {
            klog::event!(Info, "gx", "rdna4.job_no_ring", ip = sub.jobs[m].entity.ip_type; "every ring of the job's kind stopped at a fault: it ends unrun");
            sub.jobs[m].scheduled.signal();
            sub.jobs[m].finished.signal_error(ENODEV as i32);
        }
        for mut x in members {
            let j = &sub.jobs[x.member];
            j.scheduled.signal();
            let res = match x.grant {
                Ok(g) if !self.lost() => self.put_on_ring(&hold, x.member, x.ring, g, pasid, x.serial, &mut x.vm, explicit_sync, now),
                Ok(_) => Err(Fail::Unrun(ECANCELED)),
                Err(e) => Err(Fail::Unrun(e)),
            };
            if let Err(Fail::Unrun(e)) = res {
                self.live.end(x.serial);
                // A backend hold of a job that never ran goes back here, with no lock held.
                drop(x.vm.take());
                j.finished.signal_error(e as i32);
            }
        }
        Tried::Done
    }

    /// The leader's user-fence slot, zeroed (the ring writes the value into it).
    fn uf_slot(&mut self, ring: usize) -> Option<Slot> {
        let slot = self.pool(ring).get().ok()?;
        let sys = self.slot_at(ring, slot).0;
        let mut ok = false;
        self.card.with(&mut |c| ok = sys_write(c, sys, &0u64.to_le_bytes()).is_ok());
        if ok {
            Some(slot)
        } else {
            self.free_slot(ring, slot);
            None
        }
    }

    /// One member's frame on its ring.
    #[allow(clippy::too_many_arguments)] // the member's place in the gang and what the grab gave it
    fn put_on_ring(&mut self, hold: &Arc<Hold>, member: usize, ri: usize, g: Granted, pasid: u32, serial: u64, vm: &mut Option<CardVmJob>, explicit_sync: bool, now: u64) -> Result<(), Fail> {
        let j = &hold.sub.jobs[member];
        let ibs: Vec<Ib> = j.ibs.iter().map(|b| Ib { addr: b.va, len_dw: b.len_dw }).collect();
        let mem_sync = j.ibs.first().is_some_and(|b| b.flags & AMDGPU_IB_FLAG_EMIT_MEM_SYNC != 0);
        let leader = member + 1 == hold.sub.jobs.len();
        let uf = match (&hold.sub.user_fence, leader) {
            (Some(u), true) => Some((self.uf_slot(ri).ok_or(Fail::Unrun(EIO))?, u.value)),
            _ => None,
        };
        let uf_mc = uf.map(|(s, v)| (self.slot_at(ri, s).1, v));
        let job = Job { vmid: g.vmid, vm: true, ibs: &ibs, ctx: j.entity.fence_context, explicit_sync, flush: g.plan.vm_flush.then_some(g.pd), pasid: g.plan.pasid_mapping.then_some(pasid), cleaner: false, mem_sync, secure: false, user_fence: uf_mc };
        let r = &self.rings[ri];
        let mut mem = alloc::vec![r.now.fence_addr, r.now.cond_exe_addr];
        mem.extend(uf_mc.map(|u| u.0));
        let checked = jobframe::schedule(r.funcs.get(), &r.now, &job)
            .map_err(|e| format!("{e:?}"))
            .and_then(|fr| jobguard::allowed(&self.n, self.hdp, r.engine, g.vmid, job.flush, job.pasid, &mem).ok_or_else(|| format!("no list for {}", r.name)).map(|a| (fr, a)))
            .and_then(|(fr, a)| jobguard::check(r.engine, &fr.words, &a).map(|_| fr));
        let fr = match checked {
            Ok(fr) => fr,
            Err(why) => {
                klog::event!(Error, "gx", "rdna4.job.frame_refused", ring = r.name.as_str(), why = why.as_str(); "a job's frame was refused before it went out");
                if let Some((s, _)) = uf {
                    self.free_slot(ri, s);
                }
                return Err(Fail::Unrun(EINVAL));
            }
        };
        let start = r.now.wptr;
        let mut res = None;
        {
            let Inner { rings, card, mes, sdma, .. } = self;
            let r = &mut rings[ri];
            card.with(&mut |c| res = Some(r.commit(c, &mes.place, sdma, &fr.words)));
        }
        let end = match res {
            Some(Ok(end)) => end,
            Some(Err(super::sdmaq::QStop::Ring(e))) => {
                // `fits` read the room just before: a bug, and nothing was written.
                klog::event!(Error, "gx", "rdna4.job.ring_full", ring = self.rings[ri].name.as_str(), why = format!("{e:?}").as_str());
                if let Some((s, _)) = uf {
                    self.free_slot(ri, s);
                }
                return Err(Fail::Unrun(EIO));
            }
            other => {
                // A ring, slot or doorbell write that did not land: nothing can be said about the engine, the frame may
                // run. The card counts as lost, the job stays held.
                let why = format!("ring {}: a frame or its doorbell did not reach the card ({other:?})", self.rings[ri].name);
                self.grave.push(OnRing { seq: fr.seq, hold: hold.clone(), member, pasid, vmid: g.vmid, serial, tlb_seq: g.tlb_seq, uf: uf.map(|u| u.0), vm: vm.take() });
                hold.sub.jobs[member].finished.signal_error(EIO as i32);
                self.give_up(None, &why);
                return Err(Fail::Held);
            }
        };
        let r = &mut self.rings[ri];
        r.now = jobframe::RingNow { wptr: end, ..fr.after };
        if let Queue::Sdma(me) = r.queue
            && let Some(q) = self.sdma.q.get_mut(me as usize)
        {
            q.seq = fr.seq;
        }
        let meta = JobMeta { owner: Owner::Client { ctx: j.entity.ctx_id(), entity: j.entity.id() }, vmid: g.vmid, pasid };
        if let Err(e) = r.watch.submit(meta, start, end, now) {
            klog::event!(Error, "gx", "rdna4.job.watch_full", ring = r.name.as_str(), why = format!("{e:?}").as_str(); "the watch took no job beyond its credit");
        }
        if r.on.is_empty() {
            self.looked[ri].0 = now;
        }
        r.on.push_back(OnRing { seq: fr.seq, hold: hold.clone(), member, pasid, vmid: g.vmid, serial, tlb_seq: g.tlb_seq, uf: uf.map(|u| u.0), vm: vm.take() });
        klog::event!(Debug, "gx", "rdna4.job.on_ring", ring = r.name.as_str(), seq = fr.seq, vmid = g.vmid, flush = g.plan.vm_flush, pasid_entry = g.plan.pasid_mapping, start = start, end = end);
        *self.sticky.entry(j.entity.id()).or_insert(0) += 1;
        jobvm::emitted(&mut self.rt.vms.lock(), &g, pasid, ri as u32, serial);
        Ok(())
    }
}
