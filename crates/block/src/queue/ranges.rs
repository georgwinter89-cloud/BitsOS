//! Requests by arrival and by place (EL, wave 69): the elevator's queue and what a device has now. Found by id,
//! by the oldest arrival of one priority class that waited long enough, by an older request they overlap with a
//! write involved, and by the merge partners that continue a range at either end; each in O(log n), so a queue of
//! many thousand reads (bitsvol's read-ahead) costs n log n, not the walk through the whole queue per check that
//! grew cubically.
//!
//! All memory is in four vectors indexed by slot. They grow only by `try_reserve` or, for the queue behind a spin
//! lock, by `ksync::Spare` outside it (`Growable`); a slot given back is used again.

use super::treap::{ById, ByLba, Forest, NIL, UNLINKED};
use super::{Entry, Kind, class};
use alloc::vec::Vec;

/// The LBA trees: reads, writes, discards, flushes (an entry in the first two is never ordered by a read).
fn family(k: Kind) -> usize {
    match k {
        Kind::Read => 0,
        Kind::Write { .. } => 1,
        Kind::Discard => 2,
        Kind::Flush => 3,
    }
}

const READS: usize = 0;
const FLUSHES: usize = 3;

#[derive(Clone, Copy)]
struct Meta {
    /// A free slot: the next free one.
    next_free: u32,
    /// Taken into the batch a pick is building.
    mark: bool,
}

pub struct Ranges {
    es: Vec<Entry>,
    meta: Vec<Meta>,
    ids: Forest<ById>,
    lbas: Forest<ByLba>,
    /// The id trees, one per own priority class.
    id_root: [u32; 3],
    lba_root: [u32; 4],
    free: u32,
    nfree: usize,
}

impl Default for Ranges {
    fn default() -> Self {
        Self::new()
    }
}

impl Ranges {
    pub const fn new() -> Ranges {
        Ranges { es: Vec::new(), meta: Vec::new(), ids: Forest::new(), lbas: Forest::new(), id_root: [NIL; 3], lba_root: [NIL; 4], free: NIL, nfree: 0 }
    }

    pub fn len(&self) -> usize {
        self.es.len() - self.nfree
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn cap(&self) -> usize {
        self.es.capacity().min(self.meta.capacity()).min(self.ids.links.capacity()).min(self.lbas.links.capacity())
    }

    fn room(&self) -> usize {
        self.cap() - self.es.len() + self.nfree
    }

    /// Room for `n` more without allocating; false: no memory.
    pub fn try_reserve(&mut self, n: usize) -> bool {
        let more = n.saturating_sub(self.nfree);
        self.es.try_reserve(more).is_ok() && self.meta.try_reserve(more).is_ok() && self.ids.links.try_reserve(more).is_ok() && self.lbas.links.try_reserve(more).is_ok()
    }

    /// Adds `e` (its id not here yet). Allocates only without room, like `Vec::push`: callers reserve first.
    pub fn push(&mut self, e: Entry) {
        let s = if self.free != NIL {
            let s = self.free;
            self.free = self.meta[s as usize].next_free;
            self.nfree -= 1;
            self.es[s as usize] = e;
            s
        } else {
            self.es.push(e);
            self.meta.push(Meta { next_free: NIL, mark: false });
            self.ids.links.push(UNLINKED);
            self.lbas.links.push(UNLINKED);
            (self.es.len() - 1) as u32
        };
        self.meta[s as usize] = Meta { next_free: NIL, mark: false };
        self.ids.insert(&mut self.id_root[class(e.prio) as usize], &self.es, s);
        self.lbas.insert(&mut self.lba_root[family(e.kind)], &self.es, s);
    }

    pub(crate) fn slot(&self, id: u64) -> u32 {
        self.id_root.iter().map(|&r| self.ids.find(r, &self.es, (id, 0))).find(|&s| s != NIL).unwrap_or(NIL)
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        let s = self.slot(id);
        (s != NIL).then(|| self.entry(s))
    }

    pub(crate) fn entry(&self, s: u32) -> &Entry {
        &self.es[s as usize]
    }

    pub fn remove(&mut self, id: u64) -> Option<Entry> {
        let s = self.slot(id);
        (s != NIL).then(|| self.remove_slot(s))
    }

    pub(crate) fn remove_slot(&mut self, s: u32) -> Entry {
        let e = self.es[s as usize];
        self.ids.remove(&mut self.id_root[class(e.prio) as usize], &self.es, s);
        self.lbas.remove(&mut self.lba_root[family(e.kind)], &self.es, s);
        self.meta[s as usize] = Meta { next_free: self.free, mark: false };
        self.free = s;
        self.nfree += 1;
        e
    }

    pub(crate) fn mark(&mut self, s: u32, on: bool) {
        self.meta[s as usize].mark = on;
    }

    pub(crate) fn marked(&self, s: u32) -> bool {
        self.meta[s as usize].mark
    }

    /// Every entry, by arrival.
    pub fn iter(&self) -> impl Iterator<Item = &Entry> + '_ {
        let mut cur = self.id_root.map(|r| self.ids.first_where(r, &self.es, &|_| true));
        core::iter::from_fn(move || {
            let i = (0..3).filter(|&i| cur[i] != NIL).min_by_key(|&i| self.es[cur[i] as usize].id)?;
            let s = cur[i];
            cur[i] = self.ids.next_where(s, &self.es, &|_| true);
            Some(self.entry(s))
        })
    }

