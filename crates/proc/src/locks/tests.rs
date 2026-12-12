//! Host tests of the lock table: Linux's list order and merges (`posix_lock_inode`), conflicts, F_GETLK with
//! F_UNLCK, the waiter trees and the deadlock walk, the /proc/locks lines, dead owners and node lifetime.
use super::blocked::{Blocked, Blocker, Kind, Waiter};
use super::list::{self, Lock};
use super::status::{self, Row};
use super::*;
use alloc::string::String;
use alloc::vec;

fn lock(o: usize, t: LockType, a: i64, b: i64) -> Lock {
    Lock { id: 0, owner: OwnerId(o, 0), alive: Alive::Files(Weak::new()), file: Weak::new(), typ: t, start: a, end: b, pid: o as i32 }
}

/// Puts `req` in as `posix_step` does (no conflict check); returns the ids of the locks whose waiters were woken.
fn put(list: &mut Vec<Lock>, req: Lock, next: &mut u64) -> Vec<u64> {
    let mut woken = Vec::new();
    list::apply(list, &req, &mut || {
        *next += 1;
        *next
    }, &mut |id| woken.push(id))
    .expect("room on the host");
    woken
}

fn ranges(list: &[Lock]) -> Vec<(usize, LockType, i64, i64)> {
    list.iter().map(|l| (l.owner.0, l.typ, l.start, l.end)).collect()
}

use LockType::{Read as R, Unlock as U, Write as W};

#[test]
fn unlock_splits_and_trims() {
    let (mut l, mut n) = (Vec::new(), 0);
    put(&mut l, lock(1, W, 0, 99), &mut n);
    let first = l[0].id;
    put(&mut l, lock(1, U, 10, 19), &mut n);
    assert_eq!(ranges(&l), vec![(1, W, 0, 9), (1, W, 20, 99)]);
    assert_eq!(l[1].id, first, "the right part is the old lock; the left part is a new copy");
    put(&mut l, lock(1, U, 0, 4), &mut n);
    assert_eq!(ranges(&l), vec![(1, W, 5, 9), (1, W, 20, 99)]);
    let before = ranges(&l);
    put(&mut l, lock(2, U, 0, OFFSET_MAX), &mut n);
    assert_eq!(ranges(&l), before, "another owner's unlock touches nothing");
    put(&mut l, lock(1, U, 0, OFFSET_MAX), &mut n);
    assert!(l.is_empty());
}

#[test]
fn same_type_merges_other_type_replaces() {
    let (mut l, mut n) = (Vec::new(), 0);
    put(&mut l, lock(1, R, 0, 9), &mut n);
    put(&mut l, lock(1, R, 10, 19), &mut n);
    assert_eq!(ranges(&l), vec![(1, R, 0, 19)], "adjacent read locks merge");
    put(&mut l, lock(1, W, 5, 9), &mut n);
    assert_eq!(ranges(&l), vec![(1, R, 0, 4), (1, W, 5, 9), (1, R, 10, 19)]);
    put(&mut l, lock(1, W, 20, OFFSET_MAX), &mut n);
    assert_eq!(ranges(&l).last(), Some(&(1, W, 20, OFFSET_MAX)));
    // A write lock over everything replaces all of them in place.
    put(&mut l, lock(1, W, 0, OFFSET_MAX), &mut n);
    assert_eq!(ranges(&l), vec![(1, W, 0, OFFSET_MAX)]);
}

/// Linux keeps an owner's locks together and puts a new owner's first lock at the end (posix_lock_inode
/// :1253-1350): F_GETLK reports the first conflicting lock in that order, not the lowest range.
#[test]
fn the_list_is_in_linux_order() {
    let (mut l, mut n) = (Vec::new(), 0);
    put(&mut l, lock(0xa, R, 10, 19), &mut n);
    put(&mut l, lock(0xb, R, 0, 9), &mut n);
    put(&mut l, lock(0xa, R, 30, 39), &mut n);
    assert_eq!(ranges(&l), vec![(0xa, R, 10, 19), (0xa, R, 30, 39), (0xb, R, 0, 9)]);
    let c = list::test_conflict(&l, OwnerId(0xc, 0), W, (0, 19)).unwrap();
    assert_eq!((c.owner.0, c.start, c.end), (0xa, 10, 19), "A's lock comes first, as on Linux");
    // The owner's own group stays sorted by start.
    put(&mut l, lock(0xa, R, 0, 4), &mut n);
    assert_eq!(ranges(&l)[..3], [(0xa, R, 0, 4), (0xa, R, 10, 19), (0xa, R, 30, 39)]);
}

