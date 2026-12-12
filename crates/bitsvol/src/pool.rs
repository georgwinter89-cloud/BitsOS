//! The pool: device access, metadata page cache, allocation of chunks and pages, commit.
//!
//! Crash consistency: a committed page is never written again. Every page changed in a transaction is a fresh
//! copy (shadow), every chunk or page freed in it stays unusable until the commit is durable. Commit order:
//! dirty pages, flush (data written before is durable with them), superblock of the next generation into the
//! other slot with FUA (durable when written: `BlockDevice::write_blocks`; VS-2 flushed once more after it,
//! VS-2b dropped that barrier). A crash at any point leaves one valid superblock whose whole tree is intact. A
//! flush with nothing written since the last one is not sent to the device (VS-2b: each costs a SYNCHRONIZE
//! CACHE on the stick).
//!
//! Reference counts are not stored: `open` rebuilds them in one walk over all trees (lazy sharing as in Linux
//! dm-thin: a page's count is the number of parent pointers to it, a chunk's the number of leaves naming it).

use crate::error::{Result, VolError};
use crate::layout::{self, PAGE, Record, Super, Tree};
use crate::refs::RefCounts;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use devmodel::DevError;
use devmodel::block::{BlockDevice, IoPriority};
use ksync::Mutex;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Bytes per chunk, a multiple of 4096 and of the block size (used by `format`; `open` takes the pool's).
    pub chunk_size: u32,
    /// Chunks data writes leave for metadata (None: max(8, chunks / 256)).
    pub reserve_chunks: Option<u64>,
    /// Clean metadata pages kept in memory (a memory budget, not a limit on the pool).
    pub cache_pages: usize,
    /// The pool commits by itself once this many pages are dirty (bounds the memory of one transaction).
    pub commit_dirty_pages: usize,
    /// Routine events at Debug instead of Info.
    pub quiet: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { chunk_size: 64 * 1024, reserve_chunks: None, cache_pages: 16384, commit_dirty_pages: 4096, quiet: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    pub chunk_size: u32,
    pub chunks: u64,
    /// Chunks free now (freed chunks count after the next commit).
    pub free: u64,
    pub pending: u64,
    pub meta_chunks: u64,
    pub reserve: u64,
    pub generation: u64,
    pub volumes: u64,
    pub snapshots: u64,
    /// Automatic snapshots dropped to make room since the pool was opened.
    pub dropped: u64,
    /// Deletes whose tree could not be walked to the end (memory or a metadata read failed): the space it
    /// still holds comes back at the next open, which rebuilds every reference count.
    pub leaks: u64,
    /// Freed chunks whose discard may still be at the device (it timed out or failed under way, trim.rs): out of
    /// the pool until the next open, which counts them free again. Not in `free` or `pending`.
    pub trim_lost: u64,
}

pub(crate) struct CPage {
    pub data: Vec<u8>,
    pub dirty: bool,
}

pub(crate) struct MetaChunk {
    pub refs: Vec<u32>,
    /// Pages of this chunk in `page_free`.
    pub free: u64,
}

pub(crate) struct Vol {
    pub rec: Record,
    /// Page holding the record (0: not written yet).
    pub rec_page: u64,
    pub dirty: bool,
    /// A snapshot of it was taken and nothing changed it since: its first change is logged (`note_change`).
    pub unchanged_since_snap: bool,
}

pub struct Pool {
    pub(crate) dev: Arc<dyn BlockDevice>,
    pub(crate) bs: u64,
    pub(crate) cs: u64,
    pub(crate) chunks: u64,
    pub(crate) ppc: u64,
    /// Chunks holding the superblock slots (pages 0 and 1): one, or two for 4 KiB chunks.
    pub(crate) first: u64,
    /// Largest device request in bytes.
    pub(crate) dev_max: u64,
    pub(crate) discard_ok: bool,
    pub(crate) cfg: Config,
    pub(crate) reserve: u64,
    pub(crate) committed_gen: u64,
    pub(crate) time: u64,
    pub(crate) next_id: u64,
    pub(crate) table_root: u64,
    pub(crate) table_depth: u32,
    pub(crate) table_dirty: bool,
    pub(crate) vols: BTreeMap<u64, Vol>,
    pub(crate) crefs: RefCounts,
    pub(crate) meta: BTreeMap<u64, MetaChunk>,
    pub(crate) page_free: BTreeSet<u64>,
    pend_chunks: Vec<u64>,
    /// Chunks no allocation may take yet: freed in this transaction, or waiting for their discard (`trim`).
    pub(crate) pend_set: BTreeSet<u64>,
    pend_pages: Vec<u64>,
    /// Freed by a commit, their discard not sent yet (`trim.rs`; a `PoolHandle` sends it without the lock).
    pub(crate) trim: Vec<u64>,
    /// Of those, taken out by `take_trim` and not back through `trimmed` yet.
    pub(crate) trimming: u64,
    /// Freed chunks kept out after a discard that may still land (`Stats::trim_lost`); they stay in `pend_set`.
    pub(crate) trim_lost: u64,
    pub(crate) trim_later: bool,
    /// The queue's bound (`trim::QUEUE_MAX`; host tests set a smaller one).
    pub(crate) trim_max: usize,
    pub(crate) free: u64,
    cursor: u64,
    pub(crate) cache: BTreeMap<u64, CPage>,
    pub(crate) dirty_pages: usize,
    /// Allocation may use the whole reserve (deleting, which frees space after its commit).
    pub(crate) urgent: bool,
    pub(crate) busy: BTreeMap<u64, u64>,
    pub(crate) dropped: u64,
    pub(crate) leaks: u64,
    io: Arc<Barriers>,
    /// The volume of an open copy window (`begin_copy_window`).
    pub(crate) window: Option<u64>,
    /// BL-2: grows before chunks or pages freed by a commit can be given out again (`release`); a read that mapped
    /// its chunks under the pool lock and read them without it is still good if this did not move meanwhile.
    reuse: Arc<AtomicU64>,
    /// Where the open's time goes (prefetch.rs `OpenTime`), counted only while it walks the trees.
    pub(crate) open_time: crate::prefetch::OpenTime,
}

/// The device barriers this pool asked for (cache flushes and FUA writes: on a USB stick without DPOFUA and on an
/// image file each FUA write is a write plus a flush), for the snapshot pause's breakdown (VS-2b) and the commit
/// times (VS-7, `Pool::io_stats`).
pub(crate) struct Barriers {
    /// One flush at a time (`flush`).
    flushing: Mutex<()>,
    count: AtomicU64,
    ns: AtomicU64,
    /// Something was written (not FUA) since the last flush; true at open (writes before it are unknown).
    unflushed: AtomicBool,
    /// Volume bytes written (not FUA; commits' own runs not counted) since the last flush began, and those the
    /// flushes made durable (all time). `owed` is shared with the `PoolHandle` (`owed_counter`): its flush
    /// before the pool lock asks it without the lock, and every barrier, inner commits' included, clears it.
    owed: Arc<AtomicU64>,
    covered: AtomicU64,
    /// Bytes the commits wrote themselves (metadata runs, superblocks) and ns in those writes.
    meta_bytes: AtomicU64,
    meta_ns: AtomicU64,
}

impl Default for Barriers {
    fn default() -> Self {
        let z = || AtomicU64::new(0);
        Barriers { flushing: Mutex::named("bitsvol.flush", ()), count: z(), ns: z(), unflushed: AtomicBool::new(true), owed: Arc::new(z()), covered: z(), meta_bytes: z(), meta_ns: z() }
    }
}

impl Barriers {
    fn add(&self, t0: Option<u64>) {
        self.count.fetch_add(1, Ordering::Relaxed);
        if let (Some(a), Some(b)) = (t0, crate::timing::now()) {
            self.ns.fetch_add(b.saturating_sub(a), Ordering::Relaxed);
        }
    }
    /// The device's cache flush, counted; none when nothing was written since the last one. One at a time, with
    /// or without the pool lock (`PoolHandle::flush_volume`): whoever finds `unflushed` off returns only after the
    /// flush that turned it off has ended, and a failed one turns it on again for the next in line. Writers set
    /// it after the device took their write, so a flush that finds it off had every finished write before it began.
    pub(crate) fn flush(&self, dev: &Arc<dyn BlockDevice>) -> Result<()> {
        let _one = self.flushing.lock_timeout(crate::device::IO_WAIT_NS).ok_or(VolError::from(DevError::Timeout))?;
        if !self.unflushed.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let owed = self.owed.swap(0, Ordering::AcqRel);
        let t0 = crate::timing::now();
        let r = dev.flush();
        self.add(t0);
        if r.is_err() {
            self.unflushed.store(true, Ordering::Release);
            self.owed.fetch_add(owed, Ordering::AcqRel);
        } else {
            self.covered.fetch_add(owed, Ordering::Relaxed);
        }
        Ok(r?)
    }
    /// Returns when no flush runs (bounded as `flush`).
    pub(crate) fn wait_flush(&self) {
        drop(self.flushing.lock_timeout(crate::device::IO_WAIT_NS));
    }
    pub(crate) fn stats(&self) -> crate::timing::IoStats {
        let g = |a: &AtomicU64| a.load(Ordering::Relaxed);
        crate::timing::IoStats { flushes: g(&self.count), flush_ns: g(&self.ns), bytes: g(&self.meta_bytes), write_ns: g(&self.meta_ns), covered: g(&self.covered) }
    }
    fn wrote(&self, bytes: usize) {
        self.owed.fetch_add(bytes as u64, Ordering::Relaxed);
    }
    fn meta(&self, bytes: usize, t0: Option<u64>) {
        self.meta_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
        if let (Some(a), Some(b)) = (t0, crate::timing::now()) {
            self.meta_ns.fetch_add(b.saturating_sub(a), Ordering::Relaxed);
        }
    }
}

pub(crate) fn zeroed(n: usize) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| VolError::NoMemory)?;
    v.resize(n, 0);
    Ok(v)
}

