//! Wave 45, the join of FR, VM and RT: the IH hooks the job half's fences and faults come through
//! (`ihhooks::HOOKS`, the IH thread's dispatch after the reader's own handling).
//!
//! - `FenceHook`: an end-of-pipe entry of a CP ring (client GRBM_CP, source 181, counted by ring id:
//!   `gfx_v12_0_eop_irq`, gfx_v12_0.c:4875-4914) and a trap of an SDMA queue (client 10, source 49:
//!   `sdma_v7_0_process_trap_irq`, sdma_v7_0.c:1544-1580). Linux's handlers then run `amdgpu_fence_process` on the
//!   ring; here each ring's count goes up, and the job half (wave 46) reads its fences on a count that moved. An
//!   entry the reader took carries no data (the 988 end-of-pipe entries of the load trace all have zero data).
//! - `FaultHook`: a page fault of either hub (`gmc_v12_0_process_interrupt`, gmc_v12_0.c:92-180), after the
//!   reader's decode and clear: the last faults with their VMID, PASID, address and the hub's status as the reader
//!   read it (the read cleared it: nothing later can read it again), a bounded list against a card that floods, the
//!   note the job half turns into the VM's fault for its process. Two sources say read or write: the entry's
//!   DATA_WRITE (`write`, what Linux's retry path uses, gmc_v12_0.c:99-114) and the status' RW bit (what its print
//!   shows, gfxhub_v12_0.c:81-109); both are kept, and whether they agree on the card is row `vm-fault-status`'s. A fault is no hang (DECISIONS
//!   20.11.: a hang is a lost card, `hang::Hang`, raised by a job that never ends; a program's bad address is its
//!   own fault).
//!
//! Both run on the IH thread under the session's lock: no lock but their own leaf, no sleep.

use super::ihhooks::IvHook;
use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicU64, Ordering};
use ksync::SpinLock;
use rdna4_core::hub41::Kind;
use rdna4_core::ih7::Iv;
use rdna4_core::{fault12, gc12ring as rg, sdma7};

/// The faults a `FaultHook` keeps (a bound against a flood, the oldest go first).
pub const FAULTS_KEPT: usize = 64;

/// Per ring id, the end-of-pipe entries of CP rings and the traps of SDMA queues.
pub struct FenceHook {
    eops: [AtomicU64; 256],
    traps: [AtomicU64; 256],
}

impl Default for FenceHook {
    fn default() -> FenceHook {
        FenceHook { eops: core::array::from_fn(|_| AtomicU64::new(0)), traps: core::array::from_fn(|_| AtomicU64::new(0)) }
    }
}

impl FenceHook {
    /// End-of-pipe entries of the CP ring at (me, pipe, queue).
    pub fn eops(&self, me: u32, pipe: u32, queue: u32) -> u64 {
        self.eops[usize::from(rg::ring_id(me, pipe, queue))].load(Ordering::Acquire)
    }

    /// Traps of SDMA engine `i`'s queue 0.
    pub fn traps(&self, i: u32) -> u64 {
        self.traps[usize::from(sdma7::trap_ring_id(i))].load(Ordering::Acquire)
    }

    /// The (client, source) pairs to register it for.
    pub const SOURCES: [(u8, u8); 2] = [(rg::CLIENT_GRBM_CP, rg::SRC_EOP), (sdma7::CLIENT_GFX, sdma7::SRC_TRAP)];
}

impl IvHook for FenceHook {
    fn name(&self) -> &'static str {
        "fences"
    }
    fn take(&self, iv: &Iv, _: Option<&fault12::Fault>) {
        let at = usize::from(iv.ring_id);
        match (iv.client_id, iv.src_id) {
            (rg::CLIENT_GRBM_CP, rg::SRC_EOP) => self.eops[at].fetch_add(1, Ordering::AcqRel),
            (sdma7::CLIENT_GFX, sdma7::SRC_TRAP) => self.traps[at].fetch_add(1, Ordering::AcqRel),
            _ => return,
        };
    }
}

/// One page fault as the job half needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Noted {
    pub hub: Kind,
    pub vmid: u8,
    pub pasid: u16,
    pub addr: u64,
    /// The entry's DATA_WRITE.
    pub write: bool,
    /// The hub's L2_PROTECTION_FAULT_STATUS_LO32 as the reader read it (0: it held nothing or did not read).
    pub status: u32,
}

/// The last page faults of both hubs.
pub struct FaultHook {
    last: SpinLock<VecDeque<Noted>>,
    count: AtomicU64,
}

impl Default for FaultHook {
    fn default() -> FaultHook {
        FaultHook { last: SpinLock::named("amdgpu.rdna4.faults", VecDeque::new()), count: AtomicU64::new(0) }
    }
}

impl FaultHook {
    pub const SOURCES: [(u8, u8); 2] = [(fault12::CLIENT_GFX, fault12::SRC_FAULT), (fault12::CLIENT_VMC, fault12::SRC_FAULT)];

    /// Every fault taken so far.
    pub fn count(&self) -> u64 {
        self.count.load(Ordering::Acquire)
    }

    /// The kept faults, oldest first.
    pub fn noted(&self) -> alloc::vec::Vec<Noted> {
        self.last.lock().iter().copied().collect()
    }
}

impl IvHook for FaultHook {
    fn name(&self) -> &'static str {
        "faults"
    }
    fn take(&self, iv: &Iv, fault: Option<&fault12::Fault>) {
        let Some(hub) = fault12::taker(iv.client_id, iv.src_id) else { return };
        let f = fault.copied().unwrap_or_else(|| fault12::Fault::new(iv, hub, 0));
        let mut l = self.last.lock();
        if l.len() == FAULTS_KEPT {
            l.pop_front();
        }
        l.push_back(Noted { hub, vmid: f.vmid, pasid: f.pasid, addr: f.addr, write: f.write, status: f.status });
        self.count.fetch_add(1, Ordering::AcqRel);
    }
}
