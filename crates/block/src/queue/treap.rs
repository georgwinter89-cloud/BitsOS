//! A treap over the slots of a `Ranges` (EL, wave 69): each slot's links live in a vector indexed by the slot, so
//! the trees grow only where the vectors were made large enough beforehand (outside the queue's spin lock), and
//! no node is ever allocated under it. Every node also holds a summary of its subtree (`Order::join` of its
//! entries' `Order::val`), so a search can skip whole subtrees: the oldest arrival in a subtree of the id order,
//! the furthest end in one of the LBA order (an interval tree).
//!
//! The priority of a node is a hash of its entry's id: insert, remove and the searches cost O(log n) expected.
//! Rotations keep parent links, so nothing walks recursively (kernel stack).

use super::Entry;
use alloc::vec::Vec;
use core::marker::PhantomData;

pub(crate) const NIL: u32 = u32::MAX;

#[derive(Clone, Copy)]
pub(crate) struct Link {
    l: u32,
    r: u32,
    p: u32,
    /// `Order::join` over the subtree.
    sum: u64,
}

pub(crate) const UNLINKED: Link = Link { l: NIL, r: NIL, p: NIL, sum: 0 };

/// How one kind of tree orders its entries and what it sums up per subtree.
pub(crate) trait Order {
    fn key(e: &Entry) -> (u64, u64);
    fn val(e: &Entry) -> u64;
    fn join(a: u64, b: u64) -> u64;
}

/// By arrival (id); a subtree knows its oldest queue time.
pub(crate) struct ById;

impl Order for ById {
    fn key(e: &Entry) -> (u64, u64) {
        (e.id, 0)
    }
    fn val(e: &Entry) -> u64 {
        e.at_ns
    }
    fn join(a: u64, b: u64) -> u64 {
        a.min(b)
    }
}

/// By start block (flushes have none: by arrival); a subtree knows its furthest end.
pub(crate) struct ByLba;

impl Order for ByLba {
    fn key(e: &Entry) -> (u64, u64) {
        if e.kind.has_range() { (e.lba, e.id) } else { (0, e.id) }
    }
    fn val(e: &Entry) -> u64 {
        e.end()
    }
    fn join(a: u64, b: u64) -> u64 {
        a.max(b)
    }
}

