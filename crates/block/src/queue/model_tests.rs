//! EL (wave 69): the indexed elevator decides exactly as the walk through the queue did before it. `Model` is that
//! old elevator (release 201's `queue.rs`, a vector in arrival order searched per check), kept here as the
//! reference; random queues with every kind, overlaps, zero-length ranges, aging, requests at the device and
//! refusals by `accept` must give the same batches, classes and queue in both.

use super::*;
use IoPriority::*;

#[derive(Default)]
struct Model {
    entries: Vec<Entry>,
}

impl Model {
    fn push(&mut self, e: Entry) {
        let at = self.entries.partition_point(|x| x.id < e.id);
        self.entries.insert(at, e);
    }

    fn remove(&mut self, id: u64) -> Option<Entry> {
        let i = self.entries.iter().position(|e| e.id == id)?;
        Some(self.entries.remove(i))
    }

    fn best_class(&self, now_ns: u64, age_ns: u64, busy: &[Entry]) -> Option<u8> {
        self.entries.iter().filter(|e| !busy.iter().any(|o| o.orders_before(e))).map(|e| effective(e, now_ns, age_ns)).min()
    }

    fn pick_with(&mut self, now_ns: u64, lim: &Limits, busy: &[Entry], accept: &dyn Fn(&Entry) -> bool) -> Option<Batch> {
        let age = lim.age_ns;
        let held = |e: &Entry| busy.iter().any(|o| o.orders_before(e));
        let mut c = (0..self.entries.len()).filter(|&i| !held(&self.entries[i])).min_by_key(|&i| (effective(&self.entries[i], now_ns, age), self.entries[i].id))?;
        let wanted = effective(&self.entries[c], now_ns, age);
        while let Some(i) = self.entries[..c].iter().position(|o| o.orders_before(&self.entries[c])) {
            c = i;
        }
        if held(&self.entries[c]) || !accept(&self.entries[c]) {
            return None;
        }
        let head = self.entries[c];
        let aged = effective(&head, now_ns, age) < class(head.prio);
        let mut take: Vec<usize> = alloc::vec![c];
        let (mut lba, mut end) = (head.lba, head.end());
        if head.kind == Kind::Flush {
            take.extend((0..self.entries.len()).filter(|&i| i != c && self.entries[i].kind == Kind::Flush));
        } else {
            let limit = if head.kind == Kind::Discard { lim.max_discard_blocks } else { lim.max_blocks }.max(1);
            while let Some(i) = self.entries.iter().enumerate().position(|(i, e)| {
                !take.contains(&i)
                    && e.kind.merges_with(head.kind)
                    && (e.lba == end || e.end() == lba)
                    && (end - lba).checked_add(e.blocks).is_some_and(|n| n <= limit)
                    && !self.entries[..i].iter().enumerate().any(|(j, o)| !take.contains(&j) && o.orders_before(e))
                    && !held(e)
            }) {
                let e = self.entries[i];
                if e.lba == end {
                    end = e.end();
                } else {
                    lba = e.lba;
                }
                take.push(i);
            }
        }
        let mut members: Vec<Entry> = take.iter().map(|&i| self.entries[i]).collect();
        if head.kind != Kind::Flush {
            members.sort_by_key(|e| e.lba);
        }
        let best = members.iter().map(|e| effective(e, now_ns, age)).min().unwrap_or(class(head.prio)).min(wanted);
        take.sort_unstable();
        for &i in take.iter().rev() {
            self.entries.remove(i);
        }
        let blocks = if head.kind == Kind::Flush { 0 } else { end - lba };
        Some(Batch { kind: head.kind, lba: if head.kind == Kind::Flush { 0 } else { lba }, blocks, prio: prio_of(best), members, aged })
    }
}

struct Rnd(u64);

impl Rnd {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

const KINDS: [Kind; 7] = [
    Kind::Read,
    Kind::Read,
    Kind::Write { fua: false, preflush: false },
    Kind::Write { fua: true, preflush: false },
    Kind::Write { fua: false, preflush: true },
    Kind::Discard,
    Kind::Flush,
];
const PRIOS: [IoPriority; 3] = [Interactive, Normal, Background];

/// Random pushes, take-backs and picks (beside random requests at the device, some refused by `accept`) give the
/// same batches, the same best class, the same class per request and the same queue in both elevators; fails on
/// any decision the indexes change (an order, a merge partner, an aging step).
#[test]
fn the_indexed_elevator_decides_as_the_walk_did() {
    let mut rnd = Rnd(0x2545_f491_4f6c_dd1d);
    for round in 0..400 {
        let (mut new, mut old) = (Elevator::new(), Model::default());
        let reads_only = round % 4 == 0;
        let span = 8 + rnd.below(120);
        let lim = Limits { max_blocks: 1 + rnd.below(24), max_discard_blocks: 1 + rnd.below(64), age_ns: 1 + rnd.below(200) };
        let (mut id, mut now) = (100u64, 0u64);
        let mut ids: Vec<u64> = Vec::new();
        for _step in 0..300 {
            now += rnd.below(30);
            match rnd.below(20) {
                0..=13 => {
                    id += 1;
                    let kind = if reads_only { Kind::Read } else { KINDS[rnd.below(7) as usize] };
                    // Arrival times out of id order too (two submitters); a zero length now and then.
                    let e = Entry { id, kind, lba: rnd.below(span), blocks: rnd.below(9), prio: PRIOS[rnd.below(3) as usize], at_ns: now.saturating_sub(rnd.below(40)) };
                    new.push(e).unwrap();
                    old.push(e);
                    ids.push(id);
                }
                14 if !ids.is_empty() => {
                    let x = ids[rnd.below(ids.len() as u64) as usize];
                    assert_eq!(new.remove(x), old.remove(x), "round {round}: take back {x}");
                }
                _ => {
                    // What a device has: older than everything queued.
                    let n = rnd.below(4);
                    let busy: Vec<Entry> = (0..n)
                        .map(|i| Entry { id: i + 1, kind: KINDS[rnd.below(if reads_only { 2 } else { 7 }) as usize], lba: rnd.below(span), blocks: rnd.below(9), prio: Normal, at_ns: 0 })
                        .collect();
                    let mut at_dev = Ranges::new();
                    assert!(at_dev.try_reserve(busy.len()));
                    for b in &busy {
                        at_dev.push(*b);
                    }
                    let refuse = rnd.below(5) == 0;
                    let accept = |e: &Entry| !refuse || e.kind == Kind::Read;
                    assert_eq!(new.best_class(now, lim.age_ns, &at_dev), old.best_class(now, lim.age_ns, &busy), "round {round}: best class");
                    for x in &ids {
                        assert_eq!(new.class_of(*x, now, lim.age_ns), old.entries.iter().find(|e| e.id == *x).map(|e| effective(e, now, lim.age_ns)));
                    }
                    let got = new.pick_with(now, &lim, &at_dev, &accept).map(|r| r.expect("no memory in a host test"));
                    assert_eq!(got, old.pick_with(now, &lim, &busy, &accept), "round {round}: pick at {now}");
                }
            }
            assert!(new.entries().map(|e| e.id).eq(old.entries.iter().map(|e| e.id)), "round {round}: the queue");
            ids.retain(|x| new.entries().any(|e| e.id == *x));
        }
    }
}
