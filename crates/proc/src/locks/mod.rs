//! File locks (AB-5, W53 FS): POSIX record locks and open-file-description (OFD) locks of fcntl(2), and flock(2)
//! locks, after linux-7.3.1/fs/locks.c.
//!
//! - **Owners.** A POSIX lock belongs to the fd table (`fl_owner = current->files`): threads and CLONE_FILES
//!   processes share them, fork does not inherit them, and *any* close of an fd of the file by that table
//!   drops every lock the table holds on it (`filp_close` → `locks_remove_posix`; `closed`, `closed_files`,
//!   `release_owner` at the process's end). An OFD lock and a flock lock belong to the open file description
//!   (`fl_owner = filp`): dup'd and inherited fds share them, and they go with its last close.
//! - **Lists.** Each inode has a POSIX list (POSIX and OFD locks) and a flock list, kept apart as Linux keeps
//!   `flc_posix` and `flc_flock`: a flock lock never conflicts with a record lock. The POSIX list is in Linux's
//!   order (`list`), so F_GETLK reports the lock Linux reports.
//! - **Conflicts.** POSIX and OFD locks conflict when the owners differ, the ranges overlap and one of them is a
//!   write lock (`posix_locks_conflict`); flock locks when the open files differ and one is exclusive. A flock
//!   conversion drops the old lock first (a refused non-blocking one leaves none, as Linux).
//! - **Waits** (F_SETLKW, F_OFD_SETLKW, flock without LOCK_NB) are linked under the lock in their way
//!   (`blocked`) and sleep on the inode's wait queue until they were woken (the lock went or was cut), the
//!   caller is killed (EINTR), or a slice (B4) passed (a dead owner's locks are noticed then). A POSIX waiter
//!   that would wait for itself through a chain of waiting owners gets EDEADLK; OFD waiters are not part of
//!   that check, as on Linux.
//! - **Lifetime.** Locks name their owner weakly. The fd-table owner is released explicitly at every close
//!   path proc and vfs-sys see; an open file description's locks are dropped lazily once it is gone (every
//!   operation on the inode first drops the locks of dead owners, a waiter looks again every slice, /proc/locks
//!   drops them before it lists), so nothing in vfs has to call back at the last close. Linux drops them at the
//!   last close (`locks_remove_file`): a waiter behind them may start up to one slice later here.
//! - **Node lifetime.** An inode's node leaves the table only when it holds no lock and no request waits on it,
//!   and it is marked `dead` under its own lock in the same step (table lock held). Every operation that found
//!   a node looks at that mark after taking the node's lock and looks the inode up again if it is set, so no lock
//!   can land in a node that nobody else would see (review AB-5 finding 1).
//!
//! Locks: `proc.locks` (the inode table) > `proc.locks.node` (one inode) > `proc.locks.blocked`; none is held
//! across a wait or an allocation of another subsystem's lock.

mod blocked;
mod list;
mod status;
#[cfg(test)]
mod tests;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use blocked::{Blocked, Blocker, Key, Kind, Waiter};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use ksync::{SpinLock, WaitQueue};
use list::Lock;
use status::Row;
use uapi::ab::errno_more::ENOLCK;
use uapi::errno::*;
use vfs::{Errno, FdTable, File, Inode, OpenFile};

/// `OFFSET_MAX` (`LLONG_MAX`): a lock "to the end".
pub const OFFSET_MAX: i64 = i64::MAX;
/// `MAX_DEADLK_ITERATIONS` of fs/locks.c (a bound on the walk, not a count of things).
const MAX_DEADLK_ITERATIONS: usize = 10;
/// How long a waiter sleeps before it looks again by itself (dead owners are noticed then).
const SLICE_NS: u64 = 20_000_000;

klog::counter!(LOCKS_SET, "proc.locks_set");
klog::counter!(LOCK_WAITS, "proc.lock_waits");
klog::counter!(LOCK_DEADLOCKS, "proc.lock_deadlocks");
klog::counter!(LIST_NO_MEMORY, "proc.locks_list_no_memory");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockType {
    Read,
    Write,
    Unlock,
}

