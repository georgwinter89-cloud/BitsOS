//! Futexes (SC-5; spec/core.md §9.2, V2-PLAN §2.6; Linux linux-7.3.1/kernel/futex/: core.c, waitwake.c,
//! requeue.c, pi.c; L7-SYNC: the robust-unlock op flags, futex2's NUMA words and the per-process hash).
//!
//! - **Hash buckets** (R5): `256 x CPUs` buckets (a power of two, Linux's `futex_init`), each a spin lock over
//!   its waiters in arrival order (`table`). A key is (address space, address) for a private futex,
//!   (address space, address) of another kind for a shared one on anonymous memory, (inode, page index,
//!   offset) for a shared one on a file or shmem page (`Key`, computed by the caller's `Space`).
//! - **Waiting** follows Linux's `futex_wait_setup`: lock the bucket, read the word (no page fault allowed under
//!   the lock: `ksync::user_word` through the direct map; on a fault the lock is dropped, the page faulted in and
//!   the whole setup repeated), compare, queue, unlock, sleep. A waker changes the word first and takes the
//!   bucket lock after, so it either finds the waiter queued or the waiter sees the new value: no lost wake-up.
//! - **Waking** takes waiters off under the bucket lock, marks them woken (their slot's bucket cleared: Linux's
//!   `lock_ptr = NULL`, so the woken waiter never takes the bucket lock again) and queues them on a
//!   `ksync::WakeQ`, which wakes their threads after the unlock (Linux `wake_up_q`, waitwake.c:178-226): a woken
//!   waiter never finds the bucket held by its waker. A FUTEX_WAKE sees from the bucket's count whether anyone
//!   waits at all and skips the lock when nobody does (`bucket`).
//! - A waiter's own state is in its `Thread` (`ThreadState`, no allocation per wait): `woken`, and per slot the
//!   bucket its entry is in now (a requeue moves entries between buckets under both locks and updates it, so the
//!   waiter always finds and takes off its own entry: Linux's `lock_ptr` retry in `futex_unqueue`). Slot 0, the
//!   only one of a plain wait, is an atomic (no lock).
//! - Two buckets (requeue, wake_op) are locked lower index first; the second with `try_lock` in a loop, so the
//!   lock checker does not see two locks of one class nested (the index order makes it deadlock-free).
//! - Timeouts are absolute on the monotonic clock or on CLOCK_REALTIME (converted to a monotonic deadline at
//!   each sleep); the sleep ends by the scheduler's HrTimer (SC-4).
//! - **Interruption**: a wait also ends when `Space::interrupted` says so (the process was killed; AB-6 adds
//!   deliverable signals). `kick_thread` wakes a sleeping thread, and the waiter checks `interrupted` after it
//!   is queued and before it sleeps (both sides with a full fence), so a kill is never missed.
//! - **Robust unlock** (L7-SYNC, linux-7.3.1/kernel/futex/waitwake.c:155 `futex_robust_unlock`, core.c:1438):
//!   FUTEX_WAKE/WAKE_BITSET with FUTEX_ROBUST_UNLOCK store 0 into the word and clear the robust list's
//!   `list_op_pending` after the key and before the wake; FUTEX_UNLOCK_PI clears it after the unlock.
//! - **futex2 NUMA words** (L7-SYNC, core.c:515 `get_futex_key`): with FUTEX2_NUMA the word is followed by a node
//!   word; the pair is 8-aligned, a node of -1 becomes this CPU's node (V2 has one, node 0) and is written back,
//!   any other node but 0 is EINVAL. FUTEX2_MPOL asks the memory policy first; V2 has none (`FUTEX_NO_NODE`).
//!   The node only picks a hash queue in Linux, never the match, so V2's single table needs nothing more.
//! - **Robust lists and thread exit** (`robust`): `exit_robust_list` walks the list at thread exit (OWNER_DIED,
//!   wake one), `clear_child_tid` zeroes the tid word and wakes one waiter (CLONE_CHILD_CLEARTID).
//!
//! - **PI futexes** (SC-7b, `pi`): FUTEX_LOCK_PI/LOCK_PI2/TRYLOCK_PI/UNLOCK_PI with the owner's TID in the word,
//!   hand-over by the unlocker, priority passing to the owner (`sched::pi`), and the owner's exit handing each
//!   PI futex it holds to its top waiter. FUTEX_WAIT_REQUEUE_PI/CMP_REQUEUE_PI: Linux's argument checks, then
//!   ENOSYS (not built; plan/spec/core.md §9.3).
//!
//! Errors are positive errno values (`uapi::errno`); the syscall layer negates them.

