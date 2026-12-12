//! The wait queue of the program socket that owns a kernel-side object (Linux `sk->sk_wq`, woken by
//! `sock_def_readable`, `sk_write_space` and `sk_state_change`, linux-7.3.1/net/core/sock.c:3659): a connection,
//! a loopback pipe end, an accept queue or a datagram queue wakes its own socket's sleepers and poll/epoll
//! subscribers, never every program socket. Wakes may come from a card's poll round, under its lock, or from a
//! socket call; they never allocate or free (the socket's `PollQueue` is held here, the `Arc` dropped with the
//! object).

use alloc::sync::Arc;
use vfs::poll::{Events, PollQueue};

/// `sock_def_readable`'s key (net/core/sock.c): data, or a connection to accept, came in.
pub(crate) const READ: u32 = Events::IN | Events::PRI | Events::RDNORM | Events::RDBAND;
/// `sk_stream_write_space`'s key (net/core/stream.c): room to write came free.
pub(crate) const WRITE: u32 = Events::OUT | Events::WRNORM | Events::WRBAND;

pub(crate) struct SockQueue(ksync::Once<Arc<PollQueue>>);

impl SockQueue {
    pub(crate) const fn new() -> Self {
        SockQueue(ksync::Once::new())
    }

    /// The owning socket names its queue. An object belongs to one socket for its whole life, so the first name
    /// stays (the same socket may name it again).
    pub(crate) fn attach(&self, q: Arc<PollQueue>) {
        self.0.get_or_init(|| q);
    }

    /// Wakes the owner's sleepers and, of its poll/epoll subscribers, those whose interest meets `key` (of the
    /// EPOLLEXCLUSIVE ones only one, Linux `wake_up_interruptible_sync_poll`); key 0 is a state change and wakes
    /// every one (`sk_state_change`). A few atomics without any; nothing before `attach`: no program waits on the
    /// object then.
    pub(crate) fn wake(&self, key: u32) {
        if let Some(q) = self.0.get() {
            if key == 0 { q.wake_all() } else { q.wake_poll(key) }
        }
    }
}
