//! Blocked lock requests: Linux's waiter trees (`flc_blocked_requests`, `flc_blocker`) and `blocked_hash` in one
//! list under one lock, as Linux keeps both under `blocked_lock_lock` (linux-7.3.1/fs/locks.c :740-892, the
//! deadlock walk :1086-1131).
//!
//! - A request that has to wait is linked under the lock in its way, or under one of that lock's waiters it
//!   conflicts with, level by level (`__locks_insert_block`): wake-ups then only reach requests that may go on.
//! - A lock that is deleted or cut wakes its direct waiters (`locks_wake_up_blocks`): they are unlinked and look
//!   again; their own waiters stay under them. A request that gets its lock hands its waiters to the new lock
//!   (`locks_move_blocks`); one that ends otherwise wakes them.
//! - The deadlock walk (`posix_locks_deadlock`) follows, from the owner of the lock in the way, that owner's
//!   newest hashed request up to the top of its tree; only requests whose blocker is a POSIX (not OFD) lock or
//!   request are hashed, as Linux.
//! - /proc/locks shows the trees under their locks (`locks_show`).

use super::{LockType, OwnerId};
use alloc::vec::Vec;
use uapi::ab::errno_more::ENOLCK;
use vfs::Errno;

/// A request's key: its owner and the number it got when it was linked (later links have higher numbers, so a
/// blocker's waiters are in the order they blocked).
pub(super) type Key = (OwnerId, u64);

/// What a request waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Blocker {
    /// A held lock (its id; its owner for the deadlock walk).
    Lock { id: u64, owner: OwnerId },
    /// Another blocked request.
    Waiter(Key),
}

/// The three kinds /proc/locks names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Posix,
    Ofd,
    Flock,
}

/// One blocked request.
#[derive(Clone, Debug)]
pub(super) struct Waiter {
    /// The inode's key in the node table.
    pub(super) node: usize,
    pub(super) kind: Kind,
    pub(super) typ: LockType,
    pub(super) start: i64,
    pub(super) end: i64,
    pub(super) pid: i32,
    /// None once it was woken (it looks again; its own waiters stay under it until then).
    pub(super) blocker: Option<Blocker>,
    /// In `blocked_hash`: linked under a POSIX (not OFD) lock or request.
    pub(super) hashed: bool,
}

#[derive(Default)]
pub(super) struct Blocked {
    list: Vec<(Key, Waiter)>,
}

/// `locks_conflict` of two waiting requests (`posix_locks_conflict` and `flock_locks_conflict` alike: a flock
/// request's owner is its open file and its range the whole file).
fn waiters_conflict(a: (OwnerId, &Waiter), b: (OwnerId, &Waiter)) -> bool {
    a.0 != b.0 && super::list::overlap((a.1.start, a.1.end), (b.1.start, b.1.end)) && super::list::conflicts(a.1.typ, b.1.typ)
}

impl Blocked {
    pub(super) const fn new() -> Blocked {
        Blocked { list: Vec::new() }
    }

    fn get(&self, k: Key) -> Option<&Waiter> {
        self.list.iter().find(|(x, _)| *x == k).map(|(_, w)| w)
    }

    /// The first of `b`'s waiters linked after number `after` (in link order).
    pub(super) fn next_child(&self, b: Blocker, after: u64) -> Option<(Key, &Waiter)> {
        self.list.iter().filter(|(k, w)| w.blocker == Some(b) && k.1 > after).min_by_key(|(k, _)| k.1).map(|(k, w)| (*k, w))
    }

    /// Whether request `k` still waits for something.
    pub(super) fn linked(&self, k: Key) -> bool {
        self.get(k).is_some_and(|w| w.blocker.is_some())
    }

    /// Whether any request waits on the inode `node` (linked or not: it will look again).
    pub(super) fn any_on(&self, node: usize) -> bool {
        self.list.iter().any(|(_, w)| w.node == node)
    }

    /// Entries of requests on the inode `node` (tests: one per blocked request).
    #[cfg(test)]
    pub(super) fn list_on(&self, node: usize) -> usize {
        self.list.iter().filter(|(_, w)| w.node == node).count()
    }

