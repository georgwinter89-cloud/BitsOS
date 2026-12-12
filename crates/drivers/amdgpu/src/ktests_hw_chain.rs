//! GX-8b: the fake chain as the job half sees it, and how a test makes its lock look taken (`gx hw.chain_busy`, a
//! holder of `amdgpu.psp_live` in a jam). GX-9a: its full reset. Out of `ktests_hw` so that file does not grow.

use crate::hw::chain::{Chain, ChainOwner, Reinit};
use crate::ktests_hw_reset::{FakeReset, Shared};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

/// How the chain's lock answers the job half's looks. Only the job thread looks while a test has these set.
#[derive(Default)]
pub(crate) struct ChainKnobs {
    /// This many looks find the lock taken...
    pub(crate) busy: AtomicU32,
    /// ...after this many have passed (a gang's later member: its first frame got the lock).
    pub(crate) pass: AtomicU32,
}

impl ChainKnobs {
    /// Whether this look finds the lock taken; counts the look down.
    fn taken(&self) -> bool {
        let pass = self.pass.load(Ordering::Acquire);
        if pass > 0 {
            self.pass.store(pass - 1, Ordering::Release);
            return false;
        }
        let busy = self.busy.load(Ordering::Acquire);
        if busy > 0 {
            self.busy.store(busy - 1, Ordering::Release);
        }
        busy > 0
    }
}

pub(crate) struct FakeChain(pub(crate) Shared, pub(crate) Arc<ChainKnobs>, pub(crate) Arc<FakeReset>);

impl Chain for FakeChain {
    fn with(&self, f: &mut dyn FnMut(&mut dyn ChainOwner)) -> bool {
        if self.1.taken() {
            return false;
        }
        let mut o = self.0.lock();
        f(&mut **o);
        true
    }
    fn suspend_gc(&self, lines: &mut Vec<String>) -> bool {
        self.2.suspend(&self.0, lines)
    }
    fn mode2_reset(&self, lines: &mut Vec<String>) -> Option<bool> {
        self.2.mode2(&self.0, lines)
    }
    fn reinit_gc(&self, lines: &mut Vec<String>) -> Option<Reinit> {
        self.2.reinit(&self.0, lines)
    }
    fn reset_abandoned(&self, gone: bool) {
        self.2.knobs.abandoned.store(gone, Ordering::Release);
    }
    fn proven_halted(&self) {
        self.2.knobs.proven.fetch_add(1, Ordering::AcqRel);
    }
}
