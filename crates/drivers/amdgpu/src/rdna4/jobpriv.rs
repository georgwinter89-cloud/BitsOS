//! Wave 46, item JB: the job half's own IH hooks (`ihhooks::HOOKS`, beside RT's `jobih` fences and faults).
//!
//! - `PrivHook`: the command processor's three faults of a kernel ring (client GRBM_CP: bad opcode 183,
//!   privileged register 184, privileged instruction 185), counted per ring id as `gfx_v12_0_handle_priv_fault`
//!   (gfx_v12_0.c:5092-5131) finds the ring before it faults the ring's scheduler (`drm_sched_fault`,
//!   sched_main.c:237: the timeout handler at once). The session's reader registered the three sources already
//!   (`ringih::register`); this hook takes them after the reader's own handling.
//! - `WakeHook`: wakes the job thread after an entry of a source the job half reads (fences, traps, faults, the
//!   three above), registered after the counting hooks so a woken thread finds the count moved.
//!
//! Both run on the IH thread under the session's lock: atomics only, no lock, no sleep.

use super::ihhooks::IvHook;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use drm::fence::{FenceCb, Waiter};
use rdna4_core::fault12;
use rdna4_core::gc12ring as rg;
use rdna4_core::ih7::Iv;

/// The three sources in the order `PrivHook` counts them.
pub const SOURCES: [(u8, u8); 3] = [(rg::CLIENT_GRBM_CP, rg::SRC_BAD_OPCODE), (rg::CLIENT_GRBM_CP, rg::SRC_PRIV_REG), (rg::CLIENT_GRBM_CP, rg::SRC_PRIV_INSTR)];
/// Linux's words for them (gfx_v12_0.c:5104-5131).
pub const WORDS: [&str; 3] = ["Illegal opcode in command stream", "Illegal register access in command stream", "Illegal instruction in command stream"];

/// Per ring id and source, the CP's fault entries.
pub struct PrivHook {
    counts: Vec<AtomicU64>,
}

impl Default for PrivHook {
    fn default() -> PrivHook {
        PrivHook { counts: (0..256 * SOURCES.len()).map(|_| AtomicU64::new(0)).collect() }
    }
}

impl PrivHook {
    /// The entries of source `k` (`SOURCES`' index) for the CP ring at (me, pipe, queue).
    pub fn count(&self, k: usize, me: u32, pipe: u32, queue: u32) -> u64 {
        self.counts[k * 256 + usize::from(rg::ring_id(me, pipe, queue))].load(Ordering::Acquire)
    }
}

impl IvHook for PrivHook {
    fn name(&self) -> &'static str {
        "cp faults"
    }
    fn take(&self, iv: &Iv, _: Option<&fault12::Fault>) {
        if let Some(k) = SOURCES.iter().position(|s| *s == (iv.client_id, iv.src_id)) {
            self.counts[k * 256 + usize::from(iv.ring_id)].fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// Wakes the job thread.
pub struct WakeHook(pub Arc<Waiter>);

impl IvHook for WakeHook {
    fn name(&self) -> &'static str {
        "job thread"
    }
    fn take(&self, _: &Iv, _: Option<&fault12::Fault>) {
        self.0.call();
    }
}

/// Every source the job thread is woken for: RT's fence and fault hooks' and `SOURCES`.
pub fn wake_sources() -> Vec<(u8, u8)> {
    let mut v = Vec::new();
    v.extend_from_slice(&super::jobih::FenceHook::SOURCES);
    v.extend_from_slice(&super::jobih::FaultHook::SOURCES);
    v.extend_from_slice(&SOURCES);
    v
}