    /// Requests waiting now.
    pub(super) fn waiting(&self) -> usize {
        self.list.iter().filter(|(_, w)| w.blocker.is_some()).count()
    }

    /// `__locks_wake_up_blocks(b)`: `b`'s direct waiters are unlinked. True when there were any.
    pub(super) fn wake(&mut self, b: Blocker) -> bool {
        self.wake_where(|x| x == b)
    }

    /// `wake` for the held lock `id` (any owner).
    pub(super) fn wake_lock(&mut self, id: u64) -> bool {
        self.wake_where(|x| matches!(x, Blocker::Lock { id: i, .. } if i == id))
    }

    /// Unlinks the waiters whose blocker `of` names; true when there were any.
    fn wake_where(&mut self, of: impl Fn(Blocker) -> bool) -> bool {
        let mut any = false;
        for (_, w) in self.list.iter_mut().filter(|(_, w)| w.blocker.is_some_and(&of)) {
            w.blocker = None;
            w.hashed = false;
            any = true;
        }
        any
    }

    /// `__locks_insert_block`: links `w` (owner `me`) under `first` or, level by level, under the first of its
    /// waiters `w` conflicts with; `first_hashed` says whether `first` is a POSIX lock. The request's own waiters
    /// (from an earlier link, `old`) are woken and its old entry goes. ENOLCK without room for the entry.
    pub(super) fn link(&mut self, me: OwnerId, old: Option<Key>, mut w: Waiter, first: Blocker, first_hashed: bool, seq: u64) -> Result<Key, Errno> {
        if let Some(k) = old {
            self.remove(k);
        }
        self.list.try_reserve(1).map_err(|_| ENOLCK)?;
        let (mut b, mut hashed) = (first, first_hashed);
        let mut after = 0;
        while let Some((k, c)) = self.next_child(b, after) {
            if waiters_conflict((k.0, c), (me, &w)) {
                hashed = c.kind == Kind::Posix;
                b = Blocker::Waiter(k);
                after = 0;
            } else {
                after = k.1;
            }
        }
        w.blocker = Some(b);
        w.hashed = hashed;
        let key = (me, seq);
        self.list.push((key, w));
        Ok(key)
    }

    /// `locks_move_blocks`: `from`'s waiters now wait for the lock it became.
    pub(super) fn move_children(&mut self, from: Key, to: Blocker) {
        for (_, w) in self.list.iter_mut().filter(|(_, w)| w.blocker == Some(Blocker::Waiter(from))) {
            w.blocker = Some(to);
        }
    }

    /// `locks_delete_block`: request `k` ends; its waiters are woken. True when it had any.
    pub(super) fn remove(&mut self, k: Key) -> bool {
        let woke = self.wake(Blocker::Waiter(k));
        self.list.retain(|(x, _)| *x != k);
        woke
    }

    /// `what_owner_is_waiting_for`: the owner at the top of the tree of `owner`'s newest hashed request.
    fn waits_for(&self, owner: OwnerId) -> Option<OwnerId> {
        let (mut k, mut w) = self.list.iter().filter(|(k, w)| k.0 == owner && w.hashed).max_by_key(|(k, _)| k.1).map(|(k, w)| (*k, w))?;
        loop {
            match w.blocker {
                Some(Blocker::Lock { owner, .. }) => return Some(owner),
                Some(Blocker::Waiter(p)) => match self.get(p) {
                    Some(pw) => (k, w) = (p, pw),
                    None => return Some(k.0),
                },
                None => return Some(k.0),
            }
        }
    }

    /// `posix_locks_deadlock`: whether `me` waiting for a lock of `blocker` closes a circle of waiting owners
    /// (at most `MAX_DEADLK_ITERATIONS` steps, as Linux).
    pub(super) fn deadlock(&self, me: OwnerId, blocker: OwnerId) -> bool {
        let mut cur = blocker;
        let mut i = 0;
        while let Some(next) = self.waits_for(cur) {
            if i > super::MAX_DEADLK_ITERATIONS {
                return false;
            }
            i += 1;
            if next == me {
                return true;
            }
            cur = next;
        }
        false
    }
}