impl LockType {
    /// `F_RDLCK` 0, `F_WRLCK` 1, `F_UNLCK` 2.
    pub fn from_linux(t: i16) -> Option<LockType> {
        match t {
            0 => Some(LockType::Read),
            1 => Some(LockType::Write),
            2 => Some(LockType::Unlock),
            _ => None,
        }
    }
    pub fn linux(self) -> i16 {
        match self {
            LockType::Read => 0,
            LockType::Write => 1,
            LockType::Unlock => 2,
        }
    }
}

/// Who holds a lock (the address of the owner object, tagged so an fd table and an open file description can
/// never be taken for each other).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct OwnerId(usize, u8);

impl OwnerId {
    /// An open file description's (OFD and flock locks).
    fn is_file(self) -> bool {
        self.1 == 1
    }
}

#[derive(Clone)]
enum Alive {
    Files(Weak<FdTable>),
    File(Weak<OpenFile>),
}

impl Alive {
    fn alive(&self) -> bool {
        match self {
            Alive::Files(w) => w.strong_count() > 0,
            Alive::File(w) => w.strong_count() > 0,
        }
    }
}

/// The owner of a request.
#[derive(Clone)]
pub enum Owner {
    /// A POSIX lock of fd table `fds` made by process `pid` (F_GETLK reports it).
    Posix { fds: Arc<FdTable>, pid: u32 },
    /// An OFD lock of this open file description (F_GETLK reports pid -1).
    Ofd(Arc<OpenFile>),
}

impl Owner {
    fn id(&self) -> OwnerId {
        match self {
            Owner::Posix { fds, .. } => files_owner(fds),
            Owner::Ofd(f) => file_id(f),
        }
    }
    fn alive(&self) -> Alive {
        match self {
            Owner::Posix { fds, .. } => Alive::Files(Arc::downgrade(fds)),
            Owner::Ofd(f) => Alive::File(Arc::downgrade(f)),
        }
    }
    fn pid(&self) -> i32 {
        match self {
            Owner::Posix { pid, .. } => *pid as i32,
            Owner::Ofd(_) => -1,
        }
    }
    fn is_posix(&self) -> bool {
        matches!(self, Owner::Posix { .. })
    }
}

fn files_owner(fds: &Arc<FdTable>) -> OwnerId {
    OwnerId(Arc::as_ptr(fds) as usize, 0)
}

fn file_id(f: &Arc<OpenFile>) -> OwnerId {
    OwnerId(Arc::as_ptr(f) as usize, 1)
}

/// A lock that stands in a request's way (what F_GETLK reports).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub typ: LockType,
    pub start: i64,
    pub end: i64,
    /// The holder's process id in the initial pid namespace; -1 for an OFD lock.
    pub pid: i32,
}

impl Conflict {
    /// `l_len` as `posix_lock_to_flock` reports it: 0 for a lock to the end.
    pub fn len(&self) -> i64 {
        if self.end == OFFSET_MAX { 0 } else { self.end - self.start + 1 }
    }
}

#[derive(Default)]
struct State {
    posix: Vec<Lock>,
    flock: Vec<Lock>,
    /// The node left the table (set under this lock while the table lock is held, when it was empty). Whoever
    /// found the node before that and locks it afterwards must look it up again: a lock put into a node that
    /// left the table would be invisible to everybody else.
    dead: bool,
}

impl State {
    /// Drops the locks whose owner is gone and wakes their waiters; true if any went.
    fn purge(&mut self, b: &mut Blocked) -> bool {
        let gone_posix = remove_where(&mut self.posix, b, |l| !l.alive.alive());
        POSIX_LOCKS.fetch_sub(gone_posix, Ordering::Relaxed);
        let gone_flock = remove_where(&mut self.flock, b, |l| !l.alive.alive());
        gone_posix + gone_flock > 0
    }
}

/// Removes the locks `gone` names, waking each one's waiters; how many went.
fn remove_where(list: &mut Vec<Lock>, b: &mut Blocked, gone: impl Fn(&Lock) -> bool) -> usize {
    let before = list.len();
    list.retain(|l| {
        let g = gone(l);
        if g {
            b.wake_lock(l.id);
        }
        !g
    });
    before - list.len()
}

/// What keeps the inode (or the nameless object) a key stands for alive while it has locks: the key is its
/// address.
#[allow(dead_code, reason = "the Arcs are held only so the object stays alive while its address is the key")]
enum Keep {
    Inode(Arc<Inode>),
    Object(Arc<dyn File>),
}

