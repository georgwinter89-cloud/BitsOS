//! A disk's queued and in-flight requests by id (EL, wave 69): found by a binary search, taken out by leaving a
//! hole that the next push or the holes' growth past half the list closes in place. A walk per lookup made a read
//! of many thousand frames quadratic. Ids arrive almost in order (taken just before the queue lock), so a push
//! lands at or near the end.

use super::Req;
use alloc::sync::Arc;
use alloc::vec::Vec;

#[derive(Default)]
pub(super) struct Reqs {
    v: Vec<(u64, Option<Arc<Req>>)>,
    holes: usize,
}

impl Reqs {
    pub(super) const fn new() -> Reqs {
        Reqs { v: Vec::new(), holes: 0 }
    }

    pub(super) fn len(&self) -> usize {
        self.v.len() - self.holes
    }

    fn close_holes(&mut self) {
        self.v.retain(|(_, r)| r.is_some());
        self.holes = 0;
    }

    /// Room for `n` more without allocating; false: no memory.
    pub(super) fn try_reserve(&mut self, n: usize) -> bool {
        self.v.try_reserve(n.saturating_sub(self.holes)).is_ok()
    }

    /// Adds `r` by its id. Allocates only without room, like `Vec::push`: callers reserve first.
    pub(super) fn push(&mut self, r: Arc<Req>) {
        if self.v.len() == self.v.capacity() && self.holes > 0 {
            self.close_holes();
        }
        let at = self.v.partition_point(|(id, _)| *id < r.id);
        self.v.insert(at, (r.id, Some(r)));
    }

    fn at(&self, id: u64) -> Option<usize> {
        self.v.binary_search_by_key(&id, |(i, _)| *i).ok()
    }

    pub(super) fn get(&self, id: u64) -> Option<&Arc<Req>> {
        self.v[self.at(id)?].1.as_ref()
    }

    pub(super) fn remove(&mut self, id: u64) -> Option<Arc<Req>> {
        let i = self.at(id)?;
        let r = self.v[i].1.take()?;
        self.holes += 1;
        if self.holes * 2 > self.v.len() {
            self.close_holes();
        }
        Some(r)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Arc<Req>> + '_ {
        self.v.iter().filter_map(|(_, r)| r.as_ref())
    }
}

/// Grown by `ksync::Spare` outside the queue's lock (`Disk::submit_via`).
impl ksync::spare::Growable for Reqs {
    fn empty() -> Self {
        Reqs::new()
    }
    fn used(&self) -> usize {
        self.v.len()
    }
    fn room(&self) -> usize {
        self.v.capacity() - self.v.len() + self.holes
    }
    fn try_room(&mut self, n: usize) -> bool {
        self.v.try_reserve_exact(n).is_ok()
    }
    fn must_room(&mut self, n: usize) {
        self.v.reserve_exact(n);
    }
    fn take_all(&mut self, old: &mut Self) {
        self.v.extend(old.v.drain(..).filter(|(_, r)| r.is_some()));
        old.holes = 0;
    }
}
