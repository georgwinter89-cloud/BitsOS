//! NW-7: per-connection wake-ups, Linux's `sk_data_ready`/`sk_write_space` on the socket's own wait queue
//! (linux-7.3.1/net/core/sock.c:3659 `sock_def_readable`). smoltcp (feature `async`) calls a connection's waker
//! when data arrived, room came free or the state changed; the waker only queues the connection on the stack's
//! list, and the poll round wakes the list once no card's lock is held. Before NW-7 every round with
//! traffic woke every waiting kernel connection, and each one took the card's lock to look: with 64 downloads on
//! 16 CPUs that kept the lock busy and a new connection (MCP) waited seconds.

use alloc::sync::Arc;
use alloc::task::Wake;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use core::task::Waker;
use crate::sockq::{self, SockQueue};
use ksync::{SpinLock, WaitQueue};

klog::counter!(pub SOCK_WAKES, "net.sock_wakes");

/// A wait for a change is cut into slices this long (B4); a slice that ends without a wake just looks again,
/// so a change smoltcp does not report (none known) costs at most this much.
pub(crate) const WAKE_SLICE_NS: u64 = 100_000_000;

/// The connections smoltcp woke since the last round.
pub(crate) struct WakeList {
    q: SpinLock<Vec<Arc<SockWake>>>,
    /// A round woke more connections than the list had room for.
    short: AtomicBool,
}

/// Room the list starts with (one round takes `RX_BUDGET` frames).
const FIRST_ROOM: usize = 64;

impl WakeList {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(WakeList { q: SpinLock::named("net.iface.wakes", Vec::with_capacity(FIRST_ROOM)), short: AtomicBool::new(false) })
    }

    /// Wakes every queued connection (called with no card's lock held), each on its own queue and, for a
    /// program's connection, its socket's queue.
    pub(crate) fn fire_all(&self) {
        let mut l = self.q.lock();
        if l.is_empty() {
            return;
        }
        SOCK_WAKES.add(l.len() as u64);
        for w in l.drain(..) {
            w.fire();
        }
        let room = l.capacity();
        drop(l);
        if self.short.swap(false, Ordering::AcqRel) {
            self.make_room(room * 2);
        }
    }

    /// Room for `want` connections, made with the lock dropped: the list is filled under a card's lock, where it
    /// must not grow (513 woken connections would ask for two pages there). Without memory it stays as it is.
    fn make_room(&self, want: usize) {
        let mut spare = ksync::Spare::new();
        loop {
            let mut l = self.q.lock();
            let more = want.saturating_sub(l.len());
            if spare.fits(&mut *l, more) {
                return;
            }
            drop(l);
            if spare.grow().is_err() {
                return;
            }
        }
    }
}

/// One connection's wake-up: a change counter its kernel waiters compare against, the queue they sleep on, and the
/// queue of the program socket that owns it.
pub(crate) struct SockWake {
    list: Arc<WakeList>,
    /// A program's socket: its own queue, woken with the connection's (Linux `sk->sk_wq`).
    prog: SockQueue,
    /// The keys of the wakes since the last fire (`Keyed`), for the program socket's subscribers.
    key: AtomicU32,
    queued: AtomicBool,
    seq: AtomicU64,
    wq: WaitQueue,
}

/// What smoltcp's receive waker reports: data came in. smoltcp calls it on a state change too (`set_state`), so
/// it also carries RDHUP, which a FIN sets; a watcher of RDHUP alone is otherwise only woken by a state change.
const RECV_KEY: u32 = sockq::READ | vfs::poll::Events::RDHUP;

impl SockWake {
    pub(crate) fn new(list: Arc<WakeList>) -> Arc<Self> {
        Arc::new(SockWake { list, prog: SockQueue::new(), key: AtomicU32::new(0), queued: AtomicBool::new(false), seq: AtomicU64::new(0), wq: WaitQueue::new() })
    }

