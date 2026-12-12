//! The kept pool behind reserved listeners (W67 MR: bitsmcp's, `TCP_BITSOS_RESERVE`; NW-4 had it for the
//! kernel's MCP listener): TCP sockets with their buffers, made while memory was there, reused by reserved
//! listeners and never handed back to the heap below what they want. Each card's socket table holds back slots
//! for them (`slots.rs`, `Inner::admits`), so a heap and a table that programs emptied still leave the reserved
//! listener 3 connections side by side (Georg's K3b decision). What the pool does not cover: the accepted
//! socket's file, its fd slot and the serving thread are the program's own allocations (they wait for the OOM
//! killer like any other); bitsmcp is protected from the killer itself (`oom_score_adj` -1000).

use super::slots::Sockets;
use super::{iface, tcp, Stack, NO_MEMORY};
use crate::NetError;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use ksync::SpinLock;
use smoltcp::iface::SocketHandle;
use smoltcp::socket::tcp as stcp;

/// The pool and its counts (one per stack).
pub(crate) struct Pool {
    /// Idle TCP sockets with their buffers.
    pub(super) list: SpinLock<Vec<stcp::Socket<'static>>>,
    /// Kept sockets made so far (in the pool, listening, or carrying a connection).
    made: AtomicUsize,
    /// Idle kept sockets the pool holds at most per card: what every reserved listener wants (its listening
    /// sockets plus its spares). Beyond it a returning socket is freed (a burst of connections does not pin
    /// memory for good).
    want: AtomicUsize,
    /// Idle spares the pool keeps ready per card (`RESERVE_MIN` per reserved listener): made while memory is
    /// there (at a reserved `listen_prog`, topped up every round), so the listening sockets an accept used are
    /// refilled from the pool even when the heap is empty.
    spare: AtomicUsize,
    /// Spares being made right now (claimed under `list`'s lock).
    pending: AtomicUsize,
    /// The last top-up ran out of memory (logged once per change).
    short: AtomicBool,
    /// Kept sockets taken again from the pool (this stack's share of `net.kept_reused`).
    reused: AtomicU64,
    /// Kept sockets given back after their connection or listener ended.
    returned: AtomicU64,
}

impl Pool {
    pub(crate) fn new() -> Self {
        Pool {
            list: SpinLock::named("net.kept", Vec::new()),
            made: AtomicUsize::new(0),
            want: AtomicUsize::new(0),
            spare: AtomicUsize::new(0),
            pending: AtomicUsize::new(0),
            short: AtomicBool::new(false),
            reused: AtomicU64::new(0),
            returned: AtomicU64::new(0),
        }
    }
}

klog::counter!(KEPT_REUSED, "net.kept_reused");
klog::counter!(KEPT_MADE, "net.kept_made");
klog::counter!(KEPT_FREED, "net.kept_freed");
klog::counter!(KEPT_NOT_TCP, "net.kept_not_tcp");

/// The kept pool's numbers (net_info, ktests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeptInfo {
    /// Idle sockets in the pool.
    pub idle: usize,
    /// Made in total and not freed (idle + listening + carrying a connection).
    pub made: usize,
    /// Idle sockets the pool keeps at most.
    pub cap: usize,
    /// Idle spares the pool keeps ready (topped up while memory is there).
    pub spare: usize,
    /// Taken again from the pool so far.
    pub reused: u64,
    /// Given back after their connection (or listener) ended, so far.
    pub returned: u64,
}

