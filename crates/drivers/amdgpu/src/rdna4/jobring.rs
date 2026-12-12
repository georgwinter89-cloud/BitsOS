//! Wave 46, item JB: one of the card's six job rings as the job half keeps it: the five kernel queues MES mapped
//! and SDMA0's queue 0, each with Linux's ring state (`ring->wptr`, `fence_drv.sync_seq`, `current_ctx`: what
//! `jobframe::schedule` reads and advances), the jobs on it in fence order, and its watch (Linux's job timeout,
//! `amdgpu_fmt::watch::RingWatch`, over the count of jobs ended).
//!
//! A frame goes out only when it fits: a CP ring is 2048 dwords with a 64-bit write pointer that never wraps and
//! a 32-bit read pointer (`cpring::get_rptr`), and a frame written over dwords the engine has not read would run
//! garbage on a card with no watchdog. Linux has no such check (its guarantee is the credit of two jobs, 1024
//! dwords each, and `num_fences_mask`); the job half keeps both the credit (the watch's `max_in_flight`) and the
//! check. SDMA's queue checks its own room (`sdmaq::Queue::submit` over `amdgpu_fmt::ring::Ring`).

use super::cardvm::CardVmJob;
use super::cpring;
use super::host::Card;
use super::jobguard::Engine;
use super::meskq::KernelQueue;
use super::mesring::Place;
use super::ringops::{self, RING_DW};
use super::sdmaq::{self, QStop};
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::sync::Arc;
use amdgpu_fmt::gfx12::frame::Gfx12Funcs;
use amdgpu_fmt::jobframe::{RingFuncs, RingNow};
use amdgpu_fmt::ring::Kind;
use amdgpu_fmt::sdma7::frame::Sdma7Funcs;
use amdgpu_fmt::watch::{QueueReset, RingCfg, RingId, RingWatch};
use amdgpu_fmt::wb::Slot;
use drm::job::Submission;

/// Linux 7.3.1's job timeout for gfx, compute, SDMA and video alike (amdgpu_device.c:3581-3583, the module
/// parameter's default "2000", amdgpu_drv.c:362). `TimeoutClass::linux_us` keeps the 780M's measured values.
pub const TIMEOUT_US: u64 = 2_000_000;
/// `amdgpu_sched_hw_submission` (amdgpu_drv.c:178): jobs in flight per ring.
pub const CREDIT: u64 = 2;

/// A submission whose jobs went on rings: kept, with what it holds alive, until its last job ended.
pub struct Hold {
    pub sub: Submission,
}

/// A job on a ring, not yet ended.
pub struct OnRing {
    /// The job fence's number (32 bits, `amdgpu_fence_emit`).
    pub seq: u32,
    pub hold: Arc<Hold>,
    pub member: usize,
    pub pasid: u32,
    pub vmid: u8,
    /// The job's place on the job half's own timeline: the fence its VMID's grab waits for (`ids12::Fence::seq`).
    pub serial: u64,
    /// `amdgpu_vm_tlb_seq` when the job flushed: tables unlinked up to it go back once it ended.
    pub tlb_seq: u64,
    /// The write-back slot its ring writes the user fence into.
    pub uf: Option<Slot>,
    /// The backend's hold on the job's VM (`cardvm::CardGpuVm::job`): it drops at the job's end and gives back what
    /// the VM's tables no longer reach; a job held after a hang keeps it, so nothing it may still reach goes back.
    /// Taken at the job's end.
    pub vm: Option<CardVmJob>,
}

/// A ring's frame functions.
#[derive(Clone, Copy, Debug)]
pub enum Funcs {
    Cp(Gfx12Funcs),
    Sdma(Sdma7Funcs),
}

impl Funcs {
    pub fn get(&self) -> &dyn RingFuncs {
        match self {
            Funcs::Cp(f) => f,
            Funcs::Sdma(f) => f,
        }
    }
}

/// Which queue a ring is.
#[derive(Clone, Copy, Debug)]
pub enum Queue {
    Cp(KernelQueue),
    /// SDMA engine `me`'s queue 0 (the queue itself lives in the SDMA block's `Up`).
    Sdma(u32),
}

pub struct JobRing {
    pub name: String,
    pub queue: Queue,
    pub engine: Engine,
    pub funcs: Funcs,
    pub now: RingNow,
    /// The fence slot's last value.
    pub signalled: u32,
    pub on: VecDeque<OnRing>,
    pub watch: RingWatch,
    /// Why the ring takes no more jobs (its queue stopped at a fault of a job): until the next restart.
    pub dead: Option<String>,
    /// The fence hook's end-of-pipe or trap count and the CP fault hook's counts last looked at.
    pub entries: u64,
    /// Why the last look could not read the ring's fence slot or read pointer (logged once, named in a hang).
    pub unread: Option<String>,
    pub faults: [u64; 3],
}