/// splitmix64: ids that follow each other get unrelated priorities.
fn pri(e: &Entry) -> u64 {
    let mut z = e.id.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The links of every tree of one order, by slot (several roots share it: a slot is in one of them at a time).
pub(crate) struct Forest<O> {
    pub(crate) links: Vec<Link>,
    order: PhantomData<O>,
}

impl<O: Order> Forest<O> {
    pub(crate) const fn new() -> Self {
        Forest { links: Vec::new(), order: PhantomData }
    }

    fn at(&self, s: u32) -> &Link {
        &self.links[s as usize]
    }

    fn at_mut(&mut self, s: u32) -> &mut Link {
        &mut self.links[s as usize]
    }

    fn resum(&mut self, es: &[Entry], s: u32) {
        let Link { l, r, .. } = *self.at(s);
        let mut sum = O::val(&es[s as usize]);
        if l != NIL {
            sum = O::join(sum, self.at(l).sum);
        }
        if r != NIL {
            sum = O::join(sum, self.at(r).sum);
        }
        self.at_mut(s).sum = sum;
    }

    /// Lifts `x` above its parent.
    fn rotate_up(&mut self, root: &mut u32, es: &[Entry], x: u32) {
        let p = self.at(x).p;
        let g = self.at(p).p;
        if self.at(p).l == x {
            let b = self.at(x).r;
            self.at_mut(p).l = b;
            if b != NIL {
                self.at_mut(b).p = p;
            }
            self.at_mut(x).r = p;
        } else {
            let b = self.at(x).l;
            self.at_mut(p).r = b;
            if b != NIL {
                self.at_mut(b).p = p;
            }
            self.at_mut(x).l = p;
        }
        self.at_mut(p).p = x;
        self.at_mut(x).p = g;
        if g == NIL {
            *root = x;
        } else if self.at(g).l == p {
            self.at_mut(g).l = x;
        } else {
            self.at_mut(g).r = x;
        }
        self.resum(es, p);
        self.resum(es, x);
    }

    /// Links slot `s` (its entry in `es`) into the tree at `root`.
    pub(crate) fn insert(&mut self, root: &mut u32, es: &[Entry], s: u32) {
        let e = &es[s as usize];
        let (k, v) = (O::key(e), O::val(e));
        *self.at_mut(s) = Link { l: NIL, r: NIL, p: NIL, sum: v };
        if *root == NIL {
            *root = s;
            return;
        }
        let mut n = *root;
        loop {
            let sum = O::join(self.at(n).sum, v);
            self.at_mut(n).sum = sum;
            let left = k < O::key(&es[n as usize]);
            let next = if left { self.at(n).l } else { self.at(n).r };
            if next == NIL {
                if left {
                    self.at_mut(n).l = s;
                } else {
                    self.at_mut(n).r = s;
                }
                self.at_mut(s).p = n;
                break;
            }
            n = next;
        }
        let ps = pri(e);
        while self.at(s).p != NIL && ps > pri(&es[self.at(s).p as usize]) {
            self.rotate_up(root, es, s);
        }
    }

    /// Unlinks slot `s` from the tree at `root`.
    pub(crate) fn remove(&mut self, root: &mut u32, es: &[Entry], s: u32) {
        loop {
            let Link { l, r, .. } = *self.at(s);
            if l == NIL || r == NIL {
                break;
            }
            let up = if pri(&es[l as usize]) > pri(&es[r as usize]) { l } else { r };
            self.rotate_up(root, es, up);
        }
        let Link { l, r, p, .. } = *self.at(s);
        let c = if l != NIL { l } else { r };
        if c != NIL {
            self.at_mut(c).p = p;
        }
        if p == NIL {
            *root = c;
        } else if self.at(p).l == s {
            self.at_mut(p).l = c;
        } else {
            self.at_mut(p).r = c;
        }
        let mut n = p;
        while n != NIL {
            self.resum(es, n);
            n = self.at(n).p;
        }
        *self.at_mut(s) = UNLINKED;
    }

    /// The slot whose key is `k`.
    pub(crate) fn find(&self, root: u32, es: &[Entry], k: (u64, u64)) -> u32 {
        let mut n = root;
        while n != NIL {
            let nk = O::key(&es[n as usize]);
            if k == nk {
                return n;
            }
            n = if k < nk { self.at(n).l } else { self.at(n).r };
        }
        NIL
    }

    /// The first slot whose key is at least `k`.
    pub(crate) fn lower_bound(&self, root: u32, es: &[Entry], k: (u64, u64)) -> u32 {
        let (mut n, mut best) = (root, NIL);
        while n != NIL {
            if O::key(&es[n as usize]) >= k {
                best = n;
                n = self.at(n).l;
            } else {
                n = self.at(n).r;
            }
        }
        best
    }

    /// The first slot in key order of the subtree at `n` whose own value passes `ok`. `ok` must pass a subtree's
    /// summary exactly when it passes one of its values (`v <= t` for a minimum, `v > t` for a maximum).
    pub(crate) fn first_where(&self, mut n: u32, es: &[Entry], ok: &impl Fn(u64) -> bool) -> u32 {
        if n == NIL || !ok(self.at(n).sum) {
            return NIL;
        }
        loop {
            let Link { l, r, .. } = *self.at(n);
            if l != NIL && ok(self.at(l).sum) {
                n = l;
            } else if ok(O::val(&es[n as usize])) {
                return n;
            } else if r == NIL {
                return NIL;
            } else {
                n = r;
            }
        }
    }

    /// The next slot after `s` in key order whose own value passes `ok` (as `first_where`).
    pub(crate) fn next_where(&self, s: u32, es: &[Entry], ok: &impl Fn(u64) -> bool) -> u32 {
        let x = self.first_where(self.at(s).r, es, ok);
        if x != NIL {
            return x;
        }
        let (mut c, mut p) = (s, self.at(s).p);
        while p != NIL {
            if self.at(p).l == c {
                if ok(O::val(&es[p as usize])) {
                    return p;
                }
                let x = self.first_where(self.at(p).r, es, ok);
                if x != NIL {
                    return x;
                }
            }
            c = p;
            p = self.at(p).p;
        }
        NIL
    }
}
