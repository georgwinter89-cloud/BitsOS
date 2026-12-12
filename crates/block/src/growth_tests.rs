//! EL (wave 69): the queue's cost with many thousand requests. Release 201 hung on the Mini-PC mounting /data:
//! bitsvol's read-ahead sends about 12 000 page reads in one `read_frames` call through the NVMe partition, and the
//! elevator's pick grew about cubically with them (16 000 pages: 42 s on the Gaming-PC).

use crate::disk::{Disk, DiskDevice, Dispatch};
use crate::frames::HeapFrames;
use crate::gpt::Partition;
use crate::policy::DiskKind;
use crate::ramdisk::RamDisk;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use devmodel::block::{BlockDevice, FrameIo, IoBuf, IoPriority};
use std::time::{Duration, Instant};

const BS: u64 = 512;
const PAGE_BLOCKS: u64 = 4096 / BS;
/// Where the partition starts on the disk below.
const FIRST: u64 = 2048;

/// The disk's bytes: the little-endian u32 counter of each 4-byte word (every page reads differently).
fn word_bytes(at_byte: u64, len: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(len);
    for w in 0..len as u64 / 4 {
        v.extend_from_slice(&((at_byte / 4 + w) as u32).to_le_bytes());
    }
    v
}

/// Page `i` of the read: groups of 16 pages side by side, a gap of 16 pages after each group.
fn page_lba(i: u64) -> u64 {
    (i / 16 * 32 + i % 16) * PAGE_BLOCKS
}

/// `pages` one-page reads into frames through a partition stacked on a RAM disk with the Mini-PC NVMe's 1023
/// slots and 64 blocks per call, all in one `DiskDevice::read_frames` as bitsvol's read-ahead sends them. Every
/// page's bytes are checked; returns the time of the call alone.
fn one_call(pages: u64) -> Duration {
    let span = page_lba(pages) + 32 * PAGE_BLOCKS;
    let r = Arc::new(RamDisk::new("el", BS as u32, FIRST + span).with_max_blocks(64).with_queue_depth(1023));
    for i in 0..pages {
        let at = (FIRST + page_lba(i)) * BS;
        r.poke(at as usize, &word_bytes(at, 4096));
    }
    let bottom = Disk::open(r, DiskKind::Ram, Dispatch::Inline).unwrap();
    assert_eq!(bottom.slots(), 1023);
    let part = Partition::new(Arc::new(bottom.part_port(FIRST, span)), "el", FIRST, span, 1, "x").unwrap();
    let pd = Disk::open(Arc::new(part), DiskKind::Stacked, Dispatch::Inline).unwrap();
    let dev = DiskDevice(pd.clone());
    let base = bottom.stats().dispatches;
    let bufs: Vec<IoBuf> = (0..pages).map(|_| IoBuf::new(Arc::new(HeapFrames::new(vec![0xee; 4096])))).collect();
    let ios: Vec<FrameIo> = bufs.iter().enumerate().map(|(i, b)| FrameIo { lba: page_lba(i as u64), buf: b.clone() }).collect();
    let t = Instant::now();
    dev.read_frames(&ios, IoPriority::Normal).unwrap();
    let took = t.elapsed();
    let mut got = vec![0u8; 4096];
    for (i, b) in bufs.iter().enumerate() {
        assert!(b.read(0, &mut got));
        assert!(got == word_bytes((FIRST + page_lba(i as u64)) * BS, 4096), "page {i} of {pages} read wrong");
    }
    assert_eq!((pd.pending(), bottom.pending()), ((0, 0), (0, 0)), "every request answered");
    // Groups of 16 pages, 8 pages per call of 64 blocks: two device requests per group.
    assert_eq!(bottom.stats().dispatches - base, pages / 8);
    took
}

/// 16 000 page reads in one call cost at most about n log n more than 2000 (both sizes measured in one run, the
/// fastest of a few rounds, so a loaded host does not decide it). Fails while a pick of the elevator or a check of
/// the order walks the whole queue: that grew about cubically (42 s for 16 000 pages). The disk's request list by id
/// (`disk/reqs.rs`) is too small a share to fail it alone; the disk tests cover that it finds the right request.
#[test]
fn sixteen_thousand_page_reads_cost_about_n_log_n() {
    let (small, big) = (2000u64, 16_000u64);
    let mut ts = Duration::MAX;
    let mut tb = Duration::MAX;
    for _ in 0..5 {
        ts = ts.min(one_call(small));
        tb = tb.min(one_call(big));
    }
    let nlogn = |n: u64| n as f64 * (n as f64).log2();
    // n log n gives 10.2; twice that leaves room for the larger working set's cache misses, n^2 would be 64.
    let limit = 2.0 * nlogn(big) / nlogn(small);
    let ratio = tb.as_secs_f64() / ts.as_secs_f64().max(1e-6);
    assert!(ratio <= limit, "{big} pages took {tb:?}, {small} took {ts:?}: {ratio:.1} times, at most {limit:.1} allowed");
}