#[test]
fn deleted_and_cut_locks_wake_their_waiters() {
    let (mut l, mut n) = (Vec::new(), 0);
    put(&mut l, lock(1, R, 0, 9), &mut n);
    put(&mut l, lock(1, R, 20, 29), &mut n);
    let (a, b) = (l[0].id, l[1].id);
    let woken = put(&mut l, lock(1, W, 5, 24), &mut n);
    assert_eq!(ranges(&l), vec![(1, R, 0, 4), (1, W, 5, 24), (1, R, 25, 29)]);
    assert!(woken.contains(&a) && woken.contains(&b), "both cut locks wake theirs: {woken:?}");
}

#[test]
fn conflicts_need_another_owner_overlap_and_a_writer() {
    let l = vec![lock(1, R, 0, 9), lock(2, W, 100, OFFSET_MAX)];
    assert!(list::first_conflict(&l, OwnerId(3, 0), R, (0, 50)).is_none(), "readers share");
    assert!(list::first_conflict(&l, OwnerId(1, 0), W, (0, 9)).is_none(), "own locks never conflict");
    let c = list::first_conflict(&l, OwnerId(3, 0), W, (5, 5)).unwrap();
    assert_eq!((c.typ, c.start, c.end, c.pid), (R, 0, 9, 1));
    let c = list::first_conflict(&l, OwnerId(3, 0), R, (1000, 1000)).unwrap();
    assert_eq!(Conflict { typ: c.typ, start: c.start, end: c.end, pid: c.pid }.len(), 0, "to the end: l_len 0");
    assert!(list::first_conflict(&l, OwnerId(3, 0), W, (10, 99)).is_none(), "the gap is free");
}

/// `posix_test_locks_conflict`: F_OFD_GETLK with F_UNLCK reports the caller's own overlapping lock.
#[test]
fn an_unlock_test_finds_the_callers_own_lock() {
    let l = vec![lock(2, W, 0, 9), lock(1, R, 5, 15)];
    let c = list::test_conflict(&l, OwnerId(1, 0), U, (0, 9)).unwrap();
    assert_eq!((c.owner.0, c.typ, c.start), (1, R, 5));
    assert!(list::test_conflict(&l, OwnerId(1, 0), U, (16, 20)).is_none());
}

#[test]
fn dead_owners_are_purged_and_wake_their_waiters() {
    let table = Arc::new(FdTable::new());
    let mut s = State::default();
    let mut b = Blocked::new();
    POSIX_LOCKS.fetch_add(2, Ordering::Relaxed);
    s.posix.push(Lock { id: 7, owner: files_owner(&table), alive: Alive::Files(Arc::downgrade(&table)), file: Weak::new(), typ: W, start: 0, end: 1, pid: 5 });
    s.posix.push(Lock { id: 8, ..lock(9, W, 2, 3) });
    let w = Waiter { node: 1, kind: Kind::Posix, typ: W, start: 2, end: 2, pid: 3, blocker: None, hashed: false };
    let k = b.link(OwnerId(3, 0), None, w, Blocker::Lock { id: 8, owner: OwnerId(9, 0) }, true, 100).unwrap();
    assert!(s.purge(&mut b), "the lock without a live owner went");
    assert_eq!(s.posix.len(), 1);
    assert!(!b.linked(k), "its waiter was woken");
    drop(table);
    assert!(s.purge(&mut b));
    assert!(s.posix.is_empty());
}

fn waiter(owner: usize, typ: LockType, a: i64, z: i64) -> (OwnerId, Waiter) {
    (OwnerId(owner, 0), Waiter { node: 1, kind: Kind::Posix, typ, start: a, end: z, pid: owner as i32, blocker: None, hashed: false })
}

