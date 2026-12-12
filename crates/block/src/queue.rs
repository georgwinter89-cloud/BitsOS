//! The request queue of one disk, as plain logic (host-tested): which pending requests the device gets next.
//!
//! - **Priority with aging (B4):** Interactive > Normal > Background. A request moves one class up for every
//!   `age_ns` it waited, so after `2 x age_ns` a Background request competes as Interactive; inside a class
//!   the oldest goes first. Nothing starves: a request's wait is bounded by `2 x age_ns` plus the requests
//!   that are older than it.
//! - **Order where it matters:** a request never overtakes an older one it overlaps when either writes
//!   (write/read, read/write, write/write, discards count as writes): the older one goes first. That keeps the
//!   answer of two overlapping requests the one their order gives, whatever their priorities. The older one
//!   then inherits the class of the request that waits for it (the device is told that priority).
//! - **Merging:** the chosen request takes along pending requests of the same kind that continue it at either
//!   end (front and back merges, repeated), while the whole stays within the device's `max_blocks`
//!   (`BlockInfo::max_blocks_per_request`, max_sectors). FUA writes merge only with FUA writes, a write with
//!   a flush before it never merges, discards merge up to `max_discard_blocks`, and every pending flush is
//!   answered by one device flush. A merge never takes a request past an older overlapping one (the rule above).
//! - **Cost (EL, wave 69):** the queue and what the device has are indexed (`Ranges`: by arrival per class with
//!   the oldest queue time per subtree, by place with the furthest end per subtree), so a pick, a lookup and an
//!   order check cost O(log n) and many thousand queued reads O(n log n); a walk through the queue per check made
//!   bitsvol's read-ahead of about 12 000 pages hang release 201 on the Mini-PC.
//!
//! Linux: blk-mq's merge rules (block/blk-merge.c `blk_rq_merge_ok`, `blk_try_merge`: back and front merge,
//! REQ_NOMERGE_FLAGS for flushes/FUA) and mq-deadline's FIFO expiry (block/mq-deadline.c) as the aging idea.

mod ranges;
mod treap;
#[cfg(test)]
mod model_tests;

pub use ranges::Ranges;
use treap::NIL;

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// FS-13: requests of Interactive or Normal priority queued on any disk now (not yet given to a device). The
/// preload pauses while one waits (`block::prio::foreground_waiting`).
#[cfg(not(test))]
static FOREGROUND_QUEUED: AtomicU64 = AtomicU64::new(0);

// Host tests run in parallel threads, each with its own elevators: one count per test thread.
#[cfg(test)]
std::thread_local! {
    static FOREGROUND_QUEUED: AtomicU64 = const { AtomicU64::new(0) };
}

#[cfg(not(test))]
fn counter<R>(f: impl FnOnce(&AtomicU64) -> R) -> R {
    f(&FOREGROUND_QUEUED)
}

#[cfg(test)]
fn counter<R>(f: impl FnOnce(&AtomicU64) -> R) -> R {
    FOREGROUND_QUEUED.with(|c| f(c))
}

pub fn foreground_queued() -> u64 {
    counter(|c| c.load(Ordering::Acquire))
}

fn note_queued(e: &Entry, up: bool) {
    if e.prio == IoPriority::Background {
        return;
    }
    counter(|c| {
        if up {
            c.fetch_add(1, Ordering::AcqRel);
        } else {
            let mut n = c.load(Ordering::Acquire);
            while n > 0 {
                match c.compare_exchange_weak(n, n - 1, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => break,
                    Err(now) => n = now,
                }
            }
        }
    });
}
use devmodel::block::IoPriority;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Read,
    /// `fua`: durable when it completes; `preflush`: the device cache is flushed first ("flush with data").
    Write { fua: bool, preflush: bool },
    Discard,
    Flush,
}

