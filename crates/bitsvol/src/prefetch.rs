//! Opening a pool walks every tree page once (scan.rs). Read one after another, a full pool keeps an NVMe idle
//! between tens of thousands of single pages (about 20 s for 600 GB in 64 KiB chunks with 21 snapshots on the
//! Mini-PC). So before the walk goes into a page's children, the ones it has not read yet go to the device in one
//! `read_frames` call, which a disk runs side by side, into pages it reads in place (`BlockDevice::io_page`).
//! One page's children are still small batches, one after another (1952 of 56 pages, 3.5 s on the Mini-PC,
//! 09.12.2026): so the walk also reads ahead across a page's next siblings (`read_ahead`), as many as the cache
//! has room for.

use crate::error::Result;
use crate::layout::{self, INNER_FANOUT, PAGE};
use crate::pool::{CPage, Pool, zeroed};
use alloc::sync::Arc;
use alloc::vec::Vec;
use devmodel::block::{FrameIo, Frames, IoBuf, IoPriority};
use ksync::SpinLock;

klog::counter!(PREFETCHED, "bitsvol.open.prefetched_pages");

/// Where an open's time goes, for `pool.open`'s fields: the device's reads, the pages' checks, and the rest (the
/// counting of every chunk the trees point at). Counted only while `on` (the open's walk), so a pool in use pays
/// one `bool` test per page read.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OpenTime {
    pub on: bool,
    pub io_ns: u64,
    pub check_ns: u64,
    /// `read_frames` calls and the pages in them.
    pub batches: u64,
    pub batch_pages: u64,
    /// Pages read alone (`load`).
    pub singles: u64,
    /// Mapping entries counted (one per chunk a volume or snapshot points at, shared leaves once).
    pub entries: u64,
}

impl OpenTime {
    /// The clock now, when counting.
    pub fn start(&self) -> Option<u64> {
        if self.on { crate::timing::now() } else { None }
    }
    /// A read since `t0` ended: `batch` pages in one call, 0 for a single page. Returns the clock now.
    pub fn io(&mut self, t0: Option<u64>, batch: u64) -> Option<u64> {
        let t0 = t0?;
        let t1 = crate::timing::now()?;
        self.io_ns += t1.saturating_sub(t0);
        if batch == 0 {
            self.singles += 1;
        } else {
            self.batches += 1;
            self.batch_pages += batch;
        }
        Some(t1)
    }
    /// A check since `t0` ended.
    pub fn check(&mut self, t0: Option<u64>) {
        if let (Some(a), Some(b)) = (t0, crate::timing::now()) {
            self.check_ns += b.saturating_sub(a);
        }
    }
}

/// One page's bytes as frames (heap memory: a device that cannot reach it copies, `Frames::phys`).
struct PageBuf(SpinLock<Vec<u8>>);

impl Frames for PageBuf {
    fn len(&self) -> usize {
        self.0.lock().len()
    }
    fn phys(&self, _at: usize) -> Option<(u64, usize)> {
        None
    }
    fn read(&self, at: usize, out: &mut [u8]) -> bool {
        let g = self.0.lock();
        at.checked_add(out.len()).and_then(|e| g.get(at..e)).map(|s| out.copy_from_slice(s)).is_some()
    }
    fn write(&self, at: usize, src: &[u8]) -> bool {
        let mut g = self.0.lock();
        at.checked_add(src.len()).and_then(|e| g.get_mut(at..e)).map(|s| s.copy_from_slice(src)).is_some()
    }
}