/// `__locks_insert_block`: a request that conflicts with a waiter of the lock in its way waits under that
/// waiter; one that does not waits beside it.
#[test]
fn waiters_nest_under_the_waiters_they_conflict_with() {
    let mut b = Blocked::new();
    let root = Blocker::Lock { id: 1, owner: OwnerId(0xa, 0) };
    let (o, w) = waiter(0xb, W, 0, 9);
    let kb = b.link(o, None, w, root, true, 10).unwrap();
    let (o, w) = waiter(0xc, R, 20, 29);
    let kc = b.link(o, None, w, root, true, 11).unwrap();
    let (o, w) = waiter(0xd, R, 5, 5);
    let kd = b.link(o, None, w, root, true, 12).unwrap();
    assert_eq!(b.next_child(root, 0).map(|(k, _)| k), Some(kb));
    assert_eq!(b.next_child(root, kb.1).map(|(k, _)| k), Some(kc), "c conflicts with no waiter: beside b");
    assert!(b.next_child(root, kc.1).is_none());
    assert_eq!(b.next_child(Blocker::Waiter(kb), 0).map(|(k, _)| k), Some(kd), "d's read conflicts with b's write");
    // The lock goes: only its direct waiters wake; d stays under b.
    assert!(b.wake_lock(1));
    assert!(!b.linked(kb) && !b.linked(kc) && b.linked(kd));
    // b ends: d wakes.
    assert!(b.remove(kb));
    assert!(!b.linked(kd));
}

#[test]
fn deadlock_walk() {
    let mut b = Blocked::new();
    let (a, x, c) = (OwnerId(0xa, 0), OwnerId(0xb, 0), OwnerId(0xc, 0));
    // x waits for a lock of c, c for a lock of a.
    let (_, w) = waiter(0xb, W, 0, 0);
    b.link(x, None, w, Blocker::Lock { id: 1, owner: c }, true, 10).unwrap();
    let (_, w) = waiter(0xc, W, 1, 1);
    b.link(c, None, w, Blocker::Lock { id: 2, owner: a }, true, 11).unwrap();
    assert!(b.deadlock(a, x), "a waiting for x: x waits for c, c for a");
    assert!(!b.deadlock(OwnerId(0xd, 0), x));
    // OFD blockers are not hashed: the walk does not pass them.
    let mut o = Blocked::new();
    let (_, w) = waiter(0xb, W, 0, 0);
    o.link(x, None, w, Blocker::Lock { id: 1, owner: a }, false, 10).unwrap();
    assert!(!o.deadlock(a, x));
}

#[test]
fn two_waiters_of_one_owner_newest_first() {
    // Two threads of fd table x wait at once: one for y, then one for z. The walk follows x's newest request
    // (Linux's blocked_hash bucket, newest first); when it ends, the older one.
    let mut b = Blocked::new();
    let (x, y, z) = (OwnerId(0x10, 0), OwnerId(0x20, 0), OwnerId(0x30, 0));
    let (_, w) = waiter(0x10, W, 0, 0);
    b.link(x, None, w, Blocker::Lock { id: 1, owner: y }, true, 10).unwrap();
    let (_, w) = waiter(0x10, W, 5, 5);
    let newer = b.link(x, None, w, Blocker::Lock { id: 2, owner: z }, true, 11).unwrap();
    assert!(b.deadlock(z, x), "z waiting for x: x's newest request waits for z");
    assert!(!b.deadlock(y, x));
    b.remove(newer);
    assert!(b.deadlock(y, x), "x's remaining request waits for y");
}

fn row(kind: Kind, typ: LockType, start: i64, end: i64) -> Row {
    Row { kind, typ, pid: 1234, dev: vfs::abi::encode_dev(0, 0x2a), ino: 77, start, end }
}