impl Kind {
    /// Changes data on the medium (ordering and the write-refusal hook).
    pub fn writes(self) -> bool {
        matches!(self, Kind::Write { .. } | Kind::Discard)
    }
    fn has_range(self) -> bool {
        !matches!(self, Kind::Flush)
    }
    fn merges_with(self, o: Kind) -> bool {
        match (self, o) {
            (Kind::Read, Kind::Read) | (Kind::Discard, Kind::Discard) => true,
            (Kind::Write { fua: a, preflush: false }, Kind::Write { fua: b, preflush: false }) => a == b,
            _ => false,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Read => "read",
            Kind::Write { fua: false, preflush: false } => "write",
            Kind::Write { fua: true, preflush: false } => "write-fua",
            Kind::Write { fua: _, preflush: true } => "write-preflush",
            Kind::Discard => "discard",
            Kind::Flush => "flush",
        }
    }
}

/// One pending request. `id`s grow with arrival (the queue keeps arrival order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: u64,
    pub kind: Kind,
    pub lba: u64,
    pub blocks: u64,
    pub prio: IoPriority,
    /// When it was queued (ns, the caller's clock).
    pub at_ns: u64,
}

impl Entry {
    fn end(&self) -> u64 {
        self.lba.saturating_add(self.blocks)
    }
    fn overlaps(&self, o: &Entry) -> bool {
        self.kind.has_range() && o.kind.has_range() && self.lba < o.end() && o.lba < self.end()
    }
    /// `self` (older) must go before `o` (younger).
    fn orders_before(&self, o: &Entry) -> bool {
        self.overlaps(o) && (self.kind.writes() || o.kind.writes())
    }
}

/// BL-2: whether `e` must wait for one of `busy` (older requests at the device) by the order rule.
pub fn held_by(busy: &Ranges, e: &Entry) -> bool {
    busy.ordering(e, |_| true)
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Largest merged read/write in blocks (at least 1).
    pub max_blocks: u64,
    pub max_discard_blocks: u64,
    /// Waiting this long moves a request one class up.
    pub age_ns: u64,
}

/// What the device gets next: `members` in LBA order (flushes: arrival order), together `blocks` from `lba`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    pub kind: Kind,
    pub lba: u64,
    pub blocks: u64,
    /// The best effective priority of the members (what the device is told).
    pub prio: IoPriority,
    pub members: Vec<Entry>,
    /// The chosen request was served above its own class because it had waited (aging).
    pub aged: bool,
}

pub(crate) fn class(p: IoPriority) -> u8 {
    match p {
        IoPriority::Interactive => 0,
        IoPriority::Normal => 1,
        IoPriority::Background => 2,
    }
}

fn prio_of(c: u8) -> IoPriority {
    match c {
        0 => IoPriority::Interactive,
        1 => IoPriority::Normal,
        _ => IoPriority::Background,
    }
}

/// The class a request competes in now: its own, one up per `age_ns` waited.
pub fn effective(e: &Entry, now_ns: u64, age_ns: u64) -> u8 {
    let waited = now_ns.saturating_sub(e.at_ns);
    let up = waited.checked_div(age_ns.max(1)).unwrap_or(0);
    class(e.prio).saturating_sub(up.min(2) as u8)
}

#[derive(Default)]
pub struct Elevator {
    /// The queued requests (EL: by arrival, by class and age, by place).
    q: Ranges,
    /// Host tests: the next this many picks find no memory.
    #[cfg(test)]
    pub(crate) oom_picks: u32,
}

impl Drop for Elevator {
    fn drop(&mut self) {
        for e in self.q.iter() {
            note_queued(e, false);
        }
    }
}