impl Pool {
    /// `chunks`: the pool's own chunk count (from its superblock), at most what the device holds.
    pub(crate) fn empty(dev: Arc<dyn BlockDevice>, cfg: Config, chunk_size: u32, chunks: Option<u64>) -> Result<Pool> {
        let info = dev.info();
        let bs = info.block_size as u64;
        let cs = chunk_size as u64;
        if bs == 0 || bs > PAGE as u64 || PAGE as u64 % bs != 0 || cs == 0 || cs % PAGE as u64 != 0 || cs % bs != 0 {
            return Err(VolError::InvalidArgument);
        }
        let fits = info.blocks.checked_mul(bs).ok_or(VolError::InvalidArgument)? / cs;
        let chunks = chunks.unwrap_or(fits);
        if chunks > fits {
            return Err(VolError::InvalidArgument);
        }
        let reserve = cfg.reserve_chunks.unwrap_or((chunks / 256).max(8));
        if chunks < reserve + 4 {
            return Err(VolError::InvalidArgument);
        }
        let first = (2 * PAGE as u64).div_ceil(cs);
        let mut crefs = RefCounts::new(chunks)?;
        for c in 0..first {
            crefs.inc(c)?;
        }
        Ok(Pool {
            dev,
            bs,
            cs,
            chunks,
            ppc: cs / PAGE as u64,
            first,
            dev_max: (info.max_blocks_per_request.max(1) as u64) * bs,
            discard_ok: info.supports_discard,
            cfg,
            reserve,
            committed_gen: 0,
            time: 0,
            next_id: 1,
            table_root: 0,
            table_depth: 0,
            table_dirty: false,
            vols: BTreeMap::new(),
            crefs,
            meta: BTreeMap::new(),
            page_free: BTreeSet::new(),
            pend_chunks: Vec::new(),
            pend_set: BTreeSet::new(),
            pend_pages: Vec::new(),
            trim: Vec::new(),
            trimming: 0,
            trim_lost: 0,
            trim_later: false,
            trim_max: crate::trim::QUEUE_MAX,
            free: chunks - first,
            cursor: first,
            cache: BTreeMap::new(),
            dirty_pages: 0,
            urgent: false,
            busy: BTreeMap::new(),
            dropped: 0,
            leaks: 0,
            io: Arc::new(Barriers::default()),
            window: None,
            reuse: Arc::new(AtomicU64::new(0)),
            open_time: crate::prefetch::OpenTime::default(),
        })
    }

