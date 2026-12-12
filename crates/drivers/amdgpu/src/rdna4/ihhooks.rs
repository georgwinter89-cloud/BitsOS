//! Wave 45, item RT: hooks for the IH entries the card's reader takes, filled by later waves (the fences of the
//! job half, the page faults, the copy engines' traps). Linux's dispatch hands an entry to the handler registered
//! for its (client, source) (`amdgpu_irq_dispatch`, amdgpu_irq.c:468-540), which decodes the ring id itself:
//! `gfx_v12_0_eop_irq` (gfx_v12_0.c:4875: me, pipe and queue out of the ring id), `sdma_v7_0_process_trap_irq`
//! (sdma_v7_0.c:1544: queue in the low nibble, instance in the high one), `gmc_v12_0_process_interrupt`
//! (gmc_v12_0.c:92). Here a hook gets every entry of its source that the session's reader took, after the reader's
//! own handling (`ihring::Reader::process_with`): a page fault after its decode and clear, with that decode (the
//! hub's status the reader read and cleared, which no later read can see again: Linux's handler prints it, a hook
//! keeps it), an end-of-pipe or trap entry after its ring id was checked and counted. Entries the reader refused, the thermal sources (the taker's
//! own) and sources no block registered at the reader never reach a hook: a hook for a new source needs its
//! `Reader::register` too.
//!
//! The table lies outside the session (the reader is plain data the measurement copies). The IH thread keeps a
//! copy and takes a new one only when a registration changed it (`Cached::refresh`, before it takes the
//! session's lock), so no lock is taken under the session's. A hook runs on the IH thread under the session's
//! lock: it must not take that lock, must not sleep, and is up to one stage late while a stage holds the session
//! (section 7 row `thm-stage-delay`). Entries a stage reads itself (the rungs, `sdmaih::read`) reach no hook.

use crate::devs::Key;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use ksync::Mutex;
use rdna4_core::fault12::Fault;
use rdna4_core::ih7::Iv;

/// A taker of one source's entries.
pub trait IvHook: Send + Sync {
    fn name(&self) -> &'static str;
    /// `fault`: the reader's decode of a page fault (the hub's status in it), None for every other entry.
    fn take(&self, iv: &Iv, fault: Option<&Fault>);
}

/// One card's hooks, per (client, source).
#[derive(Clone, Default)]
pub struct Hooks {
    list: Vec<((u8, u8), Arc<dyn IvHook>)>,
}

impl Hooks {
    pub fn add(&mut self, client: u8, src: u8, hook: Arc<dyn IvHook>) {
        self.list.push(((client, src), hook));
    }

    /// Hands `iv` to every hook of its source; how many took it.
    pub fn take(&self, iv: &Iv, fault: Option<&Fault>) -> usize {
        let mut n = 0;
        for (_, h) in self.list.iter().filter(|(k, _)| *k == (iv.client_id, iv.src_id)) {
            h.take(iv, fault);
            n += 1;
        }
        n
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The hooks' names per source, for the boot's answer (`cardboot::answer`).
    pub fn names(&self) -> Vec<(u8, u8, &'static str)> {
        self.list.iter().map(|((c, s), h)| (*c, *s, h.name())).collect()
    }
}

/// Every card's hooks, and a count of the registrations so far.
pub struct Table {
    cards: Mutex<Vec<(Key, Hooks)>>,
    changes: AtomicU64,
}

impl Table {
    pub const fn new(name: &'static str) -> Table {
        Table { cards: Mutex::named(name, Vec::new()), changes: AtomicU64::new(0) }
    }

    /// From now on `hook` takes the entries of (client, source) the card's reader takes.
    pub fn register(&self, key: Key, client: u8, src: u8, hook: Arc<dyn IvHook>) {
        let mut cards = self.cards.lock();
        match cards.iter_mut().find(|(k, _)| *k == key) {
            Some((_, h)) => h.add(client, src, hook),
            None => {
                let mut h = Hooks::default();
                h.add(client, src, hook);
                cards.push((key, h));
            }
        }
        self.changes.fetch_add(1, Ordering::AcqRel);
    }

    pub fn of(&self, key: Key) -> Hooks {
        self.cards.lock().iter().find(|(k, _)| *k == key).map(|(_, h)| h.clone()).unwrap_or_default()
    }
}

/// The kernel's table: the IH thread of each card reads it.
pub static HOOKS: Table = Table::new("amdgpu.rdna4.hooks");

/// The IH thread's copy of its card's hooks.
pub struct Cached {
    key: Key,
    seen: Option<u64>,
    pub hooks: Hooks,
}

impl Cached {
    pub fn new(key: Key) -> Cached {
        Cached { key, seen: None, hooks: Hooks::default() }
    }

    /// A new copy when a registration came since the last (with no other lock held). True when it changed.
    pub fn refresh(&mut self, t: &Table) -> bool {
        let now = t.changes.load(Ordering::Acquire);
        if self.seen == Some(now) {
            return false;
        }
        self.hooks = t.of(self.key);
        self.seen = Some(now);
        true
    }
}