impl Elevator {
    pub const fn new() -> Elevator {
        Elevator {
            q: Ranges::new(),
            #[cfg(test)]
            oom_picks: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.q.len()
    }

    pub fn is_empty(&self) -> bool {
        self.q.is_empty()
    }

    /// Under the queue's lock: whether `push` has room for one more now; false: drop the lock, `spare.grow()`,
    /// lock and ask again (`Disk::submit_via`: the queue is not grown under the spin lock).
    pub fn fits(&mut self, spare: &mut ksync::Spare<Ranges>) -> bool {
        spare.fits(&mut self.q, 1)
    }

    /// Queues `e` (ids are taken before the queue lock, so two submitters may arrive swapped by a few nanoseconds:
    /// the order is the ids'). Err: no memory for the slot.
    pub fn push(&mut self, e: Entry) -> Result<(), Entry> {
        if !self.q.try_reserve(1) {
            return Err(e);
        }
        note_queued(&e, true);
        self.q.push(e);
        Ok(())
    }

    /// Takes a request back out (cancelled before the device got it).
    pub fn remove(&mut self, id: u64) -> Option<Entry> {
        let e = self.q.remove(id)?;
        note_queued(&e, false);
        Some(e)
    }

    fn take(&mut self, s: u32) -> Entry {
        let e = self.q.remove_slot(s);
        note_queued(&e, false);
        e
    }

    /// The pending entries in arrival order (tests, the stop).
    pub fn entries(&self) -> impl Iterator<Item = &Entry> + '_ {
        self.q.iter()
    }

    /// BL-2 fix: the class request `id` competes in now (None: not queued).
    pub fn class_of(&self, id: u64, now_ns: u64, age_ns: u64) -> Option<u8> {
        self.q.get(id).map(|e| effective(e, now_ns, age_ns))
    }

    /// BL-2 fix: the best class among the requests that can go now beside `busy` (what `pick_with` serves next;
    /// an older request the best one waits for inherits it). None: nothing can go.
    pub fn best_class(&self, now_ns: u64, age_ns: u64, busy: &Ranges) -> Option<u8> {
        self.best(now_ns, age_ns, busy).map(|(c, _)| c)
    }

    /// The request that goes first by class and arrival among those `busy` does not hold: (its class now, its
    /// slot). Class by class from the best, the oldest arrival of each own class that waited long enough for it.
    fn best(&self, now_ns: u64, age_ns: u64, busy: &Ranges) -> Option<(u8, u32)> {
        let step = age_ns.max(1);
        for want in 0..3u8 {
            let mut best = NIL;
            for own in want..3u8 {
                // `effective` is `want` or better once the request waited `up` steps: queued at or before `t`.
                let up = u64::from(own - want);
                let t = match up.checked_mul(step) {
                    Some(0) => u64::MAX,
                    Some(w) if w <= now_ns => now_ns - w,
                    _ => continue,
                };
                let mut s = self.q.aged(own, t, NIL);
                while s != NIL {
                    let e = self.q.entry(s);
                    if best != NIL && self.q.entry(best).id < e.id {
                        break;
                    }
                    if !held_by(busy, e) {
                        best = s;
                        break;
                    }
                    s = self.q.aged(own, t, s);
                }
            }
            if best != NIL {
                return Some((want, best));
            }
        }
        None
    }

    /// The oldest queued request that must go before `e` (older, overlapping, a write involved).
    fn oldest_before(&self, e: &Entry) -> u32 {
        let mut first = NIL;
        self.q.ordering(e, |s| {
            let o = self.q.entry(s);
            if o.id < e.id && (first == NIL || o.id < self.q.entry(first).id) {
                first = s;
            }
            false
        });
        first
    }

    /// Chooses the next batch and takes its members out of the queue. None: the queue is empty.
    /// `Some(Err(e))`: no memory for the batch's working lists; the chosen request `e` is taken out anyway
    /// (the caller fails it with ENOMEM), so every call makes progress and a dispatcher never spins on a
    /// queue it cannot serve.
    pub fn pick(&mut self, now_ns: u64, lim: &Limits) -> Option<Result<Batch, Entry>> {
        self.pick_with(now_ns, lim, &Ranges::new(), &|_| true)
    }

