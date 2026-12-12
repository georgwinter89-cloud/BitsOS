//! Linux's wake queue (`DEFINE_WAKE_Q`, `wake_q_add`, `wake_up_q`, linux-7.3.1/kernel/sched/core.c:1101-1180):
//! a waker collects the threads to wake while it holds a lock and wakes them after the unlock, so a woken thread
//! never finds that lock still held by its waker. The list is intrusive (a link in each thread, `WakeNode`): it
//! never allocates or frees under the lock, and takes as many threads as come.
//!
//! A thread is on at most one queue: `add` claims its node with a compare-and-swap (Linux's `cmpxchg_relaxed` of
//! `node->next`), and a thread already claimed by another waker's queue is left to that one, which will wake it.
//! The queue holds a reference to every thread on it (Linux `get_task_struct`), given back after its wake. The
//! node is released before the wake (`WRITE_ONCE(node->next, NULL)` in `wake_up_q`), so a later waker can queue
//! the thread again: at worst it is woken twice, and every sleeper looks at its condition again after a wake.
//!
//! Dropping the queue wakes what is on it: declared before the lock's guard, it wakes after the unlock.

use alloc::sync::Arc;
use core::marker::PhantomData;
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};

/// A thread that can be on a wake queue.
pub trait Wakeable: Send + Sync + Sized {
    /// Its link (one per thread).
    fn wake_node(&self) -> &WakeNode;
    /// Wakes it (called with no lock of the waker held).
    fn wake_up(this: Arc<Self>);
}

/// The link in a thread (Linux `struct wake_q_node`): null while it is on no queue.
pub struct WakeNode {
    next: AtomicPtr<()>,
}

/// The last node's `next` (Linux `WAKE_Q_TAIL`): non-null, so a claimed node never reads as free.
const TAIL: *mut () = ptr::without_provenance_mut(1);

impl WakeNode {
    pub const fn new() -> Self {
        WakeNode { next: AtomicPtr::new(ptr::null_mut()) }
    }
}

impl Default for WakeNode {
    fn default() -> Self {
        Self::new()
    }
}

/// The threads one waker wakes after its unlock (`struct wake_q_head`). The drop needs no bound on `T` (the
/// `drop-bounds` gate): `add` notes the two functions it needs for `T`.
pub struct WakeQ<T> {
    first: *const (),
    last: *const (),
    /// For `T` (set by the first `add`): its node from an entry, and its wake taking the entry's reference.
    fns: Option<(NodeFn, WakeFn)>,
    _t: PhantomData<fn(Arc<T>)>,
}

/// `node_of::<T>` for the queue's `T`.
///
/// # Safety
/// As `node_of`.
type NodeFn = unsafe fn(*const ()) -> *const WakeNode;
/// `wake_raw::<T>` for the queue's `T`.
///
/// # Safety
/// As `wake_raw`.
type WakeFn = unsafe fn(*const ());

/// The node of entry `p`.
///
/// # Safety
/// `p` came from `Arc::<T>::into_raw` and its reference is still the queue's.
unsafe fn node_of<T: Wakeable>(p: *const ()) -> *const WakeNode {
    // SAFETY: the caller's promise: `p` points at a live `T`.
    unsafe { (*p.cast::<T>()).wake_node() }
}
/// Wakes entry `p`, taking its reference back.
///
/// # Safety
/// As `node_of`, and the queue gives the reference up (each entry once).
unsafe fn wake_raw<T: Wakeable>(p: *const ()) {
    // SAFETY: the caller's promise: the reference `add` made with `into_raw` comes back exactly once.
    T::wake_up(unsafe { Arc::from_raw(p.cast::<T>()) })
}

impl<T> WakeQ<T> {
    pub const fn new() -> Self {
        WakeQ { first: ptr::null(), last: ptr::null(), fns: None, _t: PhantomData }
    }

    /// Whether nothing is queued.
    pub fn is_empty(&self) -> bool {
        self.first.is_null()
    }

