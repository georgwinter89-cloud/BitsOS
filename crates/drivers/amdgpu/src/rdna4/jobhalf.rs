//! Wave 46, item JB: the RX 9070 XT's job half, what `GpuDevice::submit` and `kick` reach (item GD's backend). As the
//! 780M's (`hw::jobs`), `submit` only queues (the uAPI holds its CS locks around it) and one kernel thread,
//! `amdgpu-rdna4-jobs`, does the rest in rounds (`jobround`, `jobplace`): it reads the rings' fences when the IH
//! hooks counted an entry of theirs (and every half second while jobs run, Linux's fence fallback timer), ends
//! jobs, picks what is ready, grabs a VMID, frames the job (`jobframe::schedule`), holds the frame to its list
//! (`jobguard`), checks the ring's room, writes it and rings the doorbell. One writer per ring, so no lock lies
//! between a VMID's grab and its frame.
//!
//! Georg's rules (DECISIONS 20.11.2026): a job that does not end within Linux's timeout is a hang of the card: the
//! owner's flag (`hang::Hang::lost`: one plain line, the picture gone, the PC needs a restart), every job ends,
//! nothing recovers, nothing is switched off, and later submissions answer ENODEV. A queue that stopped at a
//! client's fault (a privileged register in its IB, an illegal opcode, the compute engine at a VM fault) ends
//! that job with ETIME and its context guilty, as Linux's immediate timeout path does (`drm_sched_fault`), and
//! takes no job again until the restart: no reset of the queue, the other rings go on (row `job-priv-ring`).
//!
//! The thread is Normal (B4): ending a job frees objects and takes the VMs' lock. It sleeps until an entry, a
//! submission or a dependency wakes it, with a look every `BUSY_NS` while jobs run and every `IDLE_NS` otherwise.

use super::jobpick::Pend;
use super::jobring::OnRing;
use super::jobround::Inner;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use drm::fence::{self, FenceCb, Waiter};
use drm::job::{SchedPriority, Submission};
use drm::uapi::AMDGPU_IB_FLAGS_SECURE;
use ksync::{Mutex, Spare, SpinLock};
use linux::errno::{EINVAL, ENODEV, ENOMEM};
use vfs::Errno;

/// How long the thread sleeps with jobs on a ring and with none.
pub const BUSY_NS: u64 = 20_000_000;
pub const IDLE_NS: u64 = 1_000_000_000;
/// How long `stop` lets the jobs on the rings end.
pub const CLOSE_US: u64 = 2_000_000;

/// What every thread may read or change.
pub struct Shared {
    pub(super) pending: SpinLock<Vec<Pend>>,
    pub(super) wake: Arc<Waiter>,
    pub(super) closing: AtomicBool,
    /// The card hung: nothing runs until the restart.
    pub lost: AtomicBool,
    /// GD's `vram_lost_counter`: VRAM is never lost without a reset, and there is none (Georg 20.11.).
    pub vram_lost: AtomicU32,
    pub rounds: AtomicU64,
    pub jobs_done: AtomicU64,
    pub faults: AtomicU64,
}

impl Shared {
    pub(super) fn new() -> Shared {
        Shared {
            pending: SpinLock::named("amdgpu.rdna4.jobs_pending", Vec::new()),
            wake: Waiter::new(),
            closing: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            vram_lost: AtomicU32::new(0),
            rounds: AtomicU64::new(0),
            jobs_done: AtomicU64::new(0),
            faults: AtomicU64::new(0),
        }
    }

    /// The queue's push, its list grown with the lock dropped (`ksync::Spare`, as `hw::jobs` grows its own: under
    /// the lock the heap cannot reclaim).
    fn queue(&self, p: Pend) -> Result<(), Errno> {
        let mut spare = Spare::new();
        loop {
            let mut q = self.pending.lock();
            // Under the lock: the thread drains after `closing` is set, so a push after its last drain would never
            // signal.
            if self.lost.load(Ordering::Acquire) || self.closing.load(Ordering::Acquire) {
                drop(q);
                p.sub.cancel(ENODEV);
                return Err(ENODEV);
            }
            if spare.fits(&mut *q, 1) {
                q.push(p);
                return Ok(());
            }
            drop(q);
            if spare.grow().is_err() {
                p.sub.cancel(ENOMEM);
                return Err(ENOMEM);
            }
        }
    }
}

/// The verdict of a round for the thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    Idle,
    Busy,
    Exit,
}

/// Jobs the card may still run: what they reach stays until a restart.
pub struct Held(pub Vec<OnRing>);

impl Held {
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub struct JobHalf<'r> {
    pub shared: Arc<Shared>,
    inner: Mutex<Inner<'r>>,
    thread: SpinLock<Option<sched::JoinHandle>>,
}