    /// Makes an empty pool on `dev`. Both superblock slots are cleared first, so an older pool on the same
    /// device can never win over the new one.
    pub fn format(dev: Arc<dyn BlockDevice>, cfg: Config) -> Result<Pool> {
        let mut p = Pool::empty(dev, cfg, cfg.chunk_size, None)?;
        let zero = zeroed(2 * PAGE)?;
        p.io_write(0, &zero, false, IoPriority::Normal)?;
        p.dev.flush()?;
        p.table_dirty = true;
        p.commit()?;
        note!(p.cfg.quiet, "pool.format", chunks = p.chunks, chunk_size = p.cs, reserve = p.reserve);
        Ok(p)
    }

    pub fn device(&self) -> &Arc<dyn BlockDevice> {
        &self.dev
    }
    /// Device barriers since open: (how many, ns spent in them).
    pub fn barriers(&self) -> (u64, u64) {
        (self.io.count.load(Ordering::Relaxed), self.io.ns.load(Ordering::Relaxed))
    }
    /// The device side of the commits since open (VS-7; `IoStats::since` gives one commit's part).
    pub fn io_stats(&self) -> crate::timing::IoStats {
        self.io.stats()
    }
    /// The barrier state, for the handle's flush without the pool lock (`PoolHandle::flush_volume`).
    pub(crate) fn barrier_state(&self) -> Arc<Barriers> {
        self.io.clone()
    }
    /// Volume bytes written since the last barrier began, readable without the pool lock (VS-7, `PoolHandle`).
    /// BL-2: the reuse count (`reuse`), shared with the handle's lock-free readers.
    pub(crate) fn reuse_counter(&self) -> Arc<AtomicU64> {
        self.reuse.clone()
    }

