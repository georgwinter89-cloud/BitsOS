//! Which threads a signal change must wake (Linux `signal_wake_up` for each), gathered under the signal lock
//! and kicked by the caller after it (`Group::kick`).

use alloc::vec::Vec;

/// Which threads a change must wake (their kernel threads' ids): the caller kicks them outside the lock
/// (`Group::kick`). Linux's `signal_wake_up` never allocates and so never loses a wake: the first thread is kept
/// inline (a signal for one thread allocates nothing), and when there is no memory for one more, `all` asks the
/// caller to kick every thread of the group instead (counted): a thread whose flag is set is always woken.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wake {
    first: u64,
    more: Vec<u64>,
    all: bool,
}

klog::counter!(KICK_ALL, "signal.kick_all_no_memory");

impl Wake {
    pub(super) fn add(&mut self, kthread: u64) {
        if kthread == 0 || self.all || self.first == kthread || self.more.contains(&kthread) {
            return;
        }
        if self.first == 0 {
            self.first = kthread;
        } else if self.more.try_reserve(1).is_ok() {
            self.more.push(kthread);
        } else {
            KICK_ALL.inc();
            self.all = true;
            self.more = Vec::new();
        }
    }
    pub fn is_empty(&self) -> bool {
        self.first == 0 && !self.all
    }
    /// Every thread of the group is to be kicked (no memory for the list).
    pub fn all(&self) -> bool {
        self.all
    }
    /// The kernel threads to kick (when not `all`).
    pub fn kthreads(&self) -> impl Iterator<Item = u64> + '_ {
        (self.first != 0).then_some(self.first).into_iter().chain(self.more.iter().copied())
    }
}