struct Node {
    state: SpinLock<State>,
    /// Bumped at every change; waiters sleep until it moves.
    generation: AtomicU64,
    wq: WaitQueue,
    /// `st_dev` and `st_ino` as fstat of the locked file shows them (/proc/locks, fdinfo).
    dev: u64,
    ino: u64,
    _keep: Keep,
}

impl Node {
    fn changed(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.wq.wake_all();
    }
}

static NODES: SpinLock<BTreeMap<usize, Arc<Node>>> = SpinLock::named("proc.locks", BTreeMap::new());
/// POSIX and OFD locks held anywhere (so a process's end skips the walk when there are none).
static POSIX_LOCKS: AtomicUsize = AtomicUsize::new(0);
/// Every blocked request (`blocked`).
static BLOCKED: SpinLock<Blocked> = SpinLock::named("proc.locks.blocked", Blocked::new());
/// Numbers of inserted locks (their order in /proc/locks) and of linked requests; one sequence for both.
static SEQ: AtomicU64 = AtomicU64::new(1);

fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// The inode an open file locks (its name's inode; a nameless object such as a pipe end locks itself).
fn key_of(f: &OpenFile) -> (usize, Keep) {
    match f.inode() {
        Some(i) => (Arc::as_ptr(i) as *const u8 as usize, Keep::Inode(i.clone())),
        None => (Arc::as_ptr(&f.file) as *const u8 as usize, Keep::Object(f.file.clone())),
    }
}

fn node(f: &OpenFile, create: bool) -> Option<(usize, Arc<Node>)> {
    let (key, keep) = key_of(f);
    if let Some(n) = NODES.lock().get(&key) {
        return Some((key, n.clone()));
    }
    if !create {
        return None;
    }
    // Made with the table's lock released (fstat may take the inode's locks); a node another caller put in
    // meanwhile wins.
    let a = f.stat();
    let n = Arc::new(Node { state: SpinLock::named("proc.locks.node", State::default()), generation: AtomicU64::new(0), wq: WaitQueue::new(), dev: a.dev, ino: a.ino, _keep: keep });
    let mut t = NODES.lock();
    Some((key, t.entry(key).or_insert(n).clone()))
}

/// Removes node `key` from the table when it holds nothing and nobody waits on it. The node is marked dead under
/// its own lock while the table lock is held, so a caller that found it earlier sees that and looks again.
fn maybe_forget(key: usize, n: &Arc<Node>) {
    let gone = {
        let mut t = NODES.lock();
        forget_locked(&mut t, key, n)
    };
    drop(gone);
}

/// The removal of `maybe_forget` (table lock held by the caller).
fn forget_locked(t: &mut BTreeMap<usize, Arc<Node>>, key: usize, n: &Arc<Node>) -> Option<Arc<Node>> {
    if !t.get(&key).is_some_and(|x| Arc::ptr_eq(x, n)) {
        return None;
    }
    let mut s = n.state.lock();
    if !s.posix.is_empty() || !s.flock.is_empty() || s.dead || BLOCKED.lock().any_on(key) {
        return None;
    }
    s.dead = true;
    drop(s);
    t.remove(&key)
}

/// F_GETLK / F_OFD_GETLK (`posix_test_lock`): the first lock of another owner that conflicts with the
/// request (an unlock request: the caller's own overlapping lock), None when there is none.
pub fn test(f: &OpenFile, owner: &Owner, typ: LockType, start: i64, end: i64) -> Result<Option<Conflict>, Errno> {
    loop {
        let Some((key, n)) = node(f, false) else { return Ok(None) };
        let r = {
            let mut s = n.state.lock();
            if s.dead {
                continue;
            }
            if s.purge(&mut BLOCKED.lock()) {
                n.changed();
            }
            list::test_conflict(&s.posix, owner.id(), typ, (start, end)).map(|l| Conflict { typ: l.typ, start: l.start, end: l.end, pid: l.pid })
        };
        maybe_forget(key, &n);
        return Ok(r);
    }
}