    pub(crate) fn owed_counter(&self) -> Arc<AtomicU64> {
        self.io.owed.clone()
    }
    /// The handle flushed the device without the pool lock after `bytes` of volume writes (VS-7): they no longer
    /// count as carried by the next barrier, which still runs (`unflushed` stays).
    pub(crate) fn flushed_outside(&self, bytes: u64) {
        let _ = self.io.owed.try_update(Ordering::AcqRel, Ordering::Acquire, |o| Some(o.saturating_sub(bytes)));
    }
    /// `Barriers::flush` of this pool's device.
    pub(crate) fn barrier(&self) -> Result<()> {
        self.io.flush(&self.dev)
    }
    pub fn generation(&self) -> u64 {
        self.committed_gen
    }
    pub fn block_size(&self) -> u32 {
        self.bs as u32
    }
    pub fn chunk_size(&self) -> u32 {
        self.cs as u32
    }

    pub fn stats(&self) -> Stats {
        let snaps = self.vols.values().filter(|v| v.rec.is_snapshot()).count() as u64;
        Stats {
            chunk_size: self.cs as u32,
            chunks: self.chunks,
            free: self.free,
            pending: self.pend_chunks.len() as u64 + self.trim.len() as u64 + self.trimming,
            meta_chunks: self.meta.len() as u64,
            reserve: self.reserve,
            generation: self.committed_gen,
            volumes: self.vols.len() as u64 - snaps,
            snapshots: snaps,
            dropped: self.dropped,
            leaks: self.leaks,
            trim_lost: self.trim_lost,
        }
    }