    /// `wake_up_q`: wakes every queued thread in order (also done by the drop).
    pub fn wake_all(&mut self) {
        let mut p = core::mem::replace(&mut self.first, ptr::null());
        self.last = ptr::null();
        let Some((node, wake)) = self.fns else { return };
        while !p.is_null() {
            // SAFETY: every entry came from `Arc::into_raw` in `add` with these functions for `T`; the node is
            // read while the queue still holds the entry's reference, which `wake` then takes back.
            let n = unsafe { &*node(p) };
            let next = n.next.load(Ordering::Acquire);
            // Released before the wake (Linux orders it with the wake's own barrier): a waker after this may
            // queue the thread again.
            n.next.store(ptr::null_mut(), Ordering::Release);
            // SAFETY: as above; `p` leaves the list here, so its reference is taken back once.
            unsafe { wake(p) };
            p = if next == TAIL { ptr::null() } else { next.cast_const() };
        }
    }
}

impl<T: Wakeable> WakeQ<T> {
    /// `wake_q_add_safe`: queues `t` (its reference goes with it); false when another queue has it already (that
    /// waker wakes it, and the reference is let go here: the other queue holds one, so this never frees).
    pub fn add(&mut self, t: Arc<T>) -> bool {
        if t.wake_node().next.compare_exchange(ptr::null_mut(), TAIL, Ordering::AcqRel, Ordering::Acquire).is_err() {
            return false;
        }
        self.fns = Some((node_of::<T>, wake_raw::<T>));
        let p = Arc::into_raw(t).cast::<()>();
        if self.last.is_null() {
            self.first = p;
        } else {
            // SAFETY: `last` came from `Arc::into_raw` in this queue and its reference is still held by it.
            unsafe { &*self.last.cast::<T>() }.wake_node().next.store(p.cast_mut(), Ordering::Release);
        }
        self.last = p;
        true
    }
}

impl<T> Default for WakeQ<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Drop for WakeQ<T> {
    fn drop(&mut self) {
        self.wake_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct T {
        id: u32,
        node: WakeNode,
        woke: Mutex<Vec<u32>>,
    }

    static LOG: Mutex<Vec<u32>> = Mutex::new(Vec::new());

    impl Wakeable for T {
        fn wake_node(&self) -> &WakeNode {
            &self.node
        }
        fn wake_up(this: Arc<Self>) {
            this.woke.lock().unwrap().push(this.id);
            LOG.lock().unwrap().push(this.id);
        }
    }

    fn t(id: u32) -> Arc<T> {
        Arc::new(T { id, node: WakeNode::new(), woke: Mutex::new(Vec::new()) })
    }

    /// The drop wakes in order, every thread once, and gives each reference back; a thread on another queue is
    /// left to that one; a woken thread can be queued again.
    #[test]
    fn wakes_in_order_once_and_releases() {
        LOG.lock().unwrap().clear();
        let (a, b, c) = (t(1), t(2), t(3));
        let mut other = WakeQ::new();
        assert!(other.add(b.clone()));
        {
            let mut q = WakeQ::new();
            assert!(q.add(a.clone()));
            assert!(!q.add(b.clone()), "b is another queue's");
            assert!(!q.add(a.clone()), "a is on this queue already");
            assert!(q.add(c.clone()));
            assert_eq!(Arc::strong_count(&a), 2, "the queue holds one reference");
            assert_eq!(Arc::strong_count(&b), 2, "the refused add gave its reference back");
            assert!(LOG.lock().unwrap().is_empty(), "nothing woken before the drop");
        }
        assert_eq!(*LOG.lock().unwrap(), vec![1, 3]);
        assert_eq!((Arc::strong_count(&a), Arc::strong_count(&c)), (1, 1), "references given back");
        drop(other);
        assert_eq!(*b.woke.lock().unwrap(), vec![2], "the other queue woke b");
        let mut again = WakeQ::new();
        assert!(again.add(a.clone()), "a woken thread can be queued again");
        again.wake_all();
        assert!(again.is_empty());
        assert_eq!(*a.woke.lock().unwrap(), vec![1, 1]);
    }
}