mod bucket;
mod hash_ktests;
mod ktests;
mod ops;
pub mod pi;
mod pi_ktests;
pub mod robust;
pub mod table;
// RV-15: it reads the lock statistics, which only the test kernel keeps.
#[cfg(feature = "lockstat")]
mod wake_ktests;

use crate::{State, Thread};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use bucket::Bucket;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering, fence};
use ksync::user_word::{WordError, WordOp};
use ksync::{SchedHooks, SpinLock, SpinLockGuard, WakeNode, WakeQ};
pub use ops::{WaitvItem, requeue, wait_multiple, wake_op};
pub use table::{Key, KeyKind};
use uapi::errno::{EAGAIN, EFAULT, EINVAL, ENOMEM, ETIMEDOUT};

/// FUTEX_BITSET_MATCH_ANY.
pub const BITSET_MATCH_ANY: u32 = u32::MAX;
/// Robust futex word bits (include/uapi/linux/futex.h).
pub const FUTEX_WAITERS: u32 = 0x8000_0000;
pub const FUTEX_OWNER_DIED: u32 = 0x4000_0000;
pub const FUTEX_TID_MASK: u32 = 0x3fff_ffff;

klog::counter!(WAITS, "futex.waits");
klog::counter!(WAKES, "futex.woken");
klog::counter!(TIMEOUTS, "futex.timeouts");
klog::counter!(FAULT_RETRIES, "futex.fault_retries");
klog::counter!(REQUEUED, "futex.requeued");
klog::counter!(ROOM_GROWN, "futex.bucket_grown");

/// A key and what keeps its object alive while the operation runs (a file mapping's backing for an inode key:
/// the inode address in the key cannot be reused while a reference is held).
pub struct KeyRef {
    pub key: Key,
    pub hold: Option<Box<dyn Any + Send + Sync>>,
}

impl KeyRef {
    pub fn plain(key: Key) -> KeyRef {
        KeyRef { key, hold: None }
    }
}

/// How a futex word is keyed (Linux's FLAGS_SHARED, FLAGS_NUMA, FLAGS_MPOL). A plain `bool` is `shared` alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub shared: bool,
    /// FUTEX2_NUMA: a u32 node word follows the futex word.
    pub numa: bool,
    /// FUTEX2_MPOL: a node of -1 is taken from the memory policy first.
    pub mpol: bool,
}

impl From<bool> for Flags {
    fn from(shared: bool) -> Flags {
        Flags { shared, ..Flags::default() }
    }
}

/// `FUTEX_NO_NODE`.
pub const NO_NODE: u32 = u32::MAX;

/// FUTEX_ROBUST_UNLOCK: the robust list's `list_op_pending` to clear (`pop`, the op's uaddr2) and whether it is
/// a 32-bit pointer (FUTEX_ROBUST_LIST32).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RobustUnlock {
    pub pop: u64,
    pub list32: bool,
}