/// A blocked request's entry in BLOCKED while it waits; when the request ends in any way the entry goes and the
/// requests waiting under it are woken (`locks_delete_block`).
struct Waiting {
    n: Arc<Node>,
    key: Option<Key>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(k) = self.key.take() {
            let s = self.n.state.lock();
            let woke = BLOCKED.lock().remove(k);
            drop(s);
            if woke {
                self.n.changed();
            }
        }
    }
}

/// One look of a request at the inode.
enum Step {
    Done(Result<(), Errno>),
    Wait,
}

/// The request as a lock and as a waiter.
struct Request<'a> {
    lock: Lock,
    kind: Kind,
    wait: bool,
    interrupted: &'a dyn Fn() -> bool,
}

impl Request<'_> {
    fn waiter(&self, node: usize) -> Waiter {
        let l = &self.lock;
        Waiter { node, kind: self.kind, typ: l.typ, start: l.start, end: l.end, pid: l.pid, blocker: None, hashed: false }
    }
}

/// One look of a request (`posix_step`, `flock_step`) with its waiter entry.
type StepFn = fn(&mut State, &mut Blocked, &Request<'_>, usize, &mut Option<Key>, &mut bool) -> Step;

/// Runs `step` under the inode's locks until it is done, sleeping between looks (`do_lock_file_wait`).
fn drive(f: &OpenFile, create: bool, r: &Request<'_>, step: StepFn) -> Result<(), Errno> {
    let mut waiting: Option<Waiting> = None;
    loop {
        let Some((key, n)) = node(f, create) else { return Ok(()) };
        let seen = n.generation.load(Ordering::Acquire);
        let st = {
            let mut s = n.state.lock();
            if s.dead {
                continue;
            }
            let mut b = BLOCKED.lock();
            let mut changed = s.purge(&mut b);
            let w = waiting.get_or_insert_with(|| Waiting { n: n.clone(), key: None });
            if w.key.is_none() {
                // The node a new entry will be linked in (an empty one may have been replaced meanwhile).
                w.n = n.clone();
            }
            // `wait_event_interruptible` looks at its condition before the signal: a request that was woken
            // tries again even with a signal pending (and gets the lock if it is free now).
            let st = match w.key {
                Some(k) if b.linked(k) => {
                    if (r.interrupted)() {
                        Step::Done(Err(EINTR))
                    } else {
                        Step::Wait
                    }
                }
                _ => step(&mut s, &mut b, r, key, &mut w.key, &mut changed),
            };
            if let (Step::Done(_), Some(k)) = (&st, w.key) {
                w.key = None;
                changed |= b.remove(k);
            }
            drop(b);
            if changed {
                n.changed();
            }
            st
        };
        match st {
            Step::Done(res) => {
                drop(waiting);
                maybe_forget(key, &n);
                return res;
            }
            Step::Wait => {
                LOCK_WAITS.inc();
                n.wq.wait_until_timeout(|| n.generation.load(Ordering::Acquire) != seen || (r.interrupted)(), SLICE_NS);
            }
        }
    }
}

/// Links the request under the lock `c` that stands in its way (after the deadlock check for a POSIX request);
/// `hashed`: `c` is a POSIX lock.
fn block(b: &mut Blocked, r: &Request<'_>, node: usize, me: &mut Option<Key>, c: Blocker, hashed: bool) -> Step {
    if !r.wait {
        return Step::Done(Err(EAGAIN));
    }
    if let (Kind::Posix, Blocker::Lock { owner, .. }) = (r.kind, c) {
        // No request waiting on this one may be found by the walk (`__locks_wake_up_blocks(request)`).
        if let Some(k) = *me {
            b.wake(Blocker::Waiter(k));
        }
        if b.deadlock(r.lock.owner, owner) {
            LOCK_DEADLOCKS.inc();
            klog::event!(Debug, "proc", "lock.deadlock"; "a POSIX lock wait would wait for itself: EDEADLK");
            return Step::Done(Err(EDEADLK));
        }
    }
    match b.link(r.lock.owner, me.take(), r.waiter(node), c, hashed, next_seq()) {
        Ok(k) => {
            *me = Some(k);
            Step::Wait
        }
        Err(e) => Step::Done(Err(e)),
    }
}

/// `posix_lock_inode` with the request's waiter entry `me`.
fn posix_step(s: &mut State, b: &mut Blocked, r: &Request<'_>, node: usize, me: &mut Option<Key>, changed: &mut bool) -> Step {
    let l = &r.lock;
    if l.typ != LockType::Unlock {
        if let Some(c) = list::first_conflict(&s.posix, l.owner, l.typ, (l.start, l.end)) {
            let (id, owner) = (c.id, c.owner);
            return block(b, r, node, me, Blocker::Lock { id, owner }, !owner.is_file());
        }
    }
    let Ok(a) = list::apply(&mut s.posix, l, &mut next_seq, &mut |id| *changed |= b.wake_lock(id)) else {
        return Step::Done(Err(ENOLCK));
    };
    if a.delta >= 0 {
        POSIX_LOCKS.fetch_add(a.delta.unsigned_abs(), Ordering::Relaxed);
    } else {
        POSIX_LOCKS.fetch_sub(a.delta.unsigned_abs(), Ordering::Relaxed);
    }
    *changed |= a.changed;
    if l.typ != LockType::Unlock {
        LOCKS_SET.inc();
    }
    if let (Some(k), Some(new)) = (*me, a.became) {
        b.move_children(k, Blocker::Lock { id: new, owner: l.owner });
    }
    Step::Done(Ok(()))
}

/// F_SETLK/F_SETLKW and the OFD variants (`posix_lock_inode` + `do_lock_file_wait`): sets or clears the
/// owner's lock on `[start, end]` of `f`'s inode. EAGAIN when another owner's lock is in the way and `wait` is
/// false; with `wait` it sleeps until it can (EDEADLK for a POSIX circle, EINTR once `interrupted`).
pub fn set(f: &Arc<OpenFile>, owner: &Owner, typ: LockType, start: i64, end: i64, wait: bool, interrupted: &dyn Fn() -> bool) -> Result<(), Errno> {
    let kind = if owner.is_posix() { Kind::Posix } else { Kind::Ofd };
    let lock = Lock { id: 0, owner: owner.id(), alive: owner.alive(), file: Arc::downgrade(f), typ, start, end, pid: owner.pid() };
    drive(f, typ != LockType::Unlock, &Request { lock, kind, wait, interrupted }, posix_step)
}

/// `flock_lock_inode` with the request's waiter entry `me`.
fn flock_step(s: &mut State, b: &mut Blocked, r: &Request<'_>, node: usize, me: &mut Option<Key>, changed: &mut bool) -> Step {
    let l = &r.lock;
    if let Some(i) = s.flock.iter().position(|x| x.owner == l.owner) {
        if s.flock[i].typ == l.typ {
            return Step::Done(Ok(()));
        }
        let old = s.flock.remove(i);
        b.wake_lock(old.id);
        *changed = true;
    }
    if l.typ == LockType::Unlock {
        return Step::Done(Ok(()));
    }
    if let Some(c) = s.flock.iter().find(|x| x.owner != l.owner && list::conflicts(x.typ, l.typ)) {
        let (id, owner) = (c.id, c.owner);
        return block(b, r, node, me, Blocker::Lock { id, owner }, false);
    }
    if s.flock.try_reserve(1).is_err() {
        return Step::Done(Err(ENOLCK));
    }
    let new = Lock { id: next_seq(), ..l.clone() };
    if let Some(k) = *me {
        b.move_children(k, Blocker::Lock { id: new.id, owner: l.owner });
    }
    s.flock.push(new);
    *changed = true;
    LOCKS_SET.inc();
    Step::Done(Ok(()))
}

/// flock(2) (`flock_lock_inode` + `flock_lock_inode_wait`): one lock per open file description. Asking for the
/// type it holds changes nothing; another type (or an unlock) first drops the one it holds, so a refused
/// non-blocking conversion leaves none (Linux). EAGAIN (EWOULDBLOCK) without `wait` when another description's
/// lock is in the way, else a wait (EINTR once `interrupted`). `pid`: the caller's (/proc/locks shows it).
pub fn flock(f: &Arc<OpenFile>, typ: LockType, pid: u32, wait: bool, interrupted: &dyn Fn() -> bool) -> Result<(), Errno> {
    let lock = Lock { id: 0, owner: file_id(f), alive: Alive::File(Arc::downgrade(f)), file: Arc::downgrade(f), typ, start: 0, end: OFFSET_MAX, pid: pid as i32 };
    drive(f, typ != LockType::Unlock, &Request { lock, kind: Kind::Flock, wait, interrupted }, flock_step)
}

/// A close of an fd of `f` by fd table `fds` (`filp_close` → `locks_remove_posix`): the table's POSIX locks
/// on that inode go.
pub fn closed(fds: &Arc<FdTable>, f: &OpenFile) {
    if POSIX_LOCKS.load(Ordering::Relaxed) == 0 {
        return;
    }
    loop {
        let Some((key, n)) = node(f, false) else { return };
        let changed = {
            let mut s = n.state.lock();
            if s.dead {
                continue;
            }
            let mut b = BLOCKED.lock();
            let me = files_owner(fds);
            let gone = remove_where(&mut s.posix, &mut b, |l| l.owner == me);
            POSIX_LOCKS.fetch_sub(gone, Ordering::Relaxed);
            let purged = s.purge(&mut b);
            gone > 0 || purged
        };
        if changed {
            n.changed();
        }
        maybe_forget(key, &n);
        return;
    }
}

/// `closed` for each of `files` (execve's close-on-exec).
pub fn closed_files(fds: &Arc<FdTable>, files: &[Arc<OpenFile>]) {
    for f in files {
        closed(fds, f);
    }
}

/// The table's nodes, listed with its lock dropped for the room (under a spin lock the heap can neither
/// reclaim nor fall back to single frames, see `ksync::spare`); a table that grew meanwhile is asked again.
/// None without memory.
fn all_nodes() -> Option<Vec<(usize, Arc<Node>)>> {
    let mut nodes: Vec<(usize, Arc<Node>)> = Vec::new();
    loop {
        let want = {
            let t = NODES.lock();
            if t.len() <= nodes.capacity() {
                nodes.extend(t.iter().map(|(k, n)| (*k, n.clone())));
                return Some(nodes);
            }
            t.len()
        };
        nodes.try_reserve_exact(want).ok()?;
    }
}

/// The end of fd table `fds` (`exit_files` → every `filp_close`): all its POSIX locks go.
pub fn release_owner(fds: &Arc<FdTable>) {
    if POSIX_LOCKS.load(Ordering::Relaxed) == 0 {
        return;
    }
    let me = files_owner(fds);
    let Some(nodes) = all_nodes() else {
        klog::event!(Warn, "proc", "locks.release_no_memory"; "no memory to walk the lock table: the dead owner's locks go lazily");
        return;
    };
    for (key, n) in nodes {
        let changed = {
            let mut s = n.state.lock();
            let gone = remove_where(&mut s.posix, &mut BLOCKED.lock(), |l| l.owner == me);
            POSIX_LOCKS.fetch_sub(gone, Ordering::Relaxed);
            gone > 0
        };
        if changed {
            n.changed();
        }
        maybe_forget(key, &n);
    }
}

/// One held lock with the requests waiting under it, as /proc/locks shows them.
struct Listed {
    id: u64,
    row: Row,
    /// (level, request), in the order `locks_show` walks the tree.
    waiting: Vec<(usize, Row)>,
}

fn kind_of(l: &Lock, flock: bool) -> Kind {
    match (flock, l.owner.is_file()) {
        (true, _) => Kind::Flock,
        (false, true) => Kind::Ofd,
        (false, false) => Kind::Posix,
    }
}

fn row_of(n: &Node, kind: Kind, l: &Lock) -> Row {
    Row::new(kind, l.typ, l.pid, (n.dev, n.ino), (l.start, l.end))
}

/// The tree under lock `id` (depth first, a blocker's requests in the order they blocked: `locks_show`).
fn tree(n: &Node, b: &Blocked, id: u64, owner: OwnerId, out: &mut Vec<(usize, Row)>) -> Result<(), Errno> {
    // The path from the root: (blocker, the last of its requests shown).
    let mut path: Vec<(Blocker, u64)> = Vec::new();
    path.try_reserve(1).map_err(|_| ENOLCK)?;
    path.push((Blocker::Lock { id, owner }, 0));
    while let Some(&(at, after)) = path.last() {
        let Some((k, w)) = b.next_child(at, after) else {
            path.pop();
            continue;
        };
        out.try_reserve(1).map_err(|_| ENOLCK)?;
        out.push((path.len(), Row::new(w.kind, w.typ, w.pid, (n.dev, n.ino), (w.start, w.end))));
        if let Some(last) = path.last_mut() {
            last.1 = k.1;
        }
        path.try_reserve(1).map_err(|_| ENOLCK)?;
        path.push((Blocker::Waiter(k), 0));
    }
    Ok(())
}

/// Every held lock of node `n` with its waiters, into `out`.
fn list_node(n: &Node, out: &mut Vec<Listed>) -> Result<(), Errno> {
    let mut s = n.state.lock();
    if s.dead {
        return Ok(());
    }
    let mut b = BLOCKED.lock();
    if s.purge(&mut b) {
        n.changed();
    }
    let all = s.posix.iter().map(|l| (kind_of(l, false), l)).chain(s.flock.iter().map(|l| (kind_of(l, true), l)));
    for (kind, l) in all {
        let mut waiting = Vec::new();
        tree(n, &b, l.id, l.owner, &mut waiting)?;
        out.try_reserve(1).map_err(|_| ENOLCK)?;
        out.push(Listed { id: l.id, row: row_of(n, kind, l), waiting });
    }
    Ok(())
}

/// /proc/locks (`locks_show`): every lock, newest first (`status` names the one difference from Linux), each
/// followed by the requests waiting for it. `translate`: a pid of the initial namespace as the reader numbers
/// it (0: not visible; such a lock is left out and its number is used up all the same, as Linux).
pub fn proc_locks(translate: &dyn Fn(u32) -> u32) -> String {
    let mut all = Vec::new();
    let listed = all_nodes().ok_or(ENOLCK).and_then(|nodes| nodes.iter().try_for_each(|(_, n)| list_node(n, &mut all)));
    if listed.is_err() {
        LIST_NO_MEMORY.inc();
        klog::event!(Warn, "proc", "locks.list_no_memory"; "no memory for the whole lock list: /proc/locks shows part of it");
    }
    all.sort_unstable_by(|a, b| b.id.cmp(&a.id));
    let mut out = String::new();
    for (i, l) in all.iter().enumerate() {
        let pos = i as u64 + 1;
        let pid = status::shown_pid(&l.row, translate);
        if pid == 0 {
            continue;
        }
        status::status(&mut out, pos, 0, &l.row, pid);
        for (level, w) in &l.waiting {
            status::status(&mut out, pos, *level, w, status::shown_pid(w, translate));
        }
    }
    out
}

/// fdinfo's `lock:` lines (`show_fd_locks`): the flock locks, then the POSIX and OFD locks, that were set
/// through open file `f` and belong to fd table `fds` or to `f` itself.
pub fn fdinfo(f: &Arc<OpenFile>, fds: &Arc<FdTable>, translate: &dyn Fn(u32) -> u32) -> String {
    let mut out = String::new();
    let Some((_, n)) = node(f, false) else { return out };
    let s = n.state.lock();
    let (files, me) = (files_owner(fds), file_id(f));
    let mine = |l: &&Lock| core::ptr::eq(l.file.as_ptr(), Arc::as_ptr(f)) && (l.owner == files || l.owner == me);
    let all = s.flock.iter().filter(mine).map(|l| (kind_of(l, true), l)).chain(s.posix.iter().filter(mine).map(|l| (kind_of(l, false), l)));
    for (i, (kind, l)) in all.enumerate() {
        let r = row_of(&n, kind, l);
        out.push_str("lock:\t");
        status::status(&mut out, i as u64 + 1, 0, &r, status::shown_pid(&r, translate));
    }
    out
}

/// Inodes with locks or waiters (pub for syscall's ktests: a node never outlives its last lock).
pub fn inode_count() -> usize {
    NODES.lock().len()
}

/// Lock requests blocked now (pub for syscall's ktests: they wait until a request blocked).
pub fn blocked_requests() -> usize {
    BLOCKED.lock().waiting()
}

/// POSIX and OFD locks held system-wide (pub for syscall's ktests: an ended process leaves none).
pub fn posix_count() -> usize {
    POSIX_LOCKS.load(Ordering::Relaxed)
}
