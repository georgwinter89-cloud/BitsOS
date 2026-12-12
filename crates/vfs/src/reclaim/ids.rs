//! Ids of reclaimable caches: a slot per live cache, reused after its drop. A stale owner word naming a reused
//! slot finds another cache, whose page at that index has another frame: `reclaim_frame` checks the frame.
//! The free slots are chained through the table itself, so `remove` (a cache's drop, under any lock) never needs
//! room; the table grows with its lock dropped (`ksync::Spare`, as `Ring::add`).

use super::Cache;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use ksync::{Spare, SpinLock};

enum Slot {
    Live(Weak<Cache>),
    /// Free; the next free slot's index plus one (0: none).
    Free(u32),
}

struct Table {
    slots: Vec<Slot>,
    /// The first free slot's index plus one (0: none).
    free: u32,
}

static IDS: SpinLock<Table> = SpinLock::named("vfs.reclaim.ids", Table::new());

/// Ids above 24 bits do not fit the owner word: such a cache is reclaimed by the clock only.
const MAX: usize = (1 << 24) - 1;

impl Table {
    const fn new() -> Table {
        Table { slots: Vec::new(), free: 0 }
    }
}

pub(super) fn add(c: &Arc<Cache>) -> u64 {
    add_in(&IDS, c)
}

pub(super) fn remove(id: u64) {
    remove_in(&IDS, id)
}

/// The live cache of `id`; never waits for the table (reclaim).
pub(super) fn get(id: u64) -> Option<Arc<Cache>> {
    get_in(&IDS, id)
}

fn add_in(ids: &SpinLock<Table>, c: &Arc<Cache>) -> u64 {
    let w = Arc::downgrade(c);
    let mut spare = Spare::new();
    loop {
        let mut t = ids.lock();
        let head = t.free as usize;
        if let Some(&Slot::Free(next)) = head.checked_sub(1).and_then(|i| t.slots.get(i)) {
            t.free = next;
            t.slots[head - 1] = Slot::Live(w);
            return head as u64;
        }
        if t.slots.len() >= MAX {
            return 0;
        }
        if !spare.fits(&mut t.slots, 1) {
            drop(t);
            if spare.grow().is_err() {
                return 0;
            }
            continue;
        }
        t.slots.push(Slot::Live(w));
        return t.slots.len() as u64;
    }
}

fn remove_in(ids: &SpinLock<Table>, id: u64) {
    if id == 0 {
        return;
    }
    let mut t = ids.lock();
    let i = (id - 1) as usize;
    if matches!(t.slots.get(i), Some(Slot::Live(_))) {
        let next = t.free;
        let gone = core::mem::replace(&mut t.slots[i], Slot::Free(next));
        t.free = id as u32;
        drop(t);
        drop(gone);
    }
}

fn get_in(ids: &SpinLock<Table>, id: u64) -> Option<Arc<Cache>> {
    let t = ids.try_lock()?;
    match t.slots.get(id.checked_sub(1)? as usize)? {
        Slot::Live(w) => w.upgrade(),
        Slot::Free(_) => None,
    }
}

/// Ids freed (under a spin lock, as a cache's drop may be) come back newest first, a freed id names nothing,
/// a twice-freed one is not chained twice, and the table only grows when no slot is free.
#[test]
fn freed_ids_are_chained_and_reused() {
    let t = SpinLock::named("vfs.test.ids", Table::new());
    let held = SpinLock::named("vfs.test.ids.held", ());
    // tmpfs caches: never registered globally, so this table is the only one naming them.
    let files: Vec<crate::pagecache::PageCache> = (0..64).map(|_| crate::pagecache::PageCache::tmpfs(Arc::new(crate::pool::Pool::new("ids")))).collect();
    let caches: Vec<Arc<Cache>> = files.iter().map(|f| f.inner_arc().clone()).collect();
    let ids: Vec<u64> = caches.iter().map(|c| add_in(&t, c)).collect();
    assert_eq!(ids, (1..=64).collect::<Vec<u64>>());
    for (c, &id) in caches.iter().zip(&ids) {
        assert!(get_in(&t, id).is_some_and(|g| Arc::ptr_eq(&g, c)), "id {id} names its cache");
    }
    {
        let _g = held.lock();
        ids[..32].iter().for_each(|&id| remove_in(&t, id));
    }
    remove_in(&t, ids[0]);
    assert!(ids[..32].iter().all(|&id| get_in(&t, id).is_none()), "a freed id names no cache");
    let again: Vec<u64> = caches[..33].iter().map(|c| add_in(&t, c)).collect();
    assert_eq!(&again[..32], &(1..=32).rev().collect::<Vec<u64>>()[..], "newest first, each once");
    assert_eq!(again[32], 65, "a new slot only when none is free");
    assert_eq!(t.lock().slots.len(), 65);
}