/// `get_futex_key` with `f`: futex2's node word first (alignment of the pair, the node read, checked and
/// written back), then the key itself (`Space::key`).
pub(crate) fn key_of(sp: &dyn Space, addr: u64, f: Flags, write: bool) -> Result<KeyRef, i64> {
    if f.numa {
        if addr % 8 != 0 {
            return Err(EINVAL);
        }
        if addr > hal::USER_TOP {
            return Err(EFAULT);
        }
        let naddr = addr + 4;
        let mut node = sp.read_u32(naddr)?;
        // `node >= MAX_NUMNODES || !node_possible(node)`: V2 has node 0 only.
        if node != NO_NODE && node != 0 {
            return Err(EINVAL);
        }
        // FUTEX2_MPOL: V2 has no memory policies, so `futex_mpol` finds no node (FUTEX_NO_NODE).
        if node == NO_NODE {
            node = 0;
            sp.write_u32(naddr, node)?;
        }
    }
    sp.key(addr, f.shared, write)
}

/// When a wait gives up (absolute).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deadline {
    /// Nanoseconds of the monotonic clock (`time::now_ns`).
    Monotonic(u64),
    /// Nanoseconds since the epoch on CLOCK_REALTIME (FUTEX_CLOCK_REALTIME, futex_waitv with CLOCK_REALTIME).
    Realtime(u64),
}

/// The calling program's memory as the futex code needs it (implemented by the syscall layer for a process,
/// and by the ktests for kernel buffers). Errors are positive errno values.
pub trait Space {
    /// The key of the word at `addr` (Linux `get_futex_key`): EINVAL when misaligned, EFAULT when it is no user
    /// address or (shared) not mapped as needed; `write` for the word `futex_wake_op` changes.
    fn key(&self, addr: u64, shared: bool, write: bool) -> Result<KeyRef, i64>;
    /// `op` on the word without a page fault (called with bucket locks held).
    fn word(&self, addr: u64, op: WordOp) -> Result<u32, WordError>;
    /// Makes the page present (and writable for `write`) with no lock held; EFAULT when it cannot be.
    fn fault_in(&self, addr: u64, write: bool) -> Result<(), i64>;
    /// `get_user`/`put_user` (may fault pages in; no lock held).
    fn read_u32(&self, addr: u64) -> Result<u32, i64>;
    fn read_u64(&self, addr: u64) -> Result<u64, i64>;
    fn write_u32(&self, addr: u64, v: u32) -> Result<(), i64>;
    /// Why a sleeping wait must end now (the errno to return), if it must.
    fn interrupted(&self) -> Option<i64>;
    /// FUTEX_ROBUST_UNLOCK's `futex_robust_list_clear_pending`: zeroes the pointer at `pop` (4 bytes with
    /// `list32`, else 8); false when it cannot be written.
    fn clear_pending(&self, pop: u64, list32: bool) -> bool {
        self.write_u32(pop, 0).is_ok() && (list32 || self.write_u32(pop.wrapping_add(4), 0).is_ok())
    }
    /// SC-7b: the calling thread's TID as its programs see it (the owner field of a PI futex word); None for a
    /// caller that has none (the PI operations answer EINVAL).
    fn tid(&self) -> Option<u32> {
        None
    }
    /// SC-7b: the scheduler id of the live thread with TID `tid` in any process (PI futexes may be shared), if any.
    fn thread_of(&self, _tid: u32) -> Option<u64> {
        None
    }
}

/// A slot that is in no bucket (never queued, taken off, or woken).
const NO_BUCKET: u32 = u32::MAX;

/// A thread's futex state (part of `Thread`).
pub(crate) struct ThreadState {
    /// A waker took one of this thread's entries off (since the start of its current wait).
    woken: AtomicBool,
    /// The bucket slot 0's entry is in (`NO_BUCKET`: none): every plain wait's only slot, read and written without
    /// a lock (Linux's `q->lock_ptr`). Changed under the bucket locks.
    loc0: AtomicU32,
    /// The buckets of slots 1.. of a futex_waitv (index = slot - 1). Changed under the bucket locks.
    locs: SpinLock<Vec<u32>>,
    /// SC-7b: a PI lock was handed to this waiter by its owner's exit: it writes its TID into the word itself.
    pi_fixup: AtomicBool,
    /// SC-7b: Linux's `futex_state` (`pi::RUNNING`, `EXITING`, `DEAD`), written under `sched::pi`'s lock.
    pi_exit: AtomicU8,
    /// Its link on a waker's wake queue (`wake_entry`).
    wake_node: WakeNode,
}

