//! Opening a pool reads a page's children together (prefetch.rs): the same pool comes out, and the device sees
//! batches instead of one page after another.

use super::*;
use crate::layout::INNER_FANOUT;
use core::sync::atomic::{AtomicU64, Ordering};
use devmodel::block::{BlockInfo, FrameIo};
use devmodel::DevError;

/// A device that counts how it is read; `give_pages`: it hands out pages to read into (`io_page`).
struct Counting {
    mem: Arc<MemDev>,
    single: AtomicU64,
    batches: AtomicU64,
    batched: AtomicU64,
    give_pages: bool,
    pages: AtomicU64,
}

impl Counting {
    fn new(mem: MemDev, give_pages: bool) -> Arc<Counting> {
        let z = || AtomicU64::new(0);
        Arc::new(Counting { mem: Arc::new(mem), single: z(), batches: z(), batched: z(), give_pages, pages: z() })
    }
}

/// A page handed out by `Counting::io_page` (heap memory: the host has no frames).
struct GivenPage(ksync::SpinLock<Vec<u8>>);

impl devmodel::block::Frames for GivenPage {
    fn len(&self) -> usize {
        PAGE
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

impl BlockDevice for Counting {
    fn name(&self) -> &str {
        self.mem.name()
    }
    fn info(&self) -> BlockInfo {
        self.mem.info()
    }
    fn read_blocks(&self, lba: u64, buf: &mut [u8], prio: devmodel::block::IoPriority) -> Result<(), DevError> {
        self.single.fetch_add(1, Ordering::Relaxed);
        self.mem.read_blocks(lba, buf, prio)
    }
    fn read_frames(&self, reqs: &[FrameIo], prio: devmodel::block::IoPriority) -> Result<(), DevError> {
        self.batches.fetch_add(1, Ordering::Relaxed);
        self.batched.fetch_add(reqs.len() as u64, Ordering::Relaxed);
        self.mem.read_frames(reqs, prio)
    }
    fn write_blocks(&self, lba: u64, buf: &[u8], fua: bool, prio: devmodel::block::IoPriority) -> Result<(), DevError> {
        self.mem.write_blocks(lba, buf, fua, prio)
    }
    fn flush(&self) -> Result<(), DevError> {
        self.mem.flush()
    }
    fn io_page(&self) -> Option<devmodel::block::IoBuf> {
        self.give_pages.then(|| {
            self.pages.fetch_add(1, Ordering::Relaxed);
            devmodel::block::IoBuf::new(Arc::new(GivenPage(ksync::SpinLock::named("test.page", vec![0u8; PAGE]))))
        })
    }
}

/// A volume over three mapping leaves and a snapshot that shares part of it, committed; `cache_pages` for the open.
fn pool_image(max: u32) -> (Vec<u8>, u64, u64, Vec<u64>) {
    let chunks = 3 * LEAF_FANOUT + 10;
    let d = dev(512, chunks + 64, 4096, max);
    let mut p = Pool::format(d.clone(), cfg(4096)).unwrap();
    let v = p.create_volume("a", chunks * 4096, 1).unwrap();
    for c in 0..chunks {
        p.write(v, c * 8, &block(c + 1, 512), false, Normal).unwrap();
        if c % 64 == 63 {
            p.commit().unwrap();
        }
    }
    let s = p.snapshot(v, "s", 2, true).unwrap();
    p.commit().unwrap();
    // Changed after the snapshot: the second leaf's chunks only, so the trees share the rest.
    for c in LEAF_FANOUT..LEAF_FANOUT + 20 {
        p.write(v, c * 8, &block(10_000 + c, 512), false, Normal).unwrap();
    }
    p.commit().unwrap();
    let stamps = (0..chunks).map(|c| read_stamp(&mut p, v, c * 8)).collect();
    (d.durable(), v, s, stamps)
}

/// A pool opened with batched reads counts the same as before and reads its trees in batches, not page by page.
#[test]
fn a_reopened_pool_is_the_same_and_was_read_in_batches() {
    for (max, cache, give_pages) in [(8u32, 32usize, false), (3, 4, false), (64, 16_384, false), (8, 32, true), (3, 4, true)] {
        let (image, v, s, stamps) = pool_image(max);
        let plain = Pool::open(Arc::new(MemDev::from_image("plain", 512, max, image.clone()).unwrap()), Config { cache_pages: cache, ..cfg(4096) }).unwrap();
        let counting = Counting::new(MemDev::from_image("c", 512, max, image).unwrap(), give_pages);
        let mut p = Pool::open(counting.clone(), Config { cache_pages: cache, ..cfg(4096) }).unwrap();
        assert_eq!(p.stats(), plain.stats(), "max {max} cache {cache}: the counts the open rebuilt");
        assert_eq!(p.list().unwrap().len(), plain.list().unwrap().len());
        let (single, batches, batched) = (counting.single.load(Ordering::Relaxed), counting.batches.load(Ordering::Relaxed), counting.batched.load(Ordering::Relaxed));
        // Batches: the two records, the two roots, the volume's four leaves.
        assert!(batches == 3 && batched >= 8, "max {max} cache {cache}: {batches} batches, {batched} requests");
        // Alone: the superblocks' requests, the table's root, and the snapshot's one leaf of its own (a lone child
        // needs no batch). A small cache may drop pages the walk still has ahead: those are read once more.
        let superblocks = 8192u64.div_ceil(u64::from(max) * 512);
        if cache >= 32 {
            assert_eq!(single, superblocks + 2, "max {max} cache {cache}: single reads");
        }
        // pool.open's breakdown counts what the device saw, and only during the open.
        let o = p.open_time;
        assert!(!o.on, "counting ends with the open");
        assert_eq!((o.batches, o.batch_pages), (3, 8), "max {max} cache {cache}");
        if cache >= 32 {
            assert_eq!(o.singles, 2, "max {max} cache {cache}: the table's root and the snapshot's own leaf");
        }
        // A device that gives pages has every batched page read into one of them.
        assert_eq!(counting.pages.load(Ordering::Relaxed), if give_pages { o.batch_pages } else { 0 }, "max {max} cache {cache}: pages handed out");
        // The volume's 772 chunks, and the 254 of the snapshot's own leaf (the other leaves are shared).
        assert_eq!(o.entries, 3 * LEAF_FANOUT + 10 + LEAF_FANOUT, "max {max} cache {cache}: mapping entries");
        for (c, &want) in stamps.iter().enumerate() {
            assert_eq!(read_stamp(&mut p, v, c as u64 * 8), want, "max {max} cache {cache}: chunk {c}");
        }
        assert_eq!(read_stamp(&mut p, s, LEAF_FANOUT * 8), LEAF_FANOUT + 1, "the snapshot keeps the old data");
    }
}

/// A broken page that came in a batch still fails the open as corrupt.
#[test]
fn a_bad_page_read_in_a_batch_fails_the_open_as_before() {
    let (mut image, _, _, _) = pool_image(8);
    let plain = Pool::open(Arc::new(MemDev::from_image("plain", 512, 8, image.clone()).unwrap()), Config { cache_pages: 16_384, ..cfg(4096) }).unwrap();
    // Every mapping page of the volume broken: whichever superblock the open tries, its walk meets one.
    let pages: Vec<u64> = plain.cache.keys().copied().collect();
    assert!(!pages.is_empty());
    for p in pages {
        let at = p as usize * PAGE + 100;
        image[at] ^= 0xff;
    }
    let r = Pool::open(Arc::new(MemDev::from_image("bad", 512, 8, image).unwrap()), cfg(4096));
    assert!(matches!(r, Err(VolError::Corrupt(_))), "{:?}", r.map(|_| ()));
}

/// A volume three levels deep: `l1` second-level pages with `leaves` mapping leaves each, one chunk per leaf.
fn deep_image(l1: u64, leaves: u64) -> (Vec<u8>, u64, Vec<u64>) {
    let d = dev(512, 4 * l1 * leaves + 64, 4096, 8);
    let mut p = Pool::format(d.clone(), cfg(4096)).unwrap();
    let v = p.create_volume("deep", l1 * INNER_FANOUT * LEAF_FANOUT * 4096, 1).unwrap();
    let chunks: Vec<u64> = (0..l1).flat_map(|a| (0..leaves).map(move |b| (a * INNER_FANOUT + b) * LEAF_FANOUT)).collect();
    for (n, &c) in chunks.iter().enumerate() {
        p.write(v, c * 8, &block(c + 1, 512), false, Normal).unwrap();
        if n % 32 == 31 {
            p.commit().unwrap();
        }
    }
    p.commit().unwrap();
    (d.durable(), v, chunks)
}

/// A deep tree is read a level at a time across a page's siblings when the cache has room: the leaves below all
/// eight second-level pages come in one batch, not eight; a small cache reads ahead less and opens the same pool.
#[test]
fn a_deep_tree_reads_the_leaves_below_many_siblings_together() {
    let (image, v, chunks) = deep_image(8, 10);
    for cache in [16_384usize, 32, 4] {
        let counting = Counting::new(MemDev::from_image("c", 512, 8, image.clone()).unwrap(), false);
        let mut p = Pool::open(counting.clone(), Config { cache_pages: cache, ..cfg(4096) }).unwrap();
        let plain = Pool::open(Arc::new(MemDev::from_image("plain", 512, 8, image.clone()).unwrap()), Config { cache_pages: 16_384, ..cfg(4096) }).unwrap();
        assert_eq!(p.stats(), plain.stats(), "cache {cache}: the counts the open rebuilt");
        let o = p.open_time;
        assert_eq!(o.entries, 80, "cache {cache}: one chunk per leaf");
        if cache == 16_384 {
            // The root's eight children, then the 80 leaves below them; alone: the table, the record, the root.
            assert_eq!((o.batches, o.batch_pages, o.singles), (2, 88, 3), "cache {cache}");
        } else {
            assert!(o.batches > 2, "cache {cache}: less room, more batches ({})", o.batches);
        }
        for &c in &chunks {
            assert_eq!(read_stamp(&mut p, v, c * 8), c + 1, "cache {cache}: chunk {c}");
        }
    }
}