/// `lock_get_status`'s columns, spaces as in fs/locks.c:2921-3014.
#[test]
fn status_lines_as_linux() {
    let mut s = String::new();
    status::status(&mut s, 1, 0, &row(Kind::Posix, W, 0, OFFSET_MAX), 1234);
    status::status(&mut s, 1, 1, &row(Kind::Posix, R, 5, 9), 99);
    status::status(&mut s, 1, 2, &row(Kind::Ofd, R, 5, 5), -1);
    status::status(&mut s, 2, 0, &row(Kind::Flock, W, 0, OFFSET_MAX), 1234);
    let want = "1: POSIX  ADVISORY  WRITE 1234 00:2a:77 0 EOF\n\
                1: -> POSIX  ADVISORY  READ 99 00:2a:77 5 9\n\
                1:  -> OFDLCK ADVISORY  READ -1 00:2a:77 5 5\n\
                2: FLOCK  ADVISORY  WRITE 1234 00:2a:77 0 EOF\n";
    assert_eq!(s, want);
    let r = Row { kind: Kind::Ofd, ..row(Kind::Ofd, R, 0, 1) };
    assert_eq!(status::shown_pid(&r, &|_| 7), -1, "OFD: -1");
    assert_eq!(status::shown_pid(&row(Kind::Posix, R, 0, 1), &|p| if p == 1234 { 3 } else { 0 }), 3, "the reader's number");
}

struct Dummy;
impl vfs::File for Dummy {
    fn read_at(&self, _pos: u64, _buf: &mut [u8]) -> Result<usize, Errno> {
        Ok(0)
    }
    fn write_at(&self, _pos: u64, buf: &[u8]) -> Result<usize, Errno> {
        Ok(buf.len())
    }
    fn mode(&self) -> u32 {
        0o100644
    }
}

#[test]
fn a_forgotten_node_is_dead_and_never_takes_locks() {
    let f = OpenFile::anon(Arc::new(Dummy), 2);
    let (key, stale) = node(&f, true).unwrap();
    maybe_forget(key, &stale);
    assert!(stale.state.lock().dead, "the empty node left the table and is marked");
    assert!(!NODES.lock().contains_key(&key));
    let fds = Arc::new(FdTable::new());
    let owner = Owner::Posix { fds: fds.clone(), pid: 7 };
    set(&f, &owner, W, 0, 9, false, &|| false).unwrap();
    assert!(stale.state.lock().posix.is_empty(), "the lock went into a live node");
    let (_, live) = node(&f, false).expect("a live node holds the lock");
    assert!(!Arc::ptr_eq(&live, &stale));
    let other = Owner::Posix { fds: Arc::new(FdTable::new()), pid: 8 };
    assert_eq!(test(&f, &other, R, 5, 5).unwrap().map(|c| c.pid), Some(7), "another owner sees it");
    assert_eq!(set(&f, &other, R, 5, 5, false, &|| false), Err(EAGAIN));
    // fdinfo shows the lock under the file it was set through, for its table only.
    assert_eq!(fdinfo(&f, &fds, &|p| p).lines().count(), 1);
    assert!(fdinfo(&f, &fds, &|p| p).starts_with("lock:\t1: POSIX  ADVISORY  WRITE 7 "));
    assert_eq!(fdinfo(&f, &Arc::new(FdTable::new()), &|p| p), "");
    // A node that is not empty is never forgotten.
    maybe_forget(key, &live);
    assert!(!live.state.lock().dead && NODES.lock().contains_key(&key));
    closed(&fds, &f);
    assert!(!NODES.lock().contains_key(&key), "the last lock's release removes the node");
    assert!(live.state.lock().dead);
}

#[test]
fn flock_beside_record_locks() {
    let f = OpenFile::anon(Arc::new(Dummy), 2);
    let g = OpenFile::anon(Arc::new(Dummy), 2);
    let fds = Arc::new(FdTable::new());
    flock(&f, W, 11, false, &|| false).unwrap();
    set(&f, &Owner::Posix { fds: fds.clone(), pid: 11 }, W, 0, OFFSET_MAX, false, &|| false).unwrap();
    let lines = fdinfo(&f, &fds, &|p| p);
    let kinds: Vec<&str> = lines.lines().map(|l| l.split_whitespace().nth(2).unwrap_or("")).collect();
    assert_eq!(kinds, vec!["FLOCK", "POSIX"], "flock first, then the record locks: {lines}");
    // Another open file of another object: nothing conflicts across objects.
    flock(&g, W, 12, false, &|| false).unwrap();
    flock(&f, U, 11, false, &|| false).unwrap();
    flock(&g, U, 12, false, &|| false).unwrap();
    closed(&fds, &f);
    assert_eq!(fdinfo(&f, &fds, &|p| p), "");
}