impl Stack {
    /// A socket for a reserved listener: one from the kept pool (its spares, or one a closed connection gave
    /// back), else a new one (made with memory asked for, `NoMemory` when there is none: the spares are made
    /// while memory is there, `top_up_kept`, so that this rarely happens). `background` (the poll round): an
    /// empty pool asks the heap only after `bg_alloc_open`'s pause, as every other background allocation does;
    /// without it a listener short of sockets asked the heap every round of a jam (20 µs apart).
    pub(crate) fn take_kept(&self, background: bool) -> Result<stcp::Socket<'static>, NetError> {
        if let Some(s) = self.kept.list.lock().pop() {
            KEPT_REUSED.inc();
            self.kept.reused.fetch_add(1, Ordering::Relaxed);
            return Ok(s);
        }
        if background && !self.bg_alloc_open() {
            return Err(NetError::NoMemory);
        }
        let s = tcp::new_socket(self, tcp::LISTEN_RX, tcp::LISTEN_TX);
        if background {
            self.bg_alloc_done(s.is_ok());
        }
        let s = s?;
        self.kept.made.fetch_add(1, Ordering::AcqRel);
        KEPT_MADE.inc();
        Ok(s)
    }

    /// Takes a socket out of a card's table: a kept one goes back to the pool (`give_back`), any other is freed.
    /// Every removal site goes through here, so none forgets the pool (`made` stays exact). Short (the card's
    /// lock is held).
    pub(crate) fn release(&self, sockets: &mut Sockets, handle: SocketHandle, kept: bool) {
        let s = sockets.remove(handle, kept);
        if !kept {
            return;
        }
        match s {
            smoltcp::socket::Socket::Tcp(t) => self.give_back(t),
            // Every kept socket is made as TCP (`take_kept`, `top_up_kept`); the table's type cannot say so.
            _ => {
                self.kept.made.fetch_sub(1, Ordering::AcqRel);
                KEPT_NOT_TCP.inc();
                klog::event!(Error, "net", "kept.not_tcp"; "a kept slot held a socket that is not TCP; freed, not pooled");
            }
        }
    }

    /// A kept socket whose connection ended (or whose listener went): back into the pool, or freed when the pool
    /// already holds what every reserved listener wants on every card. Short (the card's lock may be held).
    pub(crate) fn give_back(&self, mut s: stcp::Socket<'static>) {
        self.kept.returned.fetch_add(1, Ordering::Relaxed);
        // Its old connection must never answer again: an abort only changes state here (the socket is out of
        // every socket set, nothing is sent); `listen` resets it fully when it is taken.
        s.abort();
        let cap = self.kept_cap();
        let mut p = self.kept.list.lock();
        // Never beyond the pool's room (`kept_room` makes it for the cap with no lock held): a push that grew
        // the pool here would ask for pages under two spin locks.
        if p.len() < cap.min(p.capacity()) {
            p.push(s);
            return;
        }
        drop(p);
        self.kept.made.fetch_sub(1, Ordering::AcqRel);
        KEPT_FREED.inc();
        drop(s);
    }

    /// Frees idle kept sockets beyond the cap (a reserved listener went).
    pub(crate) fn trim_kept(&self) {
        let cap = self.kept_cap();
        // The list for what goes is made before the lock (`split_off` made it under it: eight sockets are more
        // than a page).
        let mut extra: Vec<stcp::Socket<'static>> = Vec::new();
        loop {
            let mut p = self.kept.list.lock();
            let n = p.len().saturating_sub(cap);
            if n <= extra.capacity() {
                let at = p.len() - n;
                extra.extend(p.drain(at..));
                break;
            }
            drop(p);
            extra.reserve_exact(n);
        }
        self.kept.made.fetch_sub(extra.len(), Ordering::AcqRel);
        KEPT_FREED.add(extra.len() as u64);
        drop(extra);
    }

    /// Makes idle spares until the pool holds `Pool::spare` per card (the poll thread every round, and
    /// a reserved `listen_prog` before it returns). Allocates nothing when the pool is full (a quiet round stays
    /// allocation-free) and stops at the first buffer the heap refuses (R2; the next round tries again). Returns
    /// whether the pool is full afterwards.
    pub(crate) fn top_up_kept(&self, background: bool) -> bool {
        let per_card = self.kept.spare.load(Ordering::Acquire);
        if per_card == 0 {
            self.kept.short.store(false, Ordering::Release);
            return true;
        }
        let target = per_card.saturating_mul(self.ifaces.lock().len().max(1));
        self.kept_room();
        let mut made = 0usize;
        let full = loop {
            {
                // A slot is claimed under the pool's lock, so the poll thread and a reserved `listen_prog` topping up
                // at once never make more than the target together.
                let p = self.kept.list.lock();
                if p.len() + self.kept.pending.load(Ordering::Acquire) >= target {
                    break true;
                }
                self.kept.pending.fetch_add(1, Ordering::AcqRel);
            }
            // Made outside the pool's lock (the allocation may take long; `take_kept` must not wait for it).
            let s = if background && !self.bg_alloc_open() {
                Err(NetError::NoMemory)
            } else {
                let s = tcp::new_socket(self, tcp::LISTEN_RX, tcp::LISTEN_TX);
                if background {
                    self.bg_alloc_done(s.is_ok());
                }
                s
            };
            let mut p = self.kept.list.lock();
            self.kept.pending.fetch_sub(1, Ordering::AcqRel);
            match s {
                // (Without room in the pool, which `kept_room` found no memory for, the spare goes again.)
                Ok(s) if p.len() < p.capacity() => {
                    self.kept.made.fetch_add(1, Ordering::AcqRel);
                    KEPT_MADE.inc();
                    p.push(s);
                    made += 1;
                }
                r => {
                    drop(p);
                    drop(r);
                    break false;
                }
            }
        };
        if self.kept.short.swap(!full, Ordering::AcqRel) != !full {
            let idle = self.kept.list.lock().len();
            if full {
                klog::event!(Info, "net", "kept.spares_back", idle = idle, target = target, made = made);
            } else {
                klog::event!(Warn, "net", "kept.spares_short", idle = idle, target = target, made = made;
                    "no memory for the MCP reserve's spares; listening sockets refill from what is idle; retried after a growing pause (up to 250 ms)");
            }
        }
        full
    }

    /// The pool's list gets its room for the cap (it rises with a reserved listener or a card) with the lock
    /// dropped, so `give_back` and the top-up never grow it under `net.kept`, which `give_back` takes under a
    /// card's lock: eight sockets are more than a page. Nothing is allocated when the room is there (every
    /// round asks). Without memory the pool keeps the room it has.
    fn kept_room(&self) {
        let mut spare = ksync::Spare::new();
        loop {
            let cap = self.kept_cap();
            let mut p = self.kept.list.lock();
            let more = cap.saturating_sub(p.len());
            if spare.fits(&mut *p, more) {
                return;
            }
            drop(p);
            if spare.grow().is_err() {
                NO_MEMORY.inc();
                return;
            }
        }
    }

    /// Kept sockets one card may carry at most while the pool is all there is (`Pool::want`).
    pub(crate) fn kept_per_card(&self) -> usize {
        self.kept.want.load(Ordering::Acquire)
    }

    fn kept_cap(&self) -> usize {
        let cards = self.ifaces.lock().len().max(1);
        self.kept.want.load(Ordering::Acquire).saturating_mul(cards)
    }

    pub fn kept_info(&self) -> KeptInfo {
        let cards = self.ifaces.lock().len().max(1);
        KeptInfo {
            idle: self.kept.list.lock().len(),
            made: self.kept.made.load(Ordering::Acquire),
            cap: self.kept_cap(),
            spare: self.kept.spare.load(Ordering::Acquire).saturating_mul(cards),
            reused: self.kept.reused.load(Ordering::Relaxed),
            returned: self.kept.returned.load(Ordering::Relaxed),
        }
    }

    /// A reserved listener comes (`on`) or goes (`per_card`: its listening sockets per card, `iface::listen_per_card`):
    /// the pool's cap and spare target per card follow it.
    pub(crate) fn kept_reserve(&self, per_card: usize, on: bool) {
        let want = per_card.saturating_add(iface::RESERVE_MIN);
        if on {
            self.kept.want.fetch_add(want, Ordering::AcqRel);
            self.kept.spare.fetch_add(iface::RESERVE_MIN, Ordering::AcqRel);
            self.kept_room();
        } else {
            self.kept.want.fetch_sub(want, Ordering::AcqRel);
            self.kept.spare.fetch_sub(iface::RESERVE_MIN, Ordering::AcqRel);
            self.trim_kept();
        }
    }

}
