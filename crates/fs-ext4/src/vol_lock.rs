//! The volume lock and the waits around it (`ext4.vol`; the module text of `vol` has the lock order): the lock
//! itself after the dropped inodes are reaped, the lock for a change (thaw, commit point, a file's write-back step
//! at the device) and read-only calls that never read the device under it.

use super::*;
use crate::state::CommitDue;

impl Volume {
    /// The volume lock, after the inodes the VFS dropped are dealt with (not while frozen: freeing them
    /// waits for the thaw). An Interactive thread that has to wait lifts the holder's disk requests.
    #[track_caller]
    pub fn lock(&self) -> VolGuard<'_> {
        let lift = self.dev.lift();
        let g = match self.st.try_lock() {
            Some(g) => g,
            None => {
                let _w = lift.and_then(|l| l.wait());
                self.st.lock()
            }
        };
        let mut st = VolGuard { _held: lift.map(|l| l.hold()), g };
        if !st.frozen {
            let gone = self.dropped.lock().take();
            for slot in gone.oldest_first() {
                self.reap(&mut st, slot);
            }
        }
        st
    }

    /// The lock for a change: EROFS on a read-only volume; waits while frozen; a running journal transaction grown
    /// past half the log, or one whose freed blocks the allocator needs, is committed first, with the lock released
    /// (so one operation's transactions land in one journal transaction); past a quarter the flusher is kicked.
    #[track_caller]
    pub fn lock_rw(&self) -> Result<VolGuard<'_>, i64> {
        self.lock_change(false)
    }

    /// `lock_rw`; `writeback` for a page write-back (`write_run`, the inode's times after it): while frozen it
    /// waits at most `WRITEBACK_WAIT`, then EBUSY (the pages stay dirty for the next pass). Linux never meets
    /// this (a frozen file system has no dirty pages); in V2 a mapping or a time update can still dirty one.
    #[track_caller]
    pub(super) fn lock_change(&self, writeback: bool) -> Result<VolGuard<'_>, i64> {
        let mut commits = 0;
        loop {
            self.wait_thawed(writeback)?;
            let mut st = self.lock();
            if !st.writable {
                return Err(EROFS);
            }
            if st.frozen {
                continue;
            }
            st.ensure_dirty()?;
            match st.journal_need_commit() {
                // W67: a quarter of the log is the flusher's to commit (kicked now, `Flush for Volume`): the change
                // never waits for a commit's writes while the log has room. Before, it committed itself, and a create
                // under the VFS's names lock made every name change of the volume wait for the log at the device
                // (QEMU jam: 30 s on `vfs.sb.ns`, behind `ext4.commit`).
                Some(CommitDue::Flusher) => vfs::writeback::kick(),
                Some(CommitDue::Now) if commits < 2 => {
                    drop(st);
                    self.commit_out(None)?;
                    commits += 1;
                    continue;
                }
                _ => {}
            }
            return Ok(st);
        }
    }

    /// `lock_rw` (`lock_change` for a write-back) for a call that changes file `ino`'s mapping or frees its blocks:
    /// a write-back step of the file whose data is at the device ends first (`flight`). `interruptible`: the
    /// wait for that step ends with EINTR when the calling program has a signal (`wait_flight`).
    #[track_caller]
    pub(super) fn lock_file(&self, ino: u32, writeback: bool, interruptible: bool) -> Result<VolGuard<'_>, i64> {
        loop {
            let st = self.lock_change(writeback)?;
            if !st.flights.has(ino) {
                return Ok(st);
            }
            self.wait_flight(st, interruptible)?;
        }
    }

    /// Releases the lock and sleeps until a step ended (the count is read under the lock, with the step still
    /// there, so its end is never missed). The step ends when the device answers or times out; a wait of 10 s is
    /// logged once. `interruptible` is for callers that have changed nothing yet (fallocate, a freeze): EINTR
    /// when the program was killed or has a signal, as while frozen (`wait_thawed`). A truncate is not: the VFS
    /// has cut its pages already, and Linux's truncate waits for write-back without a way out too.
    pub(super) fn wait_flight(&self, st: VolGuard<'_>, interruptible: bool) -> Result<(), i64> {
        let seen = self.flights_ended.load(Ordering::Acquire);
        drop(st);
        let mut slices = 0u64;
        while !self.flight_done.wait_until_timeout(|| self.flights_ended.load(Ordering::Acquire) != seen, 100_000_000) {
            if interruptible && vfs::dentry::interrupted() {
                return Err(EINTR);
            }
            slices += 1;
            if slices == 100 {
                klog::event!(Warn, "ext4", "flight.change_waits", waited_ms = slices * 100; "a change waits for a file's data write at the device");
            }
        }
        Ok(())
    }

    pub(super) fn wait_thawed(&self, writeback: bool) -> Result<(), i64> {
        let mut slices = 0u64;
        while self.frozen.load(Ordering::Acquire) {
            if writeback && (slices >= WRITEBACK_WAIT || self.wb_gave_up.load(Ordering::Acquire)) {
                if !self.wb_gave_up.swap(true, Ordering::AcqRel) {
                    klog::event!(Warn, "ext4", "freeze.writeback_gave_up", waited_ms = slices * 100;
                        "a write-back waited 10 s for the thaw: write-backs answer EBUSY until the thaw, the pages stay dirty");
                }
                return Err(EBUSY);
            }
            if vfs::dentry::interrupted() {
                return Err(EINTR);
            }
            if !self.thawed.wait_until_timeout(|| !self.frozen.load(Ordering::Acquire), 100_000_000) {
                slices += 1;
                if slices == 100 {
                    klog::event!(Warn, "ext4", "freeze.change_waits", waited_ms = slices * 100; "a change waits for the thaw");
                }
            }
        }
        Ok(())
    }

    pub(super) fn reap(&self, st: &mut State, slot: Slot) {
        let ino = slot.ino();
        if st.flights.has(ino) {
            // Its step at the device still writes to its blocks: dealt with at a `lock` after the step ended
            // (in the slot it came in: the volume lock is held, but nothing is asked of the heap for it).
            self.dropped.lock().note(slot);
            return;
        }
        let Some(n) = st.nodes.get_mut(&ino) else { return };
        n.holders = n.holders.saturating_sub(1);
        if n.holders > 0 {
            return;
        }
        let blocks: u64 = n.reserved.values().map(|&b| b as u64).sum();
        n.reserved.clear();
        st.reserved = st.reserved.saturating_sub(blocks);
        let links = n.di.links();
        if links == 0 && st.writable {
            if let Err(e) = st.evict(ino, true) {
                klog::event!(Warn, "ext4", "evict.failed", ino = ino, errno = e);
            }
        }
        st.nodes.remove(&ino);
    }

    /// The VFS holds inode `ino` (a regular file's ops object exists): its st_blocks as the volume keeps it,
    /// and the slot its `forget` will need, made here where the heap may wait.
    pub fn hold(&self, ino: u32) -> Result<Hold, i64> {
        let slot = Slot::new(ino);
        // Read once without the lock held over the device, then again under it (from memory now): the inode may
        // have changed in between.
        self.read_op(|st| st.inode(None, ino))?;
        let mut st = self.lock();
        let di = st.inode(None, ino)?;
        let blocks = di.blocks512(&st.geo);
        let n = st.nodes.entry(ino).or_insert_with(|| Node { di, holders: 0, reserved: BTreeMap::new(), blocks: Arc::new(AtomicU64::new(blocks)) });
        n.holders += 1;
        Ok(Hold { blocks: n.blocks.clone(), slot })
    }

    /// The VFS let go of inode `ino` (the last reference to its ops object went). Only noted: the drop may
    /// come under any lock, freeing needs the volume lock and the device (done by the next `lock`; a cut
    /// before leaves it on the orphan list for the next mount). `slot`: the one `hold` gave for it.
    pub fn forget(&self, slot: Slot) {
        self.dropped.lock().note(slot);
    }

    /// W67: `probe` (the reads a change will make) through `read_op` before the change takes the lock, so a block
    /// the device's cache lacks is read with the lock released, not under it (and under the VFS's names lock). A
    /// read-only volume is not probed (its change answers EROFS before any read); a failed read is the change's
    /// answer, as the same read under the lock would have been.
    pub(crate) fn preread(&self, probe: impl FnMut(&mut State) -> Result<(), i64>) -> Result<(), i64> {
        if !self.writable() {
            return Ok(());
        }
        self.read_op(probe)
    }

    /// FS-STALL: a read-only call under the lock that never waits for the device there. A block the device's
    /// cache does not hold stops it (`State::no_io`); it is read with the lock released and the call starts over
    /// (`MISS_ROUNDS` times, then it reads under the lock as before). `f` must not change the state before its
    /// last read.
    pub(super) fn read_op<T>(&self, mut f: impl FnMut(&mut State) -> Result<T, i64>) -> Result<T, i64> {
        for _ in 0..MISS_ROUNDS {
            let missed = {
                let mut st = self.lock();
                st.no_io.set(true);
                let r = f(&mut st);
                st.no_io.set(false);
                match r {
                    Err(MISS) => st.miss.take(),
                    r => return r,
                }
            };
            let Some((at, len)) = missed else { break };
            let mut tmp = Vec::new();
            if tmp.try_reserve_exact(len).is_err() {
                break;
            }
            tmp.resize(len, 0);
            if self.dev.read(at, &mut tmp).is_err() {
                break;
            }
        }
        let mut st = self.lock();
        f(&mut st)
    }
}