impl<'r> JobHalf<'r> {
    pub fn new(inner: Inner<'r>) -> JobHalf<'r> {
        let shared = inner.shared.clone();
        JobHalf { shared, inner: Mutex::named("amdgpu.rdna4.jobs", inner), thread: SpinLock::named("amdgpu.rdna4.jobs_thread", None) }
    }

    /// The waiter the IH hooks wake (`jobpriv::WakeHook`).
    pub fn waker(&self) -> Arc<Waiter> {
        self.shared.wake.clone()
    }

    /// `GpuDevice::submit`: queues, runs nothing. TMZ is refused (no trusted memory, and GFX 12 has no
    /// `emit_frame_cntl` to mark it), so are IBs outside Linux's bounds and an IP with no ring here.
    pub fn submit(&self, sub: Submission) -> Result<(), Errno> {
        let s = &self.shared;
        if s.lost.load(Ordering::Acquire) || s.closing.load(Ordering::Acquire) {
            sub.cancel(ENODEV);
            return Err(ENODEV);
        }
        let bad = sub.jobs.iter().any(|j| {
            let ty = crate::hw::frame::RingType::of_ip(j.entity.ip_type);
            j.ibs.iter().any(|b| b.flags & AMDGPU_IB_FLAGS_SECURE != 0) || ty.is_none_or(|t| crate::hw::frame::check_ibs(t, &j.ibs).is_err())
        });
        if bad || sub.jobs.is_empty() {
            klog::event!(Debug, "gx", "rdna4.job_refused", jobs = sub.jobs.len(); "a secure IB, an IB outside Linux's bounds or an IP without a ring");
            sub.cancel(EINVAL);
            return Err(EINVAL);
        }
        let mut regs = Vec::new();
        if regs.try_reserve_exact(sub.deps.len()).is_err() {
            sub.cancel(ENOMEM);
            return Err(ENOMEM);
        }
        let wake: Arc<dyn FenceCb> = s.wake.clone();
        for d in &sub.deps {
            if let Some(r) = fence::add_callback(d, wake.clone()) {
                regs.push(r);
            }
        }
        let prio = sub.jobs.iter().map(|j| j.entity.priority).max().unwrap_or(SchedPriority::Normal);
        s.queue(Pend { sub, prio, regs, later: false, rings: Vec::new() })
    }

    /// `GpuDevice::kick`: the CS dropped its locks.
    pub fn kick(&self) {
        self.shared.wake.call();
    }

    /// One pass of the thread (the tests run it themselves).
    pub fn round(&self) -> Round {
        self.shared.rounds.fetch_add(1, Ordering::Relaxed);
        self.inner.lock().round()
    }

    /// The inner state, for the tests and the tool's look.
    pub fn with_inner<R>(&self, f: impl FnOnce(&mut Inner<'r>) -> R) -> R {
        f(&mut self.inner.lock())
    }

    /// Ends the job half: nothing new, what is queued ends unrun, what is on the rings gets `CLOSE_US`; what the
    /// card may still run comes back.
    pub fn stop(&self) -> Held {
        self.shared.closing.store(true, Ordering::Release);
        self.kick();
        let t = self.thread.lock().take();
        match t {
            Some(t) => {
                if !t.join_timeout(CLOSE_US.saturating_mul(1000).saturating_add(IDLE_NS)) {
                    klog::event!(Error, "gx", "rdna4.jobs_thread_stuck"; "the job thread did not end: its jobs stay held");
                }
            }
            // No thread (the tests): one round, then what is still on a ring is abandoned at once (their clock
            // does not run by itself).
            None => {
                if self.round() != Round::Exit {
                    self.inner.lock().abandon();
                }
            }
        }
        match self.inner.lock_timeout(1_000_000_000) {
            Some(mut g) => Held(core::mem::take(&mut g.grave)),
            None => Held(Vec::new()),
        }
    }

    /// Lines for the tool: each ring and what went wrong.
    pub fn describe(&self) -> Vec<String> {
        match self.inner.lock_timeout(1_000_000_000) {
            Some(g) => g.describe(),
            None => alloc::vec![String::from("jobs: the job thread holds its state (busy)")],
        }
    }
}

impl JobHalf<'static> {
    /// The thread, on the card (wave 47's boot calls it; the tests run rounds themselves).
    pub fn spawn(self: &Arc<Self>) -> Result<(), String> {
        let me = self.clone();
        let t = sched::spawn("amdgpu-rdna4-jobs", sched::Class::Normal, move || me.thread_main()).map_err(|e| format!("the job thread: {e:?}"))?;
        *self.thread.lock() = Some(t);
        Ok(())
    }

    fn thread_main(&self) {
        klog::event!(Debug, "gx", "rdna4.jobs_thread_up");
        loop {
            let nap = match self.round() {
                Round::Exit => break,
                Round::Busy => BUSY_NS,
                Round::Idle => IDLE_NS,
            };
            self.shared.wake.sleep(nap);
        }
        klog::event!(Debug, "gx", "rdna4.jobs_thread_end");
    }
}