    /// BL-2: `pick` beside what the device has now (`busy`, older than everything queued): a request one of them
    /// orders before waits (the order rule across a device's slots), and so does every merge candidate it holds
    /// back. `accept` is asked about the chosen request before anything is taken: false leaves the queue as it
    /// was (a dispatcher that only takes reads into frames beside its first batch). None: nothing can go now.
    pub fn pick_with(&mut self, now_ns: u64, lim: &Limits, busy: &Ranges, accept: &dyn Fn(&Entry) -> bool) -> Option<Result<Batch, Entry>> {
        let age = lim.age_ns;
        // The class of the best request: one it waits for inherits it (the device hears this priority).
        let (wanted, mut c) = self.best(now_ns, age, busy)?;
        // An older request it overlaps (with a write involved) goes first; the oldest such, repeatedly.
        loop {
            let o = self.oldest_before(self.q.entry(c));
            if o == NIL {
                break;
            }
            c = o;
        }
        let head = *self.q.entry(c);
        if held_by(busy, &head) || !accept(&head) {
            return None;
        }
        let aged = effective(&head, now_ns, age) < class(head.prio);
        #[cfg(test)]
        let oom = self.oom_picks > 0 && {
            self.oom_picks -= 1;
            true
        };
        #[cfg(not(test))]
        let oom = false;
        let mut take: Vec<u32> = Vec::new();
        if oom || take.try_reserve(1).is_err() {
            return Some(Err(self.take(c)));
        }
        take.push(c);
        self.q.mark(c, true);
        let (mut lba, mut end) = (head.lba, head.end());
        if head.kind == Kind::Flush {
            let q = &self.q;
            q.flushes(|s| {
                if s != c && take.try_reserve(1).is_ok() {
                    take.push(s);
                }
            });
        } else {
            let limit = if head.kind == Kind::Discard { lim.max_discard_blocks } else { lim.max_blocks }.max(1);
            loop {
                // The oldest request that continues the batch at either end.
                let mut found = NIL;
                self.q.partners(head.kind, lba, end, |s| {
                    let e = self.q.entry(s);
                    if self.q.marked(s)
                        || !e.kind.merges_with(head.kind)
                        || (found != NIL && self.q.entry(found).id < e.id)
                        || !(e.lba == end || e.end() == lba)
                        || !(end - lba).checked_add(e.blocks).is_some_and(|n| n <= limit)
                    {
                        return;
                    }
                    // Not past an older overlapping request that stays behind, nor one at the device.
                    if !self.q.ordering(e, |o| self.q.entry(o).id < e.id && !self.q.marked(o)) && !held_by(busy, e) {
                        found = s;
                    }
                });
                if found == NIL || take.try_reserve(1).is_err() {
                    break;
                }
                let e = *self.q.entry(found);
                if e.lba == end {
                    end = e.end();
                } else {
                    lba = e.lba;
                }
                take.push(found);
                self.q.mark(found, true);
            }
        }
        let mut members: Vec<Entry> = Vec::new();
        if members.try_reserve_exact(take.len()).is_err() {
            for &s in &take {
                self.q.mark(s, false);
            }
            return Some(Err(self.take(c)));
        }
        members.extend(take.iter().map(|&s| *self.q.entry(s)));
        if head.kind != Kind::Flush {
            members.sort_by_key(|e| e.lba);
        }
        let best = members.iter().map(|e| effective(e, now_ns, age)).min().unwrap_or(class(head.prio)).min(wanted);
        for &s in &take {
            self.take(s);
        }
        let blocks = if head.kind == Kind::Flush { 0 } else { end - lba };
        Some(Ok(Batch { kind: head.kind, lba: if head.kind == Kind::Flush { 0 } else { lba }, blocks, prio: prio_of(best), members, aged }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use IoPriority::*;

    const AGE: u64 = 100;
    fn lim(max: u64) -> Limits {
        Limits { max_blocks: max, max_discard_blocks: 1 << 20, age_ns: AGE }
    }
    fn e(id: u64, kind: Kind, lba: u64, blocks: u64, prio: IoPriority, at: u64) -> Entry {
        Entry { id, kind, lba, blocks, prio, at_ns: at }
    }
    const W: Kind = Kind::Write { fua: false, preflush: false };
    const WF: Kind = Kind::Write { fua: true, preflush: false };
    const WP: Kind = Kind::Write { fua: false, preflush: true };
    const R: Kind = Kind::Read;

    /// `pick` where memory never runs out.
    fn pk(q: &mut Elevator, now: u64, l: &Limits) -> Option<Batch> {
        q.pick(now, l).map(|r| r.expect("no memory in a host test"))
    }

    /// What a device has now.
    fn at_device(es: &[Entry]) -> Ranges {
        let mut r = Ranges::new();
        assert!(r.try_reserve(es.len()));
        for x in es {
            r.push(*x);
        }
        r
    }

    fn ids(b: &Batch) -> Vec<u64> {
        b.members.iter().map(|m| m.id).collect()
    }

    #[test]
    fn adjacent_requests_merge_front_and_back_in_lba_order() {
        let mut q = Elevator::new();
        q.push(e(1, R, 10, 2, Normal, 0)).unwrap();
        q.push(e(2, R, 12, 3, Normal, 0)).unwrap(); // back
        q.push(e(3, R, 6, 4, Normal, 0)).unwrap(); // front
        q.push(e(4, R, 30, 1, Normal, 0)).unwrap(); // not adjacent
        let b = pk(&mut q,0, &lim(64)).unwrap();
        assert_eq!((b.kind, b.lba, b.blocks), (R, 6, 9));
        assert_eq!(ids(&b), [3, 1, 2]);
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [4]);
        assert!(pk(&mut q,0, &lim(64)).is_none());
    }

    #[test]
    fn merging_stops_at_max_blocks() {
        let mut q = Elevator::new();
        for i in 0..10 {
            q.push(e(i + 1, R, i * 8, 8, Normal, 0)).unwrap();
        }
        let mut sizes = Vec::new();
        while let Some(b) = pk(&mut q,0, &lim(32)) {
            assert!(b.blocks <= 32);
            sizes.push(b.blocks);
        }
        assert_eq!(sizes, [32, 32, 16]);
        // A single request above the limit still goes (the device splits), alone.
        q.push(e(20, R, 0, 100, Normal, 0)).unwrap();
        q.push(e(21, R, 100, 1, Normal, 0)).unwrap();
        assert_eq!(ids(&pk(&mut q,0, &lim(32)).unwrap()), [20]);
    }

    #[test]
    fn kinds_and_flags_decide_what_merges() {
        let mut q = Elevator::new();
        q.push(e(1, W, 0, 1, Normal, 0)).unwrap();
        q.push(e(2, R, 1, 1, Normal, 0)).unwrap();
        q.push(e(3, WF, 1, 1, Normal, 0)).unwrap();
        q.push(e(4, WP, 1, 1, Normal, 0)).unwrap();
        q.push(e(5, W, 1, 1, Normal, 0)).unwrap();
        let b = pk(&mut q,0, &lim(64)).unwrap();
        // 1 + 5 merge only if nothing older overlapping 5 with a write stays behind: 3 (FUA write at 1) is older
        // than 5 and overlaps it, so 5 must wait for 3.
        assert_eq!(ids(&b), [1]);
        let b = pk(&mut q,0, &lim(64)).unwrap();
        assert_eq!(ids(&b), [2]); // read at 1 (oldest now)
        let b = pk(&mut q,0, &lim(64)).unwrap();
        assert_eq!(ids(&b), [3]);
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [4]);
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [5]);
        // FUA with FUA merges; preflush never.
        q.push(e(6, WF, 0, 1, Normal, 0)).unwrap();
        q.push(e(7, WF, 1, 1, Normal, 0)).unwrap();
        q.push(e(8, WP, 2, 1, Normal, 0)).unwrap();
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [6, 7]);
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [8]);
    }

    #[test]
    fn discards_merge_and_flushes_coalesce() {
        let mut q = Elevator::new();
        q.push(e(1, Kind::Discard, 0, 1000, Background, 0)).unwrap();
        q.push(e(2, Kind::Flush, 0, 0, Normal, 0)).unwrap();
        q.push(e(3, Kind::Discard, 1000, 1000, Background, 0)).unwrap();
        q.push(e(4, Kind::Flush, 0, 0, Normal, 0)).unwrap();
        let b = pk(&mut q,0, &lim(8)).unwrap();
        assert_eq!((b.kind, ids(&b)), (Kind::Flush, alloc::vec![2, 4]));
        let b = pk(&mut q,0, &lim(8)).unwrap();
        assert_eq!((b.kind, b.lba, b.blocks, ids(&b)), (Kind::Discard, 0, 2000, alloc::vec![1, 3]));
    }

    #[test]
    fn priority_then_arrival() {
        let mut q = Elevator::new();
        q.push(e(1, R, 100, 1, Background, 0)).unwrap();
        q.push(e(2, R, 200, 1, Normal, 0)).unwrap();
        q.push(e(3, R, 300, 1, Interactive, 0)).unwrap();
        q.push(e(4, R, 400, 1, Normal, 0)).unwrap();
        q.push(e(5, R, 500, 1, Interactive, 0)).unwrap();
        let order: Vec<u64> = core::iter::from_fn(|| pk(&mut q,10, &lim(64))).map(|b| b.members[0].id).collect();
        assert_eq!(order, [3, 5, 2, 4, 1]);
    }

    #[test]
    fn aging_lifts_a_waiting_background_request() {
        let mut q = Elevator::new();
        q.push(e(1, R, 100, 1, Background, 0)).unwrap();
        q.push(e(2, R, 200, 1, Normal, 150)).unwrap();
        // At 150: the background request waited 150 (one class up = Normal) and is older: it goes first.
        let b = pk(&mut q,150, &lim(64)).unwrap();
        assert_eq!(ids(&b), [1]);
        assert!(b.aged);
        assert_eq!(b.prio, Normal);
        // The Normal one (queued at 150) has waited 900 by 1050: it competes as Interactive and is the oldest.
        q.push(e(3, R, 100, 1, Background, 1000)).unwrap();
        q.push(e(4, R, 300, 1, Interactive, 1050)).unwrap();
        assert_eq!(ids(&pk(&mut q,1050, &lim(64)).unwrap()), [2]);
        // A fresh Interactive request beats a Background one that waited less than one step.
        assert_eq!(ids(&pk(&mut q,1050, &lim(64)).unwrap()), [4]);
        // ... but after two steps the old one goes before newer Interactive ones.
        q.push(e(5, R, 400, 1, Interactive, 1250)).unwrap();
        assert_eq!(ids(&pk(&mut q,1250, &lim(64)).unwrap()), [3]);
        assert_eq!(ids(&pk(&mut q,1250, &lim(64)).unwrap()), [5]);
    }

    #[test]
    fn nothing_starves_under_a_stream_of_interactive_requests() {
        // One Interactive request arrives per time unit forever; the device serves one per unit. The
        // background request must be served within 2 x AGE plus the requests older than it.
        let mut q = Elevator::new();
        q.push(e(1, R, 0, 1, Background, 0)).unwrap();
        let mut served_at = None;
        for (id, now) in (2..).zip(0..10 * AGE) {
            q.push(e(id, R, 1000 + id * 10, 1, Interactive, now)).unwrap();
            let b = pk(&mut q,now, &lim(64)).unwrap();
            if b.members.iter().any(|m| m.id == 1) {
                served_at = Some(now);
                break;
            }
        }
        let t = served_at.expect("the background request starved");
        assert!(t <= 2 * AGE + 1, "served at {t}");
    }

    #[test]
    fn overlapping_requests_keep_their_order_across_priorities() {
        let mut q = Elevator::new();
        q.push(e(1, W, 10, 4, Background, 0)).unwrap();
        q.push(e(2, R, 12, 1, Interactive, 0)).unwrap(); // reads what 1 writes: after 1
        q.push(e(3, R, 50, 1, Interactive, 0)).unwrap(); // independent
        q.push(e(4, W, 13, 1, Interactive, 0)).unwrap(); // write after the read 2 and the write 1
        // The Interactive read 2 is the best, but it waits for the Background write 1, which therefore goes
        // first (it inherits 2's priority), then 2, then 3, then 4 (behind 1 and 2).
        let first = pk(&mut q,0, &lim(64)).unwrap();
        assert_eq!((ids(&first), first.prio), (alloc::vec![1], Interactive));
        let order: Vec<Vec<u64>> = core::iter::from_fn(|| pk(&mut q,0, &lim(64))).map(|b| ids(&b)).collect();
        assert_eq!(order, [alloc::vec![2], alloc::vec![3], alloc::vec![4]]);
        // Reads among themselves do not order.
        q.push(e(5, R, 10, 4, Background, 0)).unwrap();
        q.push(e(6, R, 12, 1, Interactive, 0)).unwrap();
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [6]);
    }

    #[test]
    fn a_merge_does_not_jump_an_older_overlapping_write() {
        let mut q = Elevator::new();
        q.push(e(1, R, 0, 4, Interactive, 0)).unwrap();
        q.push(e(2, W, 4, 4, Background, 0)).unwrap();
        q.push(e(3, R, 4, 4, Interactive, 0)).unwrap(); // continues 1 but must wait for the write 2
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [1]);
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [2]);
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [3]);
    }

    #[test]
    fn no_memory_takes_the_chosen_request_out() {
        let mut q = Elevator::new();
        q.push(e(1, R, 0, 1, Normal, 0)).unwrap();
        q.push(e(2, R, 1, 1, Normal, 0)).unwrap();
        q.push(e(3, R, 50, 1, Interactive, 0)).unwrap();
        q.oom_picks = 1;
        // The best request goes out as the failed one (progress, no spin); the rest is served normally.
        assert_eq!(q.pick(0, &lim(64)).map(|r| r.err().map(|x| x.id)), Some(Some(3)));
        assert_eq!(q.entries().map(|x| x.id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(ids(&pk(&mut q, 0, &lim(64)).unwrap()), [1, 2]);
        assert!(q.pick(0, &lim(64)).is_none());
    }

    #[test]
    fn remove_takes_a_request_back() {
        let mut q = Elevator::new();
        q.push(e(1, R, 0, 1, Normal, 0)).unwrap();
        q.push(e(2, R, 1, 1, Normal, 0)).unwrap();
        assert!(q.remove(1).is_some());
        assert!(q.remove(1).is_none());
        assert_eq!(ids(&pk(&mut q,0, &lim(64)).unwrap()), [2]);
        assert!(q.is_empty());
    }

    #[test]
    fn random_sequences_keep_every_rule() {
        // Pseudo-random queues: every request is served exactly once, batches stay within the limit, merged
        // members are contiguous and of one kind, and no request is served before an older one it must follow.
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut rnd = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _round in 0..300 {
            let mut q = Elevator::new();
            let n = 1 + rnd(40);
            let kinds = [R, W, WF, WP, Kind::Discard, Kind::Flush];
            let prios = [Interactive, Normal, Background];
            let mut all = Vec::new();
            for id in 1..=n {
                let k = kinds[rnd(6) as usize];
                let x = e(id, k, rnd(64), 1 + rnd(8), prios[rnd(3) as usize], rnd(500));
                all.push(x);
            }
            all.sort_by_key(|x| x.id);
            for x in &all {
                q.push(*x).unwrap();
            }
            let l = lim(1 + rnd(16));
            let mut served: Vec<u64> = Vec::new();
            let mut now = 0;
            while let Some(b) = pk(&mut q,now, &l) {
                now += rnd(80);
                if b.kind != Kind::Flush {
                    let limit = if b.kind == Kind::Discard { l.max_discard_blocks } else { l.max_blocks };
                    assert!(b.members.len() == 1 || b.blocks <= limit);
                    let mut at = b.lba;
                    for m in &b.members {
                        assert_eq!(m.kind, b.kind);
                        assert_eq!(m.lba, at);
                        at += m.blocks;
                    }
                    assert_eq!(at, b.lba + b.blocks);
                }
                for m in &b.members {
                    // Every older request it must follow was served already.
                    for o in all.iter().filter(|o| o.id < m.id && o.orders_before(m)) {
                        assert!(served.contains(&o.id) || b.members.iter().any(|x| x.id == o.id), "{} before {}", m.id, o.id);
                    }
                }
                served.extend(b.members.iter().map(|m| m.id));
            }
            served.sort_unstable();
            assert_eq!(served, (1..=n).collect::<Vec<_>>());
        }
    }

    /// FS-13: `foreground_queued` counts queued Interactive and Normal requests, not Background ones; it falls
    /// when they are picked, taken back or the elevator goes.
    #[test]
    fn foreground_count_follows_the_queue() {
        let base = foreground_queued();
        let mut q = Elevator::new();
        q.push(e(1, R, 0, 1, Background, 0)).unwrap();
        assert_eq!(foreground_queued(), base);
        q.push(e(2, R, 100, 1, Interactive, 0)).unwrap();
        q.push(e(3, R, 200, 1, Normal, 0)).unwrap();
        q.push(e(4, R, 300, 1, Normal, 0)).unwrap();
        assert_eq!(foreground_queued(), base + 3);
        let b = pk(&mut q, 0, &lim(64)).unwrap();
        assert_eq!(ids(&b), [2]);
        assert_eq!(foreground_queued(), base + 2);
        assert!(q.remove(3).is_some());
        assert_eq!(foreground_queued(), base + 1);
        assert!(q.remove(1).is_some()); // Background: no change
        assert_eq!(foreground_queued(), base + 1);
        drop(q);
        assert_eq!(foreground_queued(), base);
    }

    /// BL-2: beside what the device has, a younger request it overlaps with a write involved waits, as merge
    /// candidates do; `accept` false leaves the queue as it was.
    #[test]
    fn pick_with_keeps_the_order_across_slots() {
        let mut q = Elevator::new();
        for x in [e(2, Kind::Read, 10, 4, Interactive, 0), e(3, Kind::Read, 14, 4, Normal, 0), e(4, Kind::Read, 100, 1, Background, 0)] {
            q.push(x).unwrap();
        }
        let busy = at_device(&[e(1, W, 12, 1, Normal, 0)]);
        assert!(held_by(&busy, &e(9, Kind::Read, 12, 1, Normal, 0)) && !held_by(&busy, &e(9, Kind::Read, 13, 1, Normal, 0)));
        // 10..14 overlaps the write at the device: the Interactive request waits, 14..18 goes alone (no merge with
        // the held one in front of it).
        let b = q.pick_with(0, &lim(64), &busy, &|_| true).unwrap().unwrap();
        assert_eq!((b.lba, b.blocks, b.members.len()), (14, 4, 1));
        // Refused by `accept`: nothing taken.
        assert!(q.pick_with(0, &lim(64), &Ranges::new(), &|_| false).is_none());
        assert_eq!(q.len(), 2);
        // Beside a read at the device the Interactive request goes.
        let b = q.pick_with(0, &lim(64), &at_device(&[e(1, Kind::Read, 12, 1, Normal, 0)]), &|_| true).unwrap().unwrap();
        assert_eq!((b.lba, b.blocks), (10, 4));
        // Everything held: nothing can go, the queue stays.
        assert!(q.pick_with(0, &lim(64), &at_device(&[e(1, W, 0, 1000, Normal, 0)]), &|_| true).is_none());
        assert_eq!(q.len(), 1);
    }
}
