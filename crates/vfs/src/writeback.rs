//! Background write-back (FS-5): files whose page cache has a backend register here; `flush_all` writes
//! their dirty pages back through the backend's ordering hooks (`pagecache::Backend`). The flusher thread
//! (class Background, B4/FS-12) lives in `vfs-sys` and calls `flush_all` every few seconds; `sync(2)` and
//! `syncfs(2)` (FS-1b) will call it too. tmpfs files never register: they have nothing to write.
//!
//! The list holds weak references, so a registered file ends normally; dead entries are pruned on each pass.

use crate::pagecache::SyncKind;
use crate::dentry::FREEZE_DRAIN_NS;
use crate::{Errno, FsFreeze, SuperBlock};
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering, fence};
use ksync::{Spare, SpinLock, WaitQueue};
use uapi::errno::*;

/// Something with dirty data to write back (a file with a backend, later a whole file system).
pub trait Flush: Send + Sync {
    fn flush(&self, why: SyncKind) -> Result<(), Errno>;
    /// The last write-back before the devices stop (Reload, reboot, power-off), after every `flush`: a file
    /// system with a journal empties it and marks itself clean (ext4: `ext4_put_super`'s part, FS-8c), so the
    /// next kernel mounts without a replay. `Ok(true)` when it did something (counted in `Pass::flushed`).
    /// Default: nothing more than `flush`. It must not wait without a bound (a frozen volume stays as it is).
    fn stop(&self) -> Result<bool, Errno> {
        Ok(false)
    }
}

impl Flush for crate::inode::Inode {
    fn flush(&self, why: SyncKind) -> Result<(), Errno> {
        self.sync(why)
    }
}

static LIST: SpinLock<Vec<Weak<dyn Flush>>> = SpinLock::named("vfs.writeback.list", Vec::new());
/// Whole file systems (FS-7's FAT volume): their metadata and the device's cache, after the files.
static FS_LIST: SpinLock<Vec<Weak<dyn Flush>>> = SpinLock::named("vfs.writeback.fs", Vec::new());

// The flusher's passes, each counted once it has let go of its files (`pass_done`); sync(2), snapshots and a
// stop's write-back call `flush_all` without counting. Writers over the dirty limit wait for it to rise.
klog::counter!(FLUSH_PASSES, "vfs.writeback.passes");
klog::counter!(FLUSH_ERRORS, "vfs.writeback.errors");

/// Registers `w` for background write-back (ENOMEM when the list cannot grow).
pub fn register(w: Weak<dyn Flush>) -> Result<(), Errno> {
    push_grown(&LIST, w)
}

/// `w` onto a list behind a spin lock. The list grows with the lock dropped (`ksync::Spare`): under it the heap can
/// neither reclaim nor use single frames, and with 260 000 files registered (Mini-PC 11.11.2026, after Steam had
/// checked a game) the next doubling was 8 MiB in one piece.
fn push_grown(list: &SpinLock<Vec<Weak<dyn Flush>>>, w: Weak<dyn Flush>) -> Result<(), Errno> {
    let mut spare = Spare::new();
    loop {
        let mut l = list.lock();
        if !spare.fits(&mut *l, 1) {
            drop(l);
            spare.grow().map_err(|()| ENOMEM)?;
            continue;
        }
        l.push(w);
        return Ok(());
    }
}

/// Registers a whole file system (ENOMEM when the list cannot grow): every pass flushes it after the files.
pub fn register_fs(w: Weak<dyn Flush>) -> Result<(), Errno> {
    push_grown(&FS_LIST, w)
}

/// Everything durable and every file system clean, before the devices stop: every file's dirty pages, every
/// registered file system (its metadata, then its device's cache flush), then each file system's `stop`
/// (FS-8c: ext4 checkpoints its journal and marks itself clean). Thread context, before a reboot or a Reload
/// stops the devices (FS-7 change request: RB's Reload, MC's `reboot`, CP's console reboot/poweroff call it
/// before `quiesce_all`). The kernel goes on normally afterwards if the stop is called off (a file system is
/// dirty again at its next change).
pub fn sync_all() -> Pass {
    let mut p = flush_all(SyncKind::Fsync);
    for f in live_fs() {
        match f.stop() {
            Ok(true) => p.flushed += 1,
            Ok(false) => {}
            Err(e) => {
                p.failed += 1;
                FLUSH_ERRORS.inc();
                klog::event!(Warn, "vfs", "writeback.stop_failed", errno = e; "a file system could not be made clean before the stop");
            }
        }
    }
    p
}