impl Pool {
    /// Reads the walk's next `pages` into the cache together. Left out: pages cached already, outside the pool's
    /// chunks, or counted by the walk already (it never reads them again). A page whose check fails stays out of
    /// the cache: the walk's own read of it (`load`) says why, as before.
    pub(crate) fn prefetch(&mut self, pages: impl Iterator<Item = u64>) -> Result<()> {
        let mut want: Vec<u64> = Vec::new();
        for p in pages {
            if self.unread(p) {
                want.try_reserve(1).map_err(|_| crate::VolError::NoMemory)?;
                want.push(p);
            }
        }
        want.sort_unstable();
        want.dedup();
        if want.len() < 2 {
            return Ok(());
        }
        let mut bufs: Vec<IoBuf> = Vec::new();
        bufs.try_reserve_exact(want.len()).map_err(|_| crate::VolError::NoMemory)?;
        let piece = (self.dev_max as usize).min(PAGE);
        let mut reqs: Vec<FrameIo> = Vec::new();
        reqs.try_reserve_exact(want.len() * PAGE.div_ceil(piece)).map_err(|_| crate::VolError::NoMemory)?;
        for &p in &want {
            // A page the device reads into in place: every read of the batch in flight at once (heap memory
            // takes the NVMe's bounce pages, two at a time).
            let io = match self.dev.io_page().filter(|b| b.len() == PAGE) {
                Some(b) => b,
                None => IoBuf::new(Arc::new(PageBuf(SpinLock::named("bitsvol.prefetch", zeroed(PAGE)?)))),
            };
            // A device whose requests are smaller than a page gets the page in pieces (as `io_read` does).
            for off in (0..PAGE).step_by(piece) {
                let len = piece.min(PAGE - off);
                let buf = io.slice(off, len).ok_or(crate::VolError::InvalidArgument)?;
                reqs.push(FrameIo { lba: (p * PAGE as u64 + off as u64) / self.bs, buf });
            }
            bufs.push(io);
        }
        let t0 = self.open_time.start();
        self.dev.read_frames(&reqs, IoPriority::Normal)?;
        let t1 = self.open_time.io(t0, want.len() as u64);
        self.room_for_walk(want.len());
        for (p, io) in want.into_iter().zip(bufs) {
            let mut data = zeroed(PAGE)?;
            if io.read(0, &mut data) && layout::verify(&data, p).is_ok() {
                self.cache.insert(p, CPage { data, dirty: false });
                PREFETCHED.inc();
            }
        }
        self.open_time.check(t1);
        Ok(())
    }

    /// Before the walk goes into `sibs[i]` (inner pages one level down, read and cached by their parent): the
    /// pages below it and below the siblings after it in one batch, as many siblings as the cache has room for
    /// (the first one always). Returns the first sibling not covered; the walk asks again there.
    pub(crate) fn read_ahead(&mut self, sibs: &[(u64, u64)], i: usize) -> Result<usize> {
        self.drop_walked();
        // A quarter stays free, so a single read's eviction (`load`) does not take pages read ahead.
        let room = (self.cfg.cache_pages * 3 / 4 + self.dirty_pages).saturating_sub(self.cache.len());
        let mut want: Vec<u64> = Vec::new();
        let mut j = i;
        while let Some(&(s, _)) = sibs.get(j) {
            if s != 0 {
                // Gone from the cache: its own walk reads it (and its children) as before.
                let Some(cp) = self.cache.get(&s) else { break };
                let before = want.len();
                for k in 0..INNER_FANOUT {
                    let c = layout::inner_get(&cp.data, k);
                    if c != 0 && self.unread(c) {
                        want.try_reserve(1).map_err(|_| crate::VolError::NoMemory)?;
                        want.push(c);
                    }
                }
                if j > i && want.len() > room {
                    want.truncate(before);
                    break;
                }
            }
            j += 1;
        }
        self.prefetch(want.into_iter())?;
        Ok(j)
    }

    /// The walk has not counted page `p` yet (and it is no page of a data chunk).
    fn unread(&self, p: u64) -> bool {
        let c = p / self.ppc;
        if c < self.first || c >= self.chunks || self.cache.contains_key(&p) {
            return false;
        }
        match self.meta.get(&c) {
            Some(m) => m.refs.get((p % self.ppc) as usize).is_some_and(|&r| r == 0),
            None => self.crefs.get(c) == 0,
        }
    }

    /// Room for `n` more pages within the cache budget: pages the walk has counted go first, since it never
    /// reads them again; the ones it still has ahead stay (`load`'s own eviction may take them, then they are
    /// read once more).
    fn room_for_walk(&mut self, n: usize) {
        if self.cache.len() + n > self.cfg.cache_pages + self.dirty_pages {
            self.drop_walked();
        }
    }

    /// Drops the clean pages the walk has counted already (it never reads them again).
    fn drop_walked(&mut self) {
        let (meta, ppc) = (&self.meta, self.ppc);
        let walked = |p: u64| meta.get(&(p / ppc)).and_then(|m| m.refs.get((p % ppc) as usize)).is_some_and(|&r| r > 0);
        self.cache.retain(|&p, c| c.dirty || !walked(p));
    }
}