/// A blocked request keeps one entry while it sleeps through its slices, ends with EINTR when interrupted, and
/// leaves nothing behind; another one gets the lock when the holder lets go.
#[test]
fn a_waiter_keeps_one_entry_and_ends_on_interrupt() {
    extern crate std;
    use core::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};
    let f = OpenFile::anon(Arc::new(Dummy), 2);
    let holder = Owner::Posix { fds: Arc::new(FdTable::new()), pid: 21 };
    set(&f, &holder, W, 0, 9, false, &|| false).unwrap();
    let (key, _) = node(&f, false).unwrap();
    let on_node = || BLOCKED.lock().list_on(key);
    let stop = Arc::new(AtomicBool::new(false));
    let (f2, s2) = (f.clone(), stop.clone());
    let waiter = std::thread::spawn(move || {
        let me = Owner::Posix { fds: Arc::new(FdTable::new()), pid: 22 };
        set(&f2, &me, W, 0, 0, true, &|| s2.load(Ordering::SeqCst))
    });
    let until = Instant::now() + Duration::from_secs(10);
    while on_node() == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    // Several slices pass: still one entry.
    std::thread::sleep(Duration::from_millis(3 * SLICE_NS / 1_000_000));
    assert_eq!(on_node(), 1, "one waiting request, one entry");
    stop.store(true, Ordering::SeqCst);
    assert_eq!(waiter.join().unwrap(), Err(EINTR));
    assert_eq!(on_node(), 0, "the ended request left no entry");
    // A second waiter gets the lock at the holder's unlock.
    let f3 = f.clone();
    let waiter = std::thread::spawn(move || {
        let me = Owner::Posix { fds: Arc::new(FdTable::new()), pid: 23 };
        let r = set(&f3, &me, R, 0, 0, true, &|| false);
        (r, test(&f3, &Owner::Posix { fds: Arc::new(FdTable::new()), pid: 24 }, W, 0, 0).unwrap().map(|c| c.pid))
    });
    while on_node() == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    set(&f, &holder, U, 0, OFFSET_MAX, false, &|| false).unwrap();
    let (r, seen) = waiter.join().unwrap();
    assert_eq!(r, Ok(()));
    assert_eq!(seen, Some(23), "the waiter holds the lock now");
    assert_eq!(on_node(), 0);
}

/// A waiter that was woken looks again before it looks at its signal (`wait_event_interruptible` tests its
/// condition first): the holder's lock and the signal come in the same step (the holder's fd table goes and the
/// waiter's interrupt is "that table is gone"), and the waiter gets the lock instead of EINTR.
#[test]
fn a_woken_waiter_takes_the_lock_before_its_signal_counts() {
    extern crate std;
    use std::time::{Duration, Instant};
    let f = OpenFile::anon(Arc::new(Dummy), 2);
    let holder_fds = Arc::new(FdTable::new());
    set(&f, &Owner::Posix { fds: holder_fds.clone(), pid: 31 }, W, 0, 9, false, &|| false).unwrap();
    let (key, _) = node(&f, false).unwrap();
    let gone = Arc::downgrade(&holder_fds);
    let mine = Arc::new(FdTable::new());
    let (f2, m2) = (f.clone(), mine.clone());
    let waiter = std::thread::spawn(move || {
        let me = Owner::Posix { fds: m2, pid: 32 };
        set(&f2, &me, W, 0, 0, true, &|| gone.strong_count() == 0)
    });
    let until = Instant::now() + Duration::from_secs(10);
    while BLOCKED.lock().list_on(key) == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(BLOCKED.lock().list_on(key), 1, "the request waits");
    drop(holder_fds);
    assert_eq!(waiter.join().unwrap(), Ok(()), "the woken request got the lock");
    let other = Owner::Posix { fds: Arc::new(FdTable::new()), pid: 33 };
    assert_eq!(test(&f, &other, W, 0, 0).unwrap().map(|c| c.pid), Some(32));
    closed(&mine, &f);
}