    /// smoltcp's two wakers for this connection (receive, send): each tells the program socket what changed,
    /// as Linux's `sk_data_ready` and `sk_write_space` wake with their own key.
    pub(crate) fn wakers(self: &Arc<Self>) -> (Waker, Waker) {
        let w = |key| Waker::from(Arc::new(Keyed { w: self.clone(), key }));
        (w(RECV_KEY), w(sockq::WRITE))
    }

    /// The program socket that owns the connection (`Conn::set_wait_queue`).
    pub(crate) fn set_prog(&self, q: Arc<vfs::poll::PollQueue>) {
        self.prog.attach(q);
    }

    /// The change counter: read it before looking at the connection, then `wait` for it to move.
    pub(crate) fn seq(&self) -> u64 {
        self.seq.load(Ordering::Acquire)
    }

    /// A change of the connection's state (a reset by another thread): every waiter and subscriber looks
    /// (`sk_state_change`).
    pub(crate) fn changed(&self) {
        self.key.fetch_or(RECV_KEY | sockq::WRITE, Ordering::AcqRel);
        self.fire();
    }

    /// Wakes the waiters now (the round's list, or no place on it); a program's socket also its queue, with the
    /// keys gathered since the last fire. smoltcp wakes both wakers on a state change and nothing tells the two
    /// apart, so a fire with both directions in it is taken as one and wakes every subscriber (Linux's
    /// `sk_state_change` has no key either).
    fn fire(&self) {
        self.queued.store(false, Ordering::Release);
        let key = self.key.swap(0, Ordering::AcqRel);
        self.seq.fetch_add(1, Ordering::AcqRel);
        if self.wq.waiter_count() > 0 {
            self.wq.wake_all();
        }
        let both = key & sockq::READ != 0 && key & sockq::WRITE != 0;
        self.prog.wake(if both { 0 } else { key });
    }

    /// Sleeps until the counter moved past `seen`, `stop()` holds, or `timeout_ns` passed.
    pub(crate) fn wait(&self, seen: u64, timeout_ns: u64, stop: impl Fn() -> bool) -> bool {
        self.wq.wait_until_timeout(|| self.seq() != seen || stop(), timeout_ns.max(1))
    }

    /// Called by smoltcp under the card's lock (through `Keyed`): only queues (once until fired), and never makes
    /// the list larger there. Without room in it the connection is woken at once (it then waits for the lock
    /// like before NW-7) and the round makes twice the room for the next time (`fire_all`). A wake neither
    /// allocates nor frees (`vfs::poll`'s callback rule), so a program socket's queue may be woken here too.
    fn queue(self: &Arc<Self>, key: u32) {
        self.key.fetch_or(key, Ordering::AcqRel);
        if self.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut l = self.list.q.lock();
        if l.len() < l.capacity() {
            l.push(self.clone());
        } else {
            drop(l);
            self.list.short.store(true, Ordering::Release);
            self.fire();
        }
    }
}

/// One of a connection's smoltcp wakers (`SockWake::wakers`) with the key it reports.
struct Keyed {
    w: Arc<SockWake>,
    key: u32,
}