/// What `freeze_for_stop` froze; the file systems stay frozen when this is dropped (the jump leaves them so).
pub struct Held {
    sbs: Vec<Arc<SuperBlock>>,
    /// Kept frozen by another holder (a FIFREEZE program past `FREEZE_DRAIN_NS`, or one that froze it again right
    /// after its thaw): clean by that freeze, left to it; if it thaws before the storage stop, a change then makes
    /// the next mount replay.
    pub already: usize,
    /// Could not freeze (writers did not end, the file system's freeze failed): its next mount may replay.
    pub failed: usize,
}

impl Held {
    pub fn frozen(&self) -> usize {
        self.sbs.len()
    }
    /// The stop was called off: the file systems this froze take changes again.
    pub fn thaw(self) {
        for sb in self.sbs {
            sb.thaw();
        }
    }
}

/// After `sync_all`, before a Reload stops the disks: every mounted file system with a freeze of its own (ext4) is
/// frozen. Programs run on until the CPUs stop, and a change between `sync_all`'s stop pass and the disks' stop
/// marked /data as needing recovery again, so the next kernel replayed an empty journal (fs/51-data-reload). The
/// freeze holds every further change in the VFS (`write_begin`) and in the file system (its background commit
/// too), writes back what came in that gap and marks the volume clean once more. A program that writes then
/// sleeps in its call until the jump (it never returns in this kernel), or until `Held::thaw` if the Reload is
/// called off. A freeze waits at most `FREEZE_DRAIN_NS` for changes under way (`SuperBlock::freeze`).
///
/// A file system someone else froze is waited for, as long (a snapshot's pause, about a second): left to that
/// holder, it would thaw before the storage stop and the next change marks it dirty again. Linux freezes it once
/// more as a second holder (`filesystems_freeze`, FREEZE_HOLDER_KERNEL); V2's super block has one freeze flag,
/// and a second holder would change what FITHAW and a snapshot's thaw do.
pub fn freeze_for_stop() -> Held {
    let mut h = Held { sbs: Vec::new(), already: 0, failed: 0 };
    for sb in freezable_mounted() {
        if sb.is_frozen() && !sb.wait_thawed_for(FREEZE_DRAIN_NS) {
            h.already += 1;
            continue;
        }
        match sb.freeze() {
            Ok(()) => h.sbs.push(sb),
            // Another holder froze it between its thaw and this freeze.
            Err(EBUSY) if sb.is_frozen() => h.already += 1,
            Err(e) => {
                h.failed += 1;
                klog::event!(Warn, "vfs", "writeback.freeze_failed", fs = sb.fstype, dev = sb.dev, errno = e;
                    "not frozen for the stop: a change after it makes the next mount replay its journal");
            }
        }
    }
    h
}

/// Each super block with a freeze of its own that is mounted in any view, once (the mount table is the one list
/// of what is mounted; binds and views share the super block).
fn freezable_mounted() -> Vec<Arc<SuperBlock>> {
    let t = crate::mount_ns::TOPO.lock();
    let mut v: Vec<Arc<SuperBlock>> = Vec::new();
    for m in t.hash.values() {
        if m.sb.ops.as_ref().is_some_and(|o| o.can_freeze()) && !v.iter().any(|s| Arc::ptr_eq(s, &m.sb)) {
            v.push(m.sb.clone());
        }
    }
    v
}

/// `sync(2)`/`syncfs(2)`: everything durable (`ksys_sync`), journals committed but not emptied (Linux's
/// `ext4_sync_fs` commits; only an unmount or a freeze checkpoints).
pub fn sync_durable() -> Pass {
    flush_all(SyncKind::Fsync)
}

fn live_fs() -> Vec<Arc<dyn Flush>> {
    live_of(&FS_LIST).unwrap_or_default()
}

/// The live objects of a list. The answer's room is made with the lock dropped (as `push_grown`: one pass of the
/// flusher asked for 4 MiB in one piece under the spin lock, was refused and wrote nothing); the list may grow
/// meanwhile, then the room is made again. None: no memory.
fn live_of(list: &SpinLock<Vec<Weak<dyn Flush>>>) -> Option<Vec<Arc<dyn Flush>>> {
    let mut v: Vec<Arc<dyn Flush>> = Vec::new();
    loop {
        let need = {
            let mut l = list.lock();
            l.retain(|w| w.strong_count() > 0);
            if l.len() <= v.capacity() {
                v.extend(l.iter().filter_map(Weak::upgrade));
                return Some(v);
            }
            l.len()
        };
        v.try_reserve_exact(need).ok()?;
    }
}