impl ThreadState {
    pub(crate) const fn new() -> Self {
        ThreadState {
            woken: AtomicBool::new(false),
            loc0: AtomicU32::new(NO_BUCKET),
            locs: SpinLock::named("futex.thread", Vec::new()),
            pi_fixup: AtomicBool::new(false),
            pi_exit: AtomicU8::new(pi::RUNNING),
            wake_node: WakeNode::new(),
        }
    }
    fn loc(&self, slot: u32) -> u32 {
        match slot {
            0 => self.loc0.load(Ordering::Acquire),
            _ => self.locs.lock().get(slot as usize - 1).copied().unwrap_or(NO_BUCKET),
        }
    }
    fn set_loc(&self, slot: u32, bucket: u32) {
        match slot {
            0 => self.loc0.store(bucket, Ordering::Release),
            _ => {
                if let Some(l) = self.locs.lock().get_mut(slot as usize - 1) {
                    *l = bucket;
                }
            }
        }
    }
    /// Room for `n` slots (outside any bucket lock; slot 0 needs none).
    fn reserve(&self, n: usize) -> Result<(), i64> {
        let more = n.saturating_sub(1);
        if more == 0 || self.locs.lock().len() >= more {
            return Ok(());
        }
        let mut fresh: Vec<u32> = Vec::new();
        fresh.try_reserve_exact(more).map_err(|_| ENOMEM)?;
        fresh.resize(more, NO_BUCKET);
        let old = core::mem::replace(&mut *self.locs.lock(), fresh);
        drop(old);
        Ok(())
    }
}

impl ksync::Wakeable for Thread {
    fn wake_node(&self) -> &WakeNode {
        &self.futex.wake_node
    }
    fn wake_up(this: Arc<Self>) {
        crate::run::wake_thread(&this, false);
    }
}

/// The threads a futex operation wakes after its bucket locks (declare it before the guards).
pub(crate) type Woken = WakeQ<Thread>;

pub(crate) type FEntry = table::Entry<Arc<Thread>>;

/// Room for more waiters in a bucket, made with its lock dropped (`ksync::Spare`): a bucket of a hundred
/// waiters is more than a page, and under its spin lock the heap finds that only while memory is not full.
/// Declared before the bucket's guard; a caller that hears "does not fit" drops the guard, grows, locks again
/// and repeats every check it made under the lock. A caller that goes on to sleep calls `release` first.
pub(crate) struct Room {
    spare: ksync::Spare<Vec<FEntry>>,
    /// `grow` ran: this one holds a vector (an unused spare, or the bucket's old one).
    made: bool,
}

/// `Room`s that hold a vector now (ktests: none is held by a sleeping waiter).
static ROOMS_HELD: AtomicUsize = AtomicUsize::new(0);