impl Wake for Keyed {
    fn wake(self: Arc<Self>) {
        self.w.queue(self.key);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.w.queue(self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// More connections wake in one round than the list holds: under the card's lock the list keeps its size
    /// and the ones without a place are woken at once; the round then doubles the room, and the same burst
    /// fits the next time.
    #[test]
    fn a_burst_never_grows_the_list_where_it_is_filled() {
        let list = WakeList::new();
        let socks: Vec<Arc<SockWake>> = (0..3 * FIRST_ROOM).map(|_| SockWake::new(list.clone())).collect();
        let wakers: Vec<Waker> = socks.iter().map(|s| s.wakers().0).collect();
        let mut room = list.q.lock().capacity();
        assert!(room >= FIRST_ROOM);
        for round in 0..4u64 {
            for w in &wakers {
                w.wake_by_ref();
            }
            let queued = room.min(socks.len());
            // A queued connection that wakes again is not queued twice.
            for w in &wakers[..queued] {
                w.wake_by_ref();
            }
            let l = list.q.lock();
            assert_eq!(l.capacity(), room, "round {round}: the list grew while it was filled");
            assert_eq!(l.len(), queued, "each connection once, as many as fit");
            drop(l);
            // The ones without a place were woken at once; the others wait for the round.
            let woken = socks.iter().filter(|s| s.seq() == round + 1).count();
            assert_eq!(woken, socks.len() - queued, "round {round}");
            list.fire_all();
            assert!(socks.iter().all(|s| s.seq() == round + 1), "round {round}: every connection woken exactly once");
            let now = list.q.lock().capacity();
            assert!(if queued < socks.len() { now >= 2 * room } else { now == room }, "round {round}: {room} -> {now}");
            room = now;
        }
        assert!(room >= socks.len(), "the burst fits by now");
    }

    /// A program's connection wakes its own socket's queue, never another socket's: from the round's list, and at
    /// once when it found no place there (the queue's subscribers run without allocating, so that is allowed
    /// under the card's lock).
    #[test]
    fn a_program_connection_wakes_its_own_socket_only() {
        let list = WakeList::new();
        let room = list.q.lock().capacity();
        let kernel: Vec<Arc<SockWake>> = (0..room).map(|_| SockWake::new(list.clone())).collect();
        let (mine, other) = (Arc::new(vfs::poll::PollQueue::new()), Arc::new(vfs::poll::PollQueue::new()));
        let prog = SockWake::new(list.clone());
        prog.set_prog(mine.clone());
        let idle = SockWake::new(list.clone());
        idle.set_prog(other.clone());
        prog.wakers().0.wake_by_ref();
        assert_eq!(mine.seq(), 0, "queued: the round wakes it");
        list.fire_all();
        assert_eq!((mine.seq(), other.seq()), (1, 0), "the round woke this socket's queue alone");
        for s in &kernel {
            s.wakers().0.wake_by_ref();
        }
        assert_eq!(list.q.lock().len(), room, "the list is full");
        prog.wakers().0.wake_by_ref();
        assert_eq!((mine.seq(), prog.seq()), (2, 2), "without a place it was woken at once");
        list.fire_all();
        assert_eq!((mine.seq(), other.seq()), (2, 0), "once more, and still only this socket");
    }

    /// The keys the program socket's subscribers get (Linux `sock_def_readable`, `sk_stream_write_space`,
    /// `sk_state_change`): data in wakes with the read key, room with the write key, both in one round or a reset
    /// with none (every subscriber looks). An EPOLLET reader is thus not queued again by room for writing.
    #[test]
    fn a_program_socket_is_woken_with_the_key_of_what_changed() {
        struct Keys(ksync::SpinLock<Vec<u32>>);
        impl vfs::poll::PollWaker for Keys {
            fn poll_wake(&self, key: u32, _depth: u32) -> bool {
                self.0.lock().push(key);
                true
            }
        }
        let list = WakeList::new();
        let q = Arc::new(vfs::poll::PollQueue::new());
        let keys = Arc::new(Keys(ksync::SpinLock::new(Vec::new())));
        q.subscribe(1, u32::MAX, keys.clone()).unwrap();
        let c = SockWake::new(list.clone());
        c.set_prog(q.clone());
        let (recv, send) = c.wakers();
        recv.wake_by_ref();
        list.fire_all();
        send.wake_by_ref();
        list.fire_all();
        recv.wake_by_ref();
        send.wake_by_ref();
        list.fire_all();
        c.changed();
        assert_eq!(*keys.0.lock(), alloc::vec![RECV_KEY, sockq::WRITE, 0, 0]);
    }
}