/// Registered objects still alive (files and file systems).
pub fn registered() -> usize {
    LIST.lock().iter().filter(|w| w.strong_count() > 0).count() + FS_LIST.lock().iter().filter(|w| w.strong_count() > 0).count()
}

/// What one pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pass {
    pub flushed: usize,
    pub failed: usize,
}

/// FS-STALL round 5: the flusher (`vfs-sys`) waits here between passes: its period, or sooner when a writer over the
/// dirty limit asks for a pass (`balance_dirty`).
pub fn wait_for_work(period_ns: u64) {
    WORK.wait_until_timeout(|| KICKED.load(Ordering::Acquire), period_ns);
    KICKED.store(false, Ordering::Release);
}

/// After a pass of the flusher, which has let go of the files it held: writers waiting for one go on. The fence
/// orders those drops before the count (the counter itself is relaxed); a reader pairs it with an acquire fence.
pub fn pass_done() {
    fence(Ordering::Release);
    FLUSH_PASSES.inc();
    DONE.wake_all();
}

/// Asks the flusher for a pass now.
pub fn kick() {
    if !KICKED.swap(true, Ordering::AcqRel) {
        WORK.wake_all();
    }
}

static KICKED: AtomicBool = AtomicBool::new(false);
static WORK: WaitQueue = WaitQueue::new();
static DONE: WaitQueue = WaitQueue::new();

/// What a writer over the dirty limit does (`balance_dirty`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Balance {
    /// Under the limit: nothing.
    Go,
    /// Its own file holds a large share of the dirty pages: it writes that file back itself.
    WriteOwn,
    /// It waited for the flusher (kicked), at most a pause in proportion to what it dirtied.
    Waited,
}

/// The longest a writer waits for the flusher per write (Linux's `MAX_PAUSE`, 200 ms).
const MAX_PAUSE_NS: u64 = 200_000_000;
/// Pause per page the write dirtied (about 1 GB/s of write-back).
const PAUSE_PER_PAGE_NS: u64 = 4_000;

/// `balance_dirty_pages`, small: under the limit nothing; over it, a writer whose file holds a quarter or more of
/// the dirty pages writes it back itself (its own pace is the disk's), any other writer kicks the flusher and waits
/// for its pass, at most in proportion to the pages it dirtied (a 100-byte write waits microseconds, not a commit).
/// Never a commit or a device flush per write. `own`: the writer's file's dirty pages (`PageCache::own_dirty`).
pub fn balance_dirty(own: u64, dirtied: u64) -> Balance {
    if !crate::pagecache::dirty_over_limit() {
        return Balance::Go;
    }
    let total = crate::pagecache::dirty_pages_total();
    if own.saturating_mul(4) >= total {
        return Balance::WriteOwn;
    }
    let seen = FLUSH_PASSES.get();
    kick();
    let pause = dirtied.max(1).saturating_mul(PAUSE_PER_PAGE_NS).min(MAX_PAUSE_NS);
    DONE.wait_until_timeout(|| FLUSH_PASSES.get() != seen || !crate::pagecache::dirty_over_limit(), pause);
    BALANCE_WAITS.inc();
    Balance::Waited
}

klog::counter!(BALANCE_WAITS, "vfs.dirty_balance_waits");

/// Writes back every registered object (outside the list lock; the backends may sleep on their devices).
pub fn flush_all(why: SyncKind) -> Pass {
    let Some(live) = live_of(&LIST) else {
        return Pass { flushed: 0, failed: 1 };
    };
    // Whole file systems after their files (FS-7: FAT's entries, FSInfo and the stick's cache flush).
    let fs = live_fs();
    let mut p = Pass::default();
    for f in live.iter().chain(fs.iter()) {
        match f.flush(why) {
            Ok(()) => p.flushed += 1,
            Err(e) => {
                p.failed += 1;
                FLUSH_ERRORS.inc();
                klog::event!(Warn, "vfs", "writeback.failed", errno = e; "a background write-back failed; its pages stay dirty");
            }
        }
    }
    p
}