/// The free dwords of a CP ring whose engine read up to `rptr` (32 bits) while the write pointer is `wptr`. A
/// read pointer that names more in flight than the ring holds is garbage: no room.
pub fn free_dw(wptr: u64, rptr: u64) -> u64 {
    let used = u64::from((wptr as u32).wrapping_sub(rptr as u32));
    RING_DW.saturating_sub(used)
}

/// A job whose fence number is `seq` has ended once the slot holds `slot` (32 bits, compared as
/// `amdgpu_fence_process` does over the wrapping sequence).
pub fn ended(slot: u32, seq: u32) -> bool {
    (slot.wrapping_sub(seq) as i32) >= 0
}

/// The watch of a ring of this card: Linux's 2 s, the credit of two jobs, no reset of any kind (Georg 20.11.:
/// a hang needs a restart).
pub fn watch_cfg(name: &str, kind: Kind, start: u64) -> RingCfg {
    RingCfg { name: String::from(name), kind, size_dw: RING_DW, start, fence_start: 0, max_in_flight: CREDIT, timeout_us: TIMEOUT_US, kill_waves: false, queue: QueueReset::None }
}

impl JobRing {
    pub fn new(name: String, queue: Queue, engine: Engine, funcs: Funcs, now: RingNow, id: u32) -> Option<JobRing> {
        let kind = match funcs {
            Funcs::Cp(_) => Kind::Gfx,
            Funcs::Sdma(f) => Kind::Sdma { burst_nop: f.burst_nop },
        };
        let watch = RingWatch::new(RingId(id), watch_cfg(&name, kind, now.wptr))?;
        Some(JobRing { name, queue, engine, funcs, now, signalled: now.sync_seq, on: VecDeque::new(), watch, dead: None, entries: 0, unread: None, faults: [0; 3] })
    }

    /// Room for `need` dwords now, judged by the read pointer the engine wrote back. With no job on the ring it has
    /// read everything, whatever its last write-back said (nothing waits on an idle ring's poll).
    pub fn room(&self, card: &mut dyn Card, mes: &Place, sdma: &mut super::sdmastage::Up, need: u64) -> bool {
        match self.queue {
            Queue::Cp(q) => {
                if self.on.is_empty() {
                    return need <= RING_DW;
                }
                cpring::get_rptr(card, mes.slot_sys(q.slots.rptr)).is_some_and(|r| need <= free_dw(self.now.wptr, r))
            }
            // `amdgpu_fmt::ring::Ring::begin`'s rule, which the queue's submit applies: one fetch unit stays free.
            Queue::Sdma(me) => {
                let (place, a) = (sdma.place, Kind::Sdma { burst_nop: false }.ring_align_dw());
                let Some(q) = sdma.q.get_mut(me as usize) else { return false };
                let need = need.next_multiple_of(a);
                if self.on.is_empty() {
                    return need <= RING_DW - a;
                }
                let Ok(hw) = q.read_rptr(card, &place) else { return false };
                let used = q.wptr().wrapping_sub(q.kind().ptr_from_hw(hw));
                used <= RING_DW && need <= RING_DW - a - used.min(RING_DW - a)
            }
        }
    }

    /// The read pointer for the watch, as the hardware gives it.
    pub fn rptr_hw(&self, card: &mut dyn Card, mes: &Place, sdma: &mut super::sdmastage::Up) -> Result<u64, QStop> {
        match self.queue {
            Queue::Cp(q) => {
                let at = mes.slot_sys(q.slots.rptr);
                cpring::get_rptr(card, at).ok_or(QStop::Mem { at })
            }
            Queue::Sdma(me) => {
                let place = sdma.place;
                sdma.q.get_mut(me as usize).ok_or(QStop::Mem { at: 0 })?.read_rptr(card, &place)
            }
        }
    }

    /// The fence slot now.
    pub fn fence(&self, card: &mut dyn Card, mes: &Place, sdma: &super::sdmastage::Up) -> Result<u32, QStop> {
        match self.queue {
            Queue::Cp(q) => sdmaq::sys_read32(card, mes.slot_sys(q.slots.fence)),
            Queue::Sdma(me) => sdma.q.get(me as usize).ok_or(QStop::Mem { at: 0 })?.read_fence(card, &sdma.place),
        }
    }

    /// The frame onto the ring and its doorbell: the new write pointer. A CP frame that does not fit is refused
    /// before a dword is written (`Full`).
    pub fn commit(&mut self, card: &mut dyn Card, mes: &Place, sdma: &mut super::sdmastage::Up, words: &[u32]) -> Result<u64, QStop> {
        match self.queue {
            Queue::Cp(q) => {
                if !self.room(card, mes, sdma, words.len() as u64) {
                    return Err(QStop::Ring(amdgpu_fmt::ring::RingError::Full { need: words.len() as u64, free: 0 }));
                }
                ringops::commit(card, mes, &q, self.now.wptr, words)
            }
            Queue::Sdma(me) => {
                let place = sdma.place;
                let q = sdma.q.get_mut(me as usize).ok_or(QStop::Mem { at: 0 })?;
                q.read_rptr(card, &place)?;
                q.submit(card, &place, words)?;
                Ok(q.wptr())
            }
        }
    }
}
