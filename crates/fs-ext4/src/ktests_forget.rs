//! ATOMIC-3: a mount whose dentry tree holds thousands of ext4 files is dropped (`Dentry::prune`): each file's drop
//! notes its inode for the volume (`Volume::forget`) under whatever lock the dropper holds. Before, the list grew
//! there from nothing to 16 KiB, a heap block the kernel could not reclaim for (the Mini-PC's "memory allocation
//! of 8192 bytes failed"); now each inode brings its own place from `Volume::hold`.
//!
//! - `fs.ext4.forget_many`: 3000 files made on a fresh volume, its mount dropped; `mm.heap.atomic_large` (the
//!   detector) does not grow while the tree goes, and the next call on the volume lets go of every inode once the
//!   write-back's passes let go of the files too (`held_after_writeback`). The counter is the whole kernel's: a
//!   round that saw another thread's request is run again (three rounds; the old list grew in every one).

use crate::mkfs::{self, MkfsOptions};
use crate::{mount, MemDev, Options};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use ktest::{kassert, ktest, TestResult};

const FILES: usize = 3000;
const ROUNDS: usize = 3;

fn e<T: core::fmt::Debug>(x: T) -> String {
    format!("{x:?}")
}

fn atomic_large() -> u64 {
    klog::metrics::snapshot().find(|(n, _)| *n == "mm.heap.atomic_large").map_or(0, |(_, v)| v)
}

/// One round: the counter's growth while the tree went.
fn round(r: usize) -> Result<u64, String> {
    let dev = Arc::new(MemDev::new(vec![0u8; 48 << 20]));
    let mut o = MkfsOptions::new(b"forget", [r as u8 + 3; 16], [5; 16], vfs::inode::now());
    o.zeroed = true;
    mkfs::format(&*dev, &o).map_err(e)?;
    let ns = vfs::MountNs::new_empty();
    let (v, m) = mount::mount_dev(dev, None, &ns, "/x", Options::default()).map_err(e)?;
    for i in 0..FILES {
        ns.create_file_bytes(format!("/x/f{i}").as_bytes(), 0o644, b"x").map_err(e)?;
    }
    let held = v.held_inodes();
    kassert!(held >= FILES, "round {r}: the volume holds {held} inodes for {FILES} files");
    let before = atomic_large();
    drop(m);
    drop(ns);
    let right_after = v.held_inodes();
    let left = held_after_writeback(&v, right_after)?;
    // After the wait: files the write-back's pass let go of went on its CPU, and their drops count too.
    let grew = atomic_large() - before;
    klog::event!(Info, "ext4", "ktest.forget_many", round = r, held_right_after = right_after, held = left, atomic_large_grew = grew);
    kassert!(left == 0, "round {r}: {left} inodes still held after the mount went ({right_after} right after the drop, two write-back passes did not lower it)");
    Ok(grew)
}

/// The flusher's passes, counted once each has let go of its files (`vfs::writeback::pass_done`, after a release
/// fence); the acquire fence makes those drops visible here.
fn passes() -> u64 {
    let n = klog::metrics::snapshot().find(|(n, _)| *n == "vfs.writeback.passes").map_or(0, |(_, v)| v);
    core::sync::atomic::fence(core::sync::atomic::Ordering::Acquire);
    n
}

/// The flusher runs at least one pass every 5 s and one soon after a kick; this many seconds without two passes is
/// a flusher that does not run, not a slow one.
const NO_PASS_S: u64 = 30;

/// Two passes of the flusher ended (kicked, so they come at its shortest gap, not its period). sync(2) and
/// snapshots write back too but are not counted: only the flusher's pass may still hold the tree's files.
fn two_passes() -> TestResult {
    let seen = passes();
    let mut waited_ms = 0;
    while passes() < seen + 2 {
        kassert!(waited_ms < NO_PASS_S * 1000, "the flusher ended {} write-back passes in {NO_PASS_S} s", passes() - seen);
        vfs::writeback::kick();
        sched::sleep_ns(10_000_000);
        waited_ms += 10;
    }
    Ok(())
}

/// The inodes the volume holds once every holder of the tree's files let go. Besides the mount, a write-back pass
/// holds each file it found registered from its start to its end (`vfs::writeback::flush_all`); a pass the journal
/// kicked while the files were made (W67: `CommitDue::Flusher` past a quarter of the log) may still run when the
/// mount goes, and its files reach `Volume::forget` on the flusher's CPU when it ends (wave 67's gate: 1764 of
/// the 3000 files, those registered when the pass began, held right after the drop). The count rises only after a
/// pass let go, so one rise after the drop is the end of a pass that held files then (one flusher thread); the
/// second is a margin. Waited again while that lowers the count; a count two passes did not lower is held for real.
fn held_after_writeback(v: &crate::Volume, mut left: usize) -> Result<usize, String> {
    while left > 0 {
        two_passes()?;
        let now = v.held_inodes();
        if now >= left {
            break;
        }
        left = now;
    }
    Ok(left)
}

fn forget_many() -> TestResult {
    let mut seen = vec![];
    for r in 0..ROUNDS {
        let grew = round(r)?;
        if grew == 0 {
            return Ok(());
        }
        seen.push(grew);
    }
    Err(format!("mm.heap.atomic_large grew while the tree went, in every round: {seen:?}"))
}
ktest!("fs.ext4.forget_many", Safe, forget_many);