    /// Digest of the allocation state (reference counts, free lists): a pool reopened from its committed
    /// image must give the same digest as the live one (the tests' consistency check).
    pub fn alloc_digest(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x100_0000_01b3);
        };
        for c in 0..self.chunks {
            mix(self.crefs.get(c));
        }
        for (&c, m) in &self.meta {
            mix(c);
            m.refs.iter().for_each(|&r| mix(r as u64));
        }
        self.page_free.iter().for_each(|&p| mix(p));
        // Chunks waiting for their discard, under way or kept out after one (trim.rs) are free on the device: a
        // reopen counts them in `free`.
        mix(self.free + self.trim.len() as u64 + self.trimming + self.trim_lost);
        h
    }

    /// What differs in the allocation state of two pools (for test failures).
    pub fn alloc_diff(&self, o: &Pool) -> alloc::string::String {
        use core::fmt::Write;
        let mut out = alloc::string::String::new();
        for c in 0..self.chunks.max(o.chunks) {
            if self.crefs.get(c) != o.crefs.get(c) || self.meta.contains_key(&c) != o.meta.contains_key(&c) {
                let _ = write!(out, "chunk {c}: {} meta={} vs {} meta={}; ", self.crefs.get(c), self.meta.contains_key(&c), o.crefs.get(c), o.meta.contains_key(&c));
            }
        }
        for (c, m) in &self.meta {
            if let Some(n) = o.meta.get(c)
                && (n.refs != m.refs || n.free != m.free)
            {
                let _ = write!(out, "meta {c}: {:?}/{} vs {:?}/{}; ", m.refs, m.free, n.refs, n.free);
            }
        }
        let _ = write!(out, "free {} vs {}; page_free {} vs {}", self.free, o.free, self.page_free.len(), o.page_free.len());
        out
    }

    // ---- device access (requests split to the device's limit) ----

    pub(crate) fn io_read(&self, off: u64, buf: &mut [u8], prio: IoPriority) -> Result<()> {
        let mut done = 0usize;
        while done < buf.len() {
            let n = (buf.len() - done).min(self.dev_max as usize);
            self.dev.read_blocks((off + done as u64) / self.bs, &mut buf[done..done + n], prio)?;
            done += n;
        }
        Ok(())
    }

    pub(crate) fn io_write(&self, off: u64, buf: &[u8], fua: bool, prio: IoPriority) -> Result<()> {
        let t0 = if fua { crate::timing::now() } else { None };
        let mut done = 0usize;
        let mut r = Ok(());
        while done < buf.len() && r.is_ok() {
            let n = (buf.len() - done).min(self.dev_max as usize);
            r = self.dev.write_blocks((off + done as u64) / self.bs, &buf[done..done + n], fua, prio);
            done += n;
        }
        if fua {
            if r.is_ok() {
                self.io.add(t0);
            }
        } else {
            // After the device took it, failed or not: a flush without the pool lock (`Barriers::flush`) can run at
            // any moment of this write. Marked before it, that flush would clear the mark and miss the write, and
            // this write's own fsync would find nothing to flush.
            self.io.wrote(buf.len());
            self.io.unflushed.store(true, Ordering::Release);
        }
        Ok(r?)
    }

    // ---- metadata pages ----

    fn meta_of(&self, p: u64) -> Result<(u64, usize)> {
        let c = p / self.ppc;
        if c < self.first || c >= self.chunks || !self.meta.contains_key(&c) {
            return Err(VolError::Corrupt("page outside the metadata chunks"));
        }
        Ok((c, (p % self.ppc) as usize))
    }

    pub(crate) fn load(&mut self, p: u64) -> Result<()> {
        if self.cache.contains_key(&p) {
            return Ok(());
        }
        self.meta_of(p)?;
        let mut data = zeroed(PAGE)?;
        let t0 = self.open_time.start();
        self.io_read(p * PAGE as u64, &mut data, IoPriority::Normal)?;
        let t1 = self.open_time.io(t0, 0);
        layout::verify(&data, p)?;
        self.open_time.check(t1);
        self.evict();
        self.cache.insert(p, CPage { data, dirty: false });
        Ok(())
    }

    /// Drops clean pages down to three quarters of the budget; dirty pages stay until the commit.
    fn evict(&mut self) {
        if self.cache.len() < self.cfg.cache_pages + self.dirty_pages {
            return;
        }
        let target = self.cfg.cache_pages * 3 / 4 + self.dirty_pages;
        let excess = self.cache.len().saturating_sub(target);
        let victims: Vec<u64> = self.cache.iter().filter(|(_, c)| !c.dirty).map(|(&k, _)| k).take(excess).collect();
        for k in victims {
            self.cache.remove(&k);
        }
    }

    pub(crate) fn page(&mut self, p: u64) -> Result<&[u8]> {
        self.load(p)?;
        self.cache.get(&p).map(|c| c.data.as_slice()).ok_or(VolError::Corrupt("page cache"))
    }

    /// A page of the current transaction (never a committed one).
    pub(crate) fn page_mut(&mut self, p: u64) -> Result<&mut [u8]> {
        match self.cache.get_mut(&p) {
            Some(c) if c.dirty => Ok(c.data.as_mut_slice()),
            _ => Err(VolError::Corrupt("write to a committed page")),
        }
    }

    pub(crate) fn is_dirty(&self, p: u64) -> bool {
        self.cache.get(&p).is_some_and(|c| c.dirty)
    }

    /// A fresh page of the current transaction with count 1, zeroed and typed.
    pub(crate) fn alloc_page(&mut self, kind: u8, level: u8, tree: Tree) -> Result<u64> {
        if self.page_free.is_empty() {
            let keep = if self.urgent { 0 } else { self.reserve / 2 };
            let c = self.alloc_chunk(keep)?;
            let mut refs = Vec::new();
            refs.try_reserve_exact(self.ppc as usize).map_err(|_| VolError::NoMemory)?;
            refs.resize(self.ppc as usize, 0);
            self.meta.insert(c, MetaChunk { refs, free: self.ppc });
            for s in 0..self.ppc {
                self.page_free.insert(c * self.ppc + s);
            }
        }
        let mut data = zeroed(PAGE)?;
        let p = self.page_free.pop_first().ok_or(VolError::Corrupt("page free list"))?;
        let (c, s) = self.meta_of(p)?;
        let m = self.meta.get_mut(&c).ok_or(VolError::Corrupt("metadata chunk"))?;
        m.refs[s] = 1;
        m.free -= 1;
        layout::init_page(&mut data, kind, level, tree);
        self.cache.insert(p, CPage { data, dirty: true });
        self.dirty_pages += 1;
        Ok(p)
    }

    pub(crate) fn page_rc(&self, p: u64) -> Result<u32> {
        let (c, s) = self.meta_of(p)?;
        Ok(self.meta[&c].refs[s])
    }

    pub(crate) fn page_inc(&mut self, p: u64) -> Result<()> {
        let (c, s) = self.meta_of(p)?;
        let r = &mut self.meta.get_mut(&c).ok_or(VolError::Corrupt("metadata chunk"))?.refs[s];
        if *r == 0 {
            return Err(VolError::Corrupt("reference to a free page"));
        }
        *r = r.checked_add(1).ok_or(VolError::Corrupt("page refcount"))?;
        Ok(())
    }

    /// Drops one reference; a page left without any is freed after the next commit.
    pub(crate) fn page_dec(&mut self, p: u64) -> Result<u32> {
        let (c, s) = self.meta_of(p)?;
        let r = &mut self.meta.get_mut(&c).ok_or(VolError::Corrupt("metadata chunk"))?.refs[s];
        if *r == 0 {
            return Err(VolError::Corrupt("page refcount below zero"));
        }
        *r -= 1;
        let n = *r;
        if n == 0 {
            match self.cache.remove(&p) {
                // Allocated in this transaction: no committed tree names it, so it is free at once.
                Some(cp) if cp.dirty => {
                    self.dirty_pages -= 1;
                    if self.free_page(p).is_some() {
                        // A whole chunk back in the pool at once: the reuse count moves as for every free chunk.
                        self.reuse.fetch_add(1, Ordering::SeqCst);
                    }
                }
                _ => self.pend_pages.push(p),
            }
        }
        Ok(n)
    }

    // ---- chunks ----

    /// A free chunk with count 1, leaving `keep` chunks free. Chunks under way to their discard (trim.rs) count
    /// as free against `keep`: they come back at the end of their round, at most `round_chunks` of them.
    pub(crate) fn alloc_chunk(&mut self, keep: u64) -> Result<u64> {
        let room = |p: &Pool| p.free > 0 && p.free + p.trimming > keep;
        if !room(self) && !(self.untrim() && room(self)) {
            return Err(VolError::NoSpace);
        }
        let mut at = self.cursor.max(self.first);
        let mut wrapped = false;
        loop {
            match self.crefs.next_zero(at) {
                Some(c) if self.pend_set.contains(&c) => at = self.past_held(c),
                Some(c) => {
                    self.crefs.inc(c)?;
                    self.free -= 1;
                    self.cursor = c + 1;
                    return Ok(c);
                }
                None if !wrapped => {
                    wrapped = true;
                    at = self.first;
                }
                None => return Err(VolError::Corrupt("free chunk count")),
            }
        }
    }

    pub(crate) fn chunk_inc(&mut self, c: u64) -> Result<()> {
        if c < self.first || self.meta.contains_key(&c) || self.crefs.get(c) == 0 {
            return Err(VolError::Corrupt("reference to a chunk that is not data"));
        }
        self.crefs.inc(c)
    }

    /// BL-2 invariant (lock-free reads, `device::VolumeDevice::read_mapped`): a data chunk a reader may have
    /// mapped is handed out again only after the reuse count moved. Every path to a free chunk goes through
    /// `release` (which bumps it) or `unalloc_chunk` (which bumps it too); a new one must do the same.
    pub(crate) fn chunk_dec(&mut self, c: u64) -> Result<()> {
        if c < self.first || self.meta.contains_key(&c) {
            return Err(VolError::Corrupt("data reference to a metadata chunk"));
        }
        if self.crefs.dec(c)? == 0 {
            self.pend_chunks.push(c);
            self.pend_set.insert(c);
        }
        Ok(())
    }

    /// Gives back a chunk allocated in this transaction that nothing maps (a failed write): free at once.
    pub(crate) fn unalloc_chunk(&mut self, c: u64) -> Result<()> {
        if self.crefs.dec(c)? != 0 {
            return Err(VolError::Corrupt("unmapped chunk still referenced"));
        }
        // Nothing maps it now, but say so to the lock-free readers anyway (a failed write only: rare and cheap),
        // so the invariant above never rests on who mapped what in between.
        self.reuse.fetch_add(1, Ordering::SeqCst);
        self.free += 1;
        Ok(())
    }

    pub(crate) fn reuse_bump(&self) {
        self.reuse.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.pend_chunks.is_empty() || !self.pend_pages.is_empty()
    }

    // ---- commit ----

    pub(crate) fn meta_dirty(&self) -> bool {
        self.dirty_pages > 0 || self.table_dirty || self.has_pending() || self.vols.values().any(|v| v.dirty)
    }

    /// Makes everything written so far durable (the stacked device's flush).
    pub fn commit(&mut self) -> Result<()> {
        self.commit_at(IoPriority::Normal)
    }

    /// `commit` whose writes go at `prio`, never below Normal: everyone waits for the pool lock it holds (the
    /// rule of FAT's volume lock, FS-12), and a commit for an Interactive caller goes Interactive.
    pub fn commit_at(&mut self, prio: IoPriority) -> Result<()> {
        let prio = prio.min(IoPriority::Normal);
        if !self.meta_dirty() {
            return self.barrier();
        }
        let generation = self.committed_gen + 1;
        for v in self.vols.values_mut().filter(|v| v.dirty) {
            match self.cache.get_mut(&v.rec_page) {
                Some(c) if c.dirty => v.rec.encode(&mut c.data),
                _ => return Err(VolError::Corrupt("record page not prepared")),
            }
        }
        let mut pages = 0u64;
        let mut run: Vec<u8> = Vec::new();
        let mut run_start = 0u64;
        let mut next = 0u64;
        for (&p, c) in self.cache.iter_mut().filter(|(_, c)| c.dirty) {
            layout::seal(&mut c.data, p, generation);
            if !run.is_empty() && (p != next || run.len() as u64 >= self.dev_max) {
                Self::write_run(&self.dev, &self.io, (self.bs, self.dev_max), run_start, &run, prio)?;
                run.clear();
            }
            if run.is_empty() {
                run_start = p;
            }
            run.try_reserve(PAGE).map_err(|_| VolError::NoMemory)?;
            run.extend_from_slice(&c.data);
            next = p + 1;
            pages += 1;
        }
        if !run.is_empty() {
            Self::write_run(&self.dev, &self.io, (self.bs, self.dev_max), run_start, &run, prio)?;
        }
        // Only now, as in `io_write`: a flush without the pool lock that began during the runs may have missed them.
        self.io.unflushed.store(true, Ordering::Release);
        self.barrier()?;
        let sb = Super {
            block_size: self.bs as u32,
            chunk_size: self.cs as u32,
            chunks: self.chunks,
            generation,
            table_root: self.table_root,
            table_depth: self.table_depth,
            next_id: self.next_id,
            time: self.time,
        };
        self.io_write((generation % 2) * PAGE as u64, &sb.encode(), true, prio)?;
        // Its time is a barrier's (`io_write` counts FUA writes there).
        self.io.meta(PAGE, None);
        for c in self.cache.values_mut() {
            c.dirty = false;
        }
        for v in self.vols.values_mut() {
            v.dirty = false;
        }
        self.dirty_pages = 0;
        self.table_dirty = false;
        self.committed_gen = generation;
        self.window_step();
        let freed = self.release();
        klog::event!(Debug, "bitsvol", "commit", generation = generation, pages = pages, freed = freed, free = self.free);
        Ok(())
    }

    fn write_run(dev: &Arc<dyn BlockDevice>, io: &Barriers, (bs, max): (u64, u64), page: u64, run: &[u8], prio: IoPriority) -> Result<()> {
        let off = page * PAGE as u64;
        let mut done = 0usize;
        let t0 = crate::timing::now();
        while done < run.len() {
            let n = (run.len() - done).min(max as usize);
            dev.write_blocks((off + done as u64) / bs, &run[done..done + n], false, prio)?;
            done += n;
        }
        io.meta(run.len(), t0);
        Ok(())
    }

    /// Puts a page no tree names any more on the free list; a metadata chunk left without pages in use goes
    /// back to the pool at once (returned).
    fn free_page(&mut self, p: u64) -> Option<u64> {
        let c = p / self.ppc;
        self.page_free.insert(p);
        let m = self.meta.get_mut(&c)?;
        m.free += 1;
        if m.free != self.ppc {
            return None;
        }
        self.meta.remove(&c);
        for s in 0..self.ppc {
            self.page_free.remove(&(c * self.ppc + s));
        }
        self.crefs.dec(c).ok()?;
        self.free += 1;
        Some(c)
    }

    /// After a durable commit: freed chunks and pages become usable, empty metadata chunks return to the pool
    /// and freed chunks are discarded on the device below (under a `PoolHandle` later, without the lock: `trim`).
    fn release(&mut self) -> u64 {
        if !self.pend_chunks.is_empty() || !self.pend_pages.is_empty() {
            // Before anything freed can be allocated again: a reader without the lock sees it after its read.
            self.reuse.fetch_add(1, Ordering::SeqCst);
        }
        let mut gone = core::mem::take(&mut self.pend_chunks);
        for p in core::mem::take(&mut self.pend_pages) {
            if let Some(c) = self.free_page(p) {
                // Not given out before its discard either.
                self.free -= 1;
                self.pend_set.insert(c);
                gone.push(c);
            }
        }
        let n = gone.len() as u64;
        self.trim_freed(gone);
        n
    }
}