    /// The slots of class `c` queued at or before `t`, by arrival: the first one (`after` NIL), or the next after
    /// `after`.
    pub(crate) fn aged(&self, c: u8, t: u64, after: u32) -> u32 {
        let ok = |at: u64| at <= t;
        if after == NIL { self.ids.first_where(self.id_root[c as usize], &self.es, &ok) } else { self.ids.next_where(after, &self.es, &ok) }
    }

    /// The flushes, by arrival.
    pub(crate) fn flushes(&self, mut f: impl FnMut(u32)) {
        let all = |_: u64| true;
        let mut s = self.lbas.first_where(self.lba_root[FLUSHES], &self.es, &all);
        while s != NIL {
            f(s);
            s = self.lbas.next_where(s, &self.es, &all);
        }
    }

    /// Calls `f` for each slot here that must go before `e` by the order rule (it overlaps `e` with a write
    /// involved), until `f` says stop (true). True: stopped.
    pub(crate) fn ordering(&self, e: &Entry, mut f: impl FnMut(u32) -> bool) -> bool {
        if !e.kind.has_range() {
            return false;
        }
        let (lo, hi) = (e.lba, e.end());
        let reaches = |end: u64| end > lo;
        let fams = if e.kind.writes() { READS..FLUSHES } else { READS + 1..FLUSHES };
        for fam in fams {
            let mut s = self.lbas.first_where(self.lba_root[fam], &self.es, &reaches);
            while s != NIL && self.es[s as usize].lba < hi {
                if self.es[s as usize].orders_before(e) && f(s) {
                    return true;
                }
                s = self.lbas.next_where(s, &self.es, &reaches);
            }
        }
        false
    }

    /// Calls `f` for each slot of `e`'s family that starts at `end` or ends at `lba`: the merge partners of a
    /// batch over `lba..end` (some more that overlap `lba` are passed too).
    pub(crate) fn partners(&self, kind: Kind, lba: u64, end: u64, mut f: impl FnMut(u32)) {
        let fam = family(kind);
        let root = self.lba_root[fam];
        let mut s = self.lbas.lower_bound(root, &self.es, (end, 0));
        while s != NIL && self.es[s as usize].lba == end {
            f(s);
            s = self.lbas.next_where(s, &self.es, &|_| true);
        }
        let reaches = |e: u64| e >= lba;
        let mut s = self.lbas.first_where(root, &self.es, &reaches);
        while s != NIL && self.es[s as usize].lba <= lba {
            if self.es[s as usize].end() == lba {
                f(s);
            }
            s = self.lbas.next_where(s, &self.es, &reaches);
        }
    }
}

/// Grown by `ksync::Spare` outside the queue's lock: the slots keep their numbers (the trees link by slot).
impl ksync::spare::Growable for Ranges {
    fn empty() -> Self {
        Ranges::new()
    }
    fn used(&self) -> usize {
        self.es.len()
    }
    fn room(&self) -> usize {
        Ranges::room(self)
    }
    fn try_room(&mut self, n: usize) -> bool {
        self.es.try_reserve_exact(n).is_ok() && self.meta.try_reserve_exact(n).is_ok() && self.ids.links.try_reserve_exact(n).is_ok() && self.lbas.links.try_reserve_exact(n).is_ok()
    }
    fn must_room(&mut self, n: usize) {
        self.es.reserve_exact(n);
        self.meta.reserve_exact(n);
        self.ids.links.reserve_exact(n);
        self.lbas.links.reserve_exact(n);
    }
    fn take_all(&mut self, old: &mut Self) {
        self.es.extend(old.es.drain(..));
        self.meta.extend(old.meta.drain(..));
        self.ids.links.extend(old.ids.links.drain(..));
        self.lbas.links.extend(old.lbas.links.drain(..));
        (self.id_root, self.lba_root, self.free, self.nfree) = (old.id_root, old.lba_root, old.free, old.nfree);
        (old.id_root, old.lba_root, old.free, old.nfree) = ([NIL; 3], [NIL; 4], NIL, 0);
    }
}