impl Room {
    pub(crate) const fn new() -> Room {
        Room { spare: ksync::Spare::new(), made: false }
    }
    /// Bucket lock held: whether `q` takes `n` more entries now.
    pub(crate) fn fits(&mut self, q: &mut Vec<FEntry>, n: usize) -> bool {
        self.spare.fits(q, n)
    }
    /// No bucket lock held. ENOMEM: the heap has none, even after waiting.
    pub(crate) fn grow(&mut self) -> Result<(), i64> {
        ROOM_GROWN.inc();
        self.spare.grow().map_err(|_| ENOMEM)?;
        if !self.made {
            self.made = true;
            ROOMS_HELD.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
    /// No bucket lock held, before the caller blocks: frees what is left over (the bucket's old vector, or a
    /// spare another waiter's growth made useless). A wait may last forever; a crowd on one futex would
    /// otherwise keep a vector of up to twice the bucket per sleeping thread.
    pub(crate) fn release(&mut self) {
        *self = Room::new();
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        if self.made {
            ROOMS_HELD.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// `Room`s that hold memory now (ktests).
pub(crate) fn rooms_held() -> usize {
    ROOMS_HELD.load(Ordering::Relaxed)
}

/// The hash table.
pub(crate) struct Table {
    buckets: Vec<Bucket>,
    mask: usize,
    /// The CPU count it was sized for.
    cpus: usize,
}

static TABLE: ksync::OnceRef<Table> = ksync::OnceRef::new();
static TABLE_INIT: SpinLock<()> = SpinLock::named("futex.init", ());

pub(crate) fn buckets() -> Result<&'static Table, i64> {
    if let Some(t) = TABLE.get() {
        return Ok(t);
    }
    // Made with no lock held: the table is tens of pages, and under `futex.init` the heap could neither reclaim
    // nor compact for them. Two first callers both make one; the lock only decides
    // whose is published, the other is freed after it.
    let fresh = Table::make()?;
    let g = TABLE_INIT.lock();
    if let Some(t) = TABLE.get() {
        drop(g);
        drop(fresh);
        return Ok(t);
    }
    let (n, cpus) = (fresh.buckets.len(), fresh.cpus);
    let t: &'static Table = Box::leak(fresh);
    TABLE.set(t);
    drop(g);
    klog::event!(Info, "futex", "table.ready", buckets = n, cpus = cpus);
    Ok(t)
}

impl Table {
    /// A table for the CPUs there are now (allocates: no spin lock may be held).
    fn make() -> Result<Box<Table>, i64> {
        let cpus = hal::percpu::cpu_count().max(crate::online_cpus()).max(1);
        let mut t = Self::with_buckets((256 * cpus).next_power_of_two())?;
        t.cpus = cpus;
        Ok(t)
    }
    /// A table of `n` buckets (a power of two).
    pub(crate) fn with_buckets(n: usize) -> Result<Box<Table>, i64> {
        let mut v: Vec<Bucket> = Vec::new();
        if v.try_reserve_exact(n).is_err() {
            klog::event!(Error, "futex", "table.no_memory", buckets = n; "no memory for the futex hash table (ENOMEM; retried at the next call)");
            return Err(ENOMEM);
        }
        for _ in 0..n {
            v.push(Bucket::new());
        }
        Ok(Box::new(Table { buckets: v, mask: n - 1, cpus: 0 }))
    }
    pub(crate) fn index(&self, k: &Key) -> u32 {
        (k.hash() as usize & self.mask) as u32
    }
    pub(crate) fn bucket(&self, i: u32) -> &Bucket {
        &self.buckets[i as usize]
    }
    pub(crate) fn lock(&self, i: u32) -> SpinLockGuard<'_, Vec<FEntry>> {
        self.buckets[i as usize].lock()
    }
    /// Both buckets, lower index first (the second by `try_lock` so the checker sees no same-class nesting);
    /// None for the second when both are one bucket.
    pub(crate) fn lock2(&self, i: u32, j: u32) -> (SpinLockGuard<'_, Vec<FEntry>>, Option<SpinLockGuard<'_, Vec<FEntry>>>) {
        if i == j {
            return (self.lock(i), None);
        }
        let (lo, hi) = if i < j { (i, j) } else { (j, i) };
        let a = self.lock(lo);
        let b = loop {
            if let Some(g) = self.buckets[hi as usize].try_lock() {
                break g;
            }
            core::hint::spin_loop();
        };
        if i < j { (a, Some(b)) } else { (b, Some(a)) }
    }
    /// Waiters in all buckets (ktests, `stats`).
    pub(crate) fn waiters(&self) -> usize {
        self.buckets.iter().map(|b| b.lock().len()).sum()
    }
}

/// `futex_wake_mark`: an entry taken off bucket `b` (its lock held): its thread is marked woken, its slot is in
/// no bucket any more (Linux's `lock_ptr = NULL`: the waiter does not lock the bucket again), and it goes on `wq`,
/// which wakes it after the unlock.
pub(crate) fn wake_entry(b: &Bucket, e: FEntry, wq: &mut Woken) {
    b.left(1);
    e.who.futex.woken.store(true, Ordering::Release);
    WAKES.inc();
    // The slot's clear is the last write to the waiter's wait state (Linux's `smp_store_release(&q->lock_ptr,
    // NULL)`): a waiter that sees it without the lock (`unqueue_then`) may return and start its next futex call
    // at once, and a `woken` stored after it would mark that new wait (a PI lock never handed over). So every
    // waiter, the PI one included (`pi::wait_granted`), decides from the slot, never from `woken` alone.
    e.who.futex.set_loc(e.slot, NO_BUCKET);
    wq.add(e.who);
}

/// Monotonic deadline of `d` now (CLOCK_REALTIME: the distance on the wall clock from now).
pub(crate) fn mono_deadline(d: Deadline) -> u64 {
    match d {
        Deadline::Monotonic(ns) => ns,
        Deadline::Realtime(ns) => {
            let now = time::now_ns();
            let real = realtime_ns();
            now.saturating_add(ns.saturating_sub(real))
        }
    }
}

fn realtime_ns() -> u64 {
    time::wall::realtime_ns().unwrap_or_else(time::now_ns)
}

pub(crate) fn expired(d: Option<Deadline>) -> bool {
    match d {
        None => false,
        Some(Deadline::Monotonic(ns)) => time::now_ns() >= ns,
        Some(Deadline::Realtime(ns)) => realtime_ns() >= ns,
    }
}

/// The calling thread, or EINVAL for code that is not a scheduled thread.
pub(crate) fn me() -> Result<Arc<Thread>, i64> {
    crate::current_thread().ok_or(EINVAL)
}

/// Starts a wait of `slots` slots: nothing of this thread is queued now.
pub(crate) fn begin(me: &Thread) {
    me.futex.woken.store(false, Ordering::Release);
    me.futex.pi_fixup.store(false, Ordering::Release);
    me.set_state(State::Blocking);
}

/// Back to running without sleeping (a mismatch or an error after `begin`).
pub(crate) fn cancel_block(me: &Thread) {
    me.cas_state(State::Blocking, State::Running);
}

/// Queues `slot` of `me` in bucket `bi` (its lock held as `q`).
pub(crate) fn enqueue(q: &mut Vec<FEntry>, bi: u32, me: &Arc<Thread>, key: Key, bitset: u32, slot: u32) {
    me.futex.set_loc(slot, bi);
    q.push(table::Entry { key, bitset, slot, who: me.clone() });
}

/// Sleeps once after the entries are queued: not at all when woken already, past the deadline or interrupted
/// (checked after a full fence, pairing with `kick_thread`'s).
pub(crate) fn sleep(me: &Thread, sp: &dyn Space, d: Option<Deadline>) {
    fence(Ordering::SeqCst);
    if me.futex.woken.load(Ordering::Acquire) || expired(d) || sp.interrupted().is_some() {
        cancel_block(me);
        return;
    }
    match d {
        Some(d) => {
            // 0 means "no deadline" to the scheduler: an absolute 0 has expired anyway (above).
            let m = mono_deadline(d).max(1);
            crate::HOOKS.block(Some(m));
        }
        None => crate::HOOKS.block(None),
    }
    cancel_block(me);
}

/// Takes `slot` of `me` off its bucket; false when a waker took it (it was woken).
pub(crate) fn unqueue(t: &Table, me: &Arc<Thread>, slot: u32) -> bool {
    unqueue_then(t, me, slot, || ()).is_some()
}

/// `futex_unqueue`: takes `slot` of `me` off its bucket and runs `also` under the bucket lock (PI: out of the
/// book in the same step); None when a waker took it, seen without any lock when the waker cleared the slot.
pub(crate) fn unqueue_then<R>(t: &Table, me: &Arc<Thread>, slot: u32, also: impl FnOnce() -> R) -> Option<R> {
    loop {
        let bi = me.futex.loc(slot);
        if bi == NO_BUCKET {
            return None;
        }
        let b = t.bucket(bi);
        let mut q = b.lock();
        if me.futex.loc(slot) != bi {
            // A requeue moved it, or a waker took it, meanwhile.
            continue;
        }
        table::remove(&mut q, slot, &|w: &Arc<Thread>| Arc::ptr_eq(w, me))?;
        b.left(1);
        me.futex.set_loc(slot, NO_BUCKET);
        let r = also();
        drop(q);
        return Some(r);
    }
}

/// FUTEX_WAIT / FUTEX_WAIT_BITSET (linux-7.3.1/kernel/futex/waitwake.c:741 `futex_wait`, :622 `futex_wait_setup`):
/// Ok when woken (also spuriously by a waker of an unrelated futex sharing a pattern: callers re-check), EAGAIN
/// when the word is not `val`, ETIMEDOUT, EINVAL for an empty bitset, EFAULT, or `Space::interrupted`'s errno.
pub fn wait(sp: &dyn Space, addr: u64, flags: impl Into<Flags>, val: u32, bitset: u32, deadline: Option<Deadline>) -> Result<(), i64> {
    let f: Flags = flags.into();
    let shared = f.shared;
    if bitset == 0 {
        return Err(EINVAL);
    }
    let me = me()?;
    let t = buckets()?;
    me.futex.reserve(1)?;
    WAITS.inc();
    let mut faults = 0;
    // Before any bucket guard, so a bucket's old vector is freed after the unlock.
    let mut room = Room::new();
    'retry: loop {
        let kr = key_of(sp, addr, f, false)?;
        // setup
        loop {
            let bi = t.index(&kr.key);
            let b = t.bucket(bi);
            let mut arrival = b.arrive();
            let mut q = b.lock();
            if !room.fits(&mut q, 1) {
                // Nothing is queued and the word is not read yet: the setup simply starts later.
                drop(q);
                drop(arrival);
                room.grow()?;
                continue;
            }
            match sp.word(addr, WordOp::Load) {
                Ok(v) if v != val => return Err(EAGAIN),
                Ok(_) => {
                    begin(&me);
                    enqueue(&mut q, bi, &me, kr.key, bitset, 0);
                    arrival.queued();
                    break;
                }
                Err(WordError::NotLoaded) => {
                    drop(q);
                    not_loaded();
                    return Err(EFAULT);
                }
                Err(_) => {
                    drop(q);
                    sp.read_u32(addr)?;
                    retry_fault(&mut faults)?;
                    if shared {
                        continue 'retry;
                    }
                }
            }
        }
        room.release();
        sleep(&me, sp, deadline);
        if !unqueue(t, &me, 0) {
            return Ok(());
        }
        if expired(deadline) {
            TIMEOUTS.inc();
            return Err(ETIMEDOUT);
        }
        if let Some(e) = sp.interrupted() {
            return Err(e);
        }
        // A spurious wake-up: set up again (the word is read again, as Linux's `goto retry`).
        drop(kr);
    }
}

/// FUTEX_WAKE / FUTEX_WAKE_BITSET (linux-7.3.1/kernel/futex/waitwake.c:178): how many were woken.
pub fn wake(sp: &dyn Space, addr: u64, flags: impl Into<Flags>, nr_wake: i32, bitset: u32) -> Result<i64, i64> {
    wake_unlock(sp, addr, flags.into(), nr_wake, bitset, None, false)
}

/// `futex_wake` with its 7.3.1 parts: `robust` (FUTEX_ROBUST_UNLOCK: the word is set to 0 with release order and
/// the pending pointer cleared, after the key and before anyone is woken; EFAULT when either cannot be written)
/// and `strict` (futex2's FLAGS_STRICT: `nr_wake` 0 wakes nobody; the old call wakes one).
pub fn wake_unlock(sp: &dyn Space, addr: u64, f: Flags, nr_wake: i32, bitset: u32, robust: Option<RobustUnlock>, strict: bool) -> Result<i64, i64> {
    if bitset == 0 {
        return Err(EINVAL);
    }
    let kr = key_of(sp, addr, f, false)?;
    if let Some(r) = robust {
        store_zero(sp, addr)?;
        if !sp.clear_pending(r.pop, r.list32) {
            return Err(EFAULT);
        }
    }
    if strict && nr_wake == 0 {
        return Ok(0);
    }
    let t = buckets()?;
    let b = t.bucket(t.index(&kr.key));
    // waitwake.c:201: nobody waits nor is on the way in, after the caller's change of the word: no lock.
    if !b.pending() {
        return Ok(0);
    }
    let mut wq = Woken::new();
    let mut q = b.lock();
    let n = table::wake(&mut q, &kr.key, nr_wake, bitset, &mut |e| wake_entry(b, e, &mut wq));
    drop(q);
    wq.wake_all();
    drop(kr);
    n
}

/// `unsafe_atomic_store_release_user(0, uaddr)`: an atomic exchange (at least release order), the page faulted
/// in when it is not writable yet.
fn store_zero(sp: &dyn Space, addr: u64) -> Result<(), i64> {
    let mut faults = 0;
    loop {
        match sp.word(addr, WordOp::Set(0)) {
            Ok(_) => return Ok(()),
            Err(WordError::NotLoaded) => {
                not_loaded();
                return Err(EFAULT);
            }
            Err(_) => {
                sp.fault_in(addr, true)?;
                retry_fault(&mut faults)?;
            }
        }
    }
}

/// Retries of one operation after a word access failed although the page could be faulted in (a race with
/// munmap/mprotect, or memory the direct-map rule refuses, such as a device mapping that is not write-back):
/// past this many the operation answers EFAULT instead of looping (a bound against hostile input, not a count).
pub(crate) const FAULT_RETRY_LIMIT: u32 = 16;

/// One more retry after a fault: EFAULT past the limit (said once), else gives the CPU away.
pub(crate) fn retry_fault(n: &mut u32) -> Result<(), i64> {
    FAULT_RETRIES.inc();
    *n += 1;
    if *n > FAULT_RETRY_LIMIT {
        if !RETRY_SEEN.swap(true, Ordering::Relaxed) {
            klog::event!(Warn, "futex", "word.unusable", thread = crate::current_id(); "a futex word keeps faulting although its page is mapped (not write-back RAM, or a racing unmap): EFAULT");
        }
        return Err(EFAULT);
    }
    crate::cond_resched();
    Ok(())
}

static RETRY_SEEN: AtomicBool = AtomicBool::new(false);
static NOT_LOADED_SEEN: AtomicBool = AtomicBool::new(false);

/// A futex operation from a thread whose CR3 is not the process's root (a kernel path calling for a process it
/// does not run as): refused with EFAULT, said once.
pub(crate) fn not_loaded() {
    if !NOT_LOADED_SEEN.swap(true, Ordering::Relaxed) {
        klog::event!(Warn, "futex", "word.not_loaded", thread = crate::current_id(); "a futex word access from a thread that does not run in that address space: EFAULT");
    }
}

/// The global table's size (made or not yet): what a private hash is clamped to (`__futex_mask + 1`).
pub fn global_buckets() -> usize {
    TABLE.get().map_or_else(|| (256 * hal::percpu::cpu_count().max(crate::online_cpus()).max(1)).next_power_of_two(), |t| t.buckets.len())
}

/// Futex waiters queued now (all buckets; for tests and the `locks`-style views).
pub fn waiters() -> usize {
    TABLE.get().map_or(0, |t| t.waiters())
}
