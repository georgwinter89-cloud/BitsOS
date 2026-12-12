//! The volume's state behind its lock (`ext4.vol`): superblock, group descriptors, the inodes in memory, and
//! block and inode I/O through a transaction. A file's data is written without the lock (`flight`).

use crate::dev::Dev;
use crate::gd::{self, Table};
use crate::inode::DiskInode;
use crate::journal::Journal;
use crate::le::*;
use crate::sb::{self, Geo};
use crate::tx::Tx;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::cell::Cell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use alloc::vec;
use alloc::vec::Vec;
use crate::errno::*;
use vfs::abi::Time;

/// An inode the VFS holds (or one being changed).
pub struct Node {
    pub di: DiskInode,
    /// VFS inodes for it (normally one; two only while a racing lookup's loser is dropped): freeing waits
    /// for the last `forget` (unlinked while open: on the orphan list).
    pub holders: u32,
    /// File pages promised blocks by `write_at` that the write-back has not allocated yet (ENOSPC at write):
    /// page -> blocks promised.
    pub reserved: BTreeMap<u64, u32>,
    /// `di`'s st_blocks for stat without the volume lock (the file's ops object holds it too, FS-STALL).
    pub blocks: Arc<AtomicU64>,
}

pub struct State {
    pub dev: Arc<dyn Dev>,
    pub geo: Geo,
    pub sb: Vec<u8>,
    pub gd: Table,
    pub nodes: BTreeMap<u32, Node>,
    /// Blocks promised to cached file data (the sum of the nodes' reservations, in blocks).
    pub reserved: u64,
    /// FS-W: the write-back steps whose data is at the device now, and the blocks they claimed.
    pub flights: crate::flight::Flights,
    /// FS-W2, no journal: freed blocks that wait for the device flush that makes their free durable.
    pub held: crate::held::Held,
    pub now: fn() -> Time,
    pub next_gen: u32,
    pub writable: bool,
    /// Bytes written to the device (superblock `s_kbytes_written`).
    pub written: u64,
    /// The internal journal (FS-8b); None: no journal, or one V2 does not use (then read-only).
    pub jnl: Option<Journal>,
    /// The superblock on disk says "not cleanly unmounted" (and "needs recovery" with a journal).
    pub dirty: bool,
    /// Frozen for a snapshot (VS-2): no change reaches the disk until the thaw.
    pub frozen: bool,
    /// Set when a failed write stopped the volume (`failed`), read without the lock (`Volume::writable`).
    pub stopped: Arc<AtomicBool>,
    /// FS-STALL: a read-only call that must not wait for the device under the lock: a block the device's cache does
    /// not hold ends it with `MISS` (noted in `miss`), the caller reads it with the lock released and asks again.
    pub no_io: Cell<bool>,
    pub miss: Cell<Option<(u64, usize)>>,
    /// BIGDIR: the directories' indexes and their numbers for fstat (`vol_dirx`).
    pub dirx: crate::vol_dirx::Dirs,
    /// Extent lookups of `reserve_pages` on this volume (`runs`; read by its tests).
    pub map_lookups: Cell<u64>,
}

/// The internal errno of a read that stopped at a block not in the device's cache (`State::no_io`); never leaves the
/// volume (`Volume::read_op`).
pub const MISS: i64 = -1;

impl State {
    pub fn bs(&self) -> usize {
        self.geo.bs as usize
    }
    pub fn now(&self) -> Time {
        (self.now)()
    }
    /// A metadata block as this transaction sees it.
    pub fn read(&self, tx: Option<&Tx>, blk: u64) -> Result<Vec<u8>, i64> {
        if let Some(d) = tx.and_then(|t| t.get(blk)) {
            return Ok(d.to_vec());
        }
        if let Some(j) = self.jnl.as_ref() {
            if let Some(d) = j.run.blocks.get(&blk) {
                return Ok(d.clone());
            }
            if let Some(d) = j.committing.as_ref().and_then(|c| c.blocks.get(&blk)) {
                return Ok(d.clone());
            }
        }
        self.read_block(blk)
    }
    pub fn read_block(&self, blk: u64) -> Result<Vec<u8>, i64> {
        if blk >= self.geo.blocks {
            klog::event!(Warn, "ext4", "block.out_of_range", block = blk);
            return Err(EUCLEAN);
        }
        let mut b = Vec::new();
        b.try_reserve_exact(self.bs()).map_err(|_| ENOMEM)?;
        b.resize(self.bs(), 0);
        self.dev_read(blk * self.geo.bs, &mut b)?;
        Ok(b)
    }
    fn dev_read(&self, at: u64, buf: &mut [u8]) -> Result<(), i64> {
        if !self.no_io.get() {
            return self.dev.read(at, buf);
        }
        if self.dev.read_cached(at, buf)? {
            return Ok(());
        }
        self.miss.set(Some((at, buf.len())));
        Err(MISS)
    }
    /// Reads `n` consecutive blocks into `buf` (file data).
    pub fn read_blocks(&self, blk: u64, buf: &mut [u8]) -> Result<(), i64> {
        self.read_blocks_as(blk, buf, false)
    }
    /// `read_blocks` for file data the caller writes back with `write_data_block` (`Dev::read_data`).
    pub fn read_data_block(&self, blk: u64, buf: &mut [u8]) -> Result<(), i64> {
        self.read_blocks_as(blk, buf, true)
    }
    fn read_blocks_as(&self, blk: u64, buf: &mut [u8], data: bool) -> Result<(), i64> {
        let n = (buf.len() as u64).div_ceil(self.geo.bs);
        if blk.checked_add(n).is_none_or(|e| e > self.geo.blocks) {
            return Err(EUCLEAN);
        }
        if data {
            self.dev.read_data(blk * self.geo.bs, buf)?;
        } else {
            self.dev_read(blk * self.geo.bs, buf)?;
        }
        // Metadata of the running journal transaction and of the one in flight (directory blocks, slow symlinks)
        // is not home yet; the running one is newer.
        if let Some(j) = self.jnl.as_ref() {
            let bs = self.geo.bs as usize;
            let flight = j.committing.as_ref().map(|c| c.blocks.range(blk..blk + n));
            for (b, d) in flight.into_iter().flatten().chain(j.run.blocks.range(blk..blk + n)) {
                let at = (*b - blk) as usize * bs;
                let end = (at + bs).min(buf.len());
                buf[at..end].copy_from_slice(&d[..end - at]);
            }
        }
        Ok(())
    }
    pub fn write_blocks(&mut self, blk: u64, data: &[u8]) -> Result<(), i64> {
        let n = (data.len() as u64).div_ceil(self.geo.bs);
        if blk.checked_add(n).is_none_or(|e| e > self.geo.blocks) || blk < self.geo.first_data_block {
            return Err(EUCLEAN);
        }
        self.written += data.len() as u64;
        self.dev.write(blk * self.geo.bs, data)
    }
    /// `write_blocks` for blocks of file data: `Dev::write_data` (on a disk straight to it, beside its cache).
    pub fn write_data_block(&mut self, blk: u64, data: &[u8]) -> Result<(), i64> {
        let n = (data.len() as u64).div_ceil(self.geo.bs);
        if blk.checked_add(n).is_none_or(|e| e > self.geo.blocks) || blk < self.geo.first_data_block {
            return Err(EUCLEAN);
        }
        self.written += data.len() as u64;
        self.dev.write_data(blk * self.geo.bs, data)
    }

    /// Where inode `ino` lives: (block, byte offset in it).
    pub fn inode_loc(&self, ino: u32) -> Result<(u64, usize), i64> {
        if ino == 0 || ino > self.geo.inodes {
            return Err(EUCLEAN);
        }
        let g = (ino - 1) / self.geo.ipg;
        let idx = ((ino - 1) % self.geo.ipg) as u64;
        let byte = idx * self.geo.inode_size as u64;
        Ok((self.gd.inode_table(g) + byte / self.geo.bs, (byte % self.geo.bs) as usize))
    }
    /// The inode as on disk (or as this transaction changed it; or the node's copy when the VFS holds it).
    pub fn inode(&self, tx: Option<&Tx>, ino: u32) -> Result<DiskInode, i64> {
        if let Some(n) = self.nodes.get(&ino) {
            return Ok(n.di.clone());
        }
        let (blk, off) = self.inode_loc(ino)?;
        let b = self.read(tx, blk)?;
        let raw = b.get(off..off + self.geo.inode_size).ok_or(EUCLEAN)?.to_vec();
        let di = DiskInode { ino, raw };
        if !di.csum_ok(&self.geo) {
            klog::event!(Warn, "ext4", "inode.badcrc", ino = ino);
            return Err(EBADMSG);
        }
        if di.extra_isize() > 0 && (128 + di.extra_isize() > self.geo.inode_size || di.extra_isize() % 4 != 0) {
            klog::event!(Warn, "ext4", "inode.bad_extra_isize", ino = ino, extra = di.extra_isize());
            return Err(EUCLEAN);
        }
        Ok(di)
    }
    /// Writes `di` (sealed with its checksum) into its inode-table block in `tx`, and into the node.
    pub fn put_inode(&mut self, tx: &mut Tx, di: &mut DiskInode) -> Result<(), i64> {
        if di.size() > 0x7FFF_FFFF && g32(&self.sb, sb::FEATURE_RO_COMPAT) & sb::ro::LARGE_FILE == 0 {
            // `ext4_do_update_inode` (linux-7.3.1/fs/ext4/inode.c:5792-5822): the first size past 2 GiB sets
            // large_file in the same change (sync with it here: the superblock goes in this transaction).
            self.save_sb(tx);
            let f = g32(&self.sb, sb::FEATURE_RO_COMPAT) | sb::ro::LARGE_FILE;
            p32(&mut self.sb, sb::FEATURE_RO_COMPAT, f);
            tx.sb_dirty = true;
            klog::event!(Info, "ext4", "feature.large_file", ino = di.ino);
        }
        di.bump_version();
        di.seal(&self.geo);
        let (blk, off) = self.inode_loc(di.ino)?;
        let mut b = self.read(Some(tx), blk)?;
        b.get_mut(off..off + self.geo.inode_size).ok_or(EUCLEAN)?.copy_from_slice(&di.raw);
        tx.put(blk, b);
        if di.is_dir() {
            self.dirx.inode_put(tx, di, &self.geo);
        }
        if let Some(n) = self.nodes.get_mut(&di.ino) {
            tx.undo_nodes.entry(di.ino).or_insert_with(|| n.di.raw.clone());
            n.di = di.clone();
            n.blocks.store(di.blocks512(&self.geo), Ordering::Relaxed);
        }
        Ok(())
    }

    pub fn free_blocks(&self) -> u64 {
        lohi(g32(&self.sb, sb::FREE_BLOCKS_LO), if self.geo.is64() { g32(&self.sb, sb::FREE_BLOCKS_HI) } else { 0 })
    }
    pub fn free_inodes(&self) -> u32 {
        g32(&self.sb, sb::FREE_INODES)
    }
    /// Notes the superblock and group `g`'s descriptor before a change (for `abort`).
    pub fn save_sb(&self, tx: &mut Tx) {
        if tx.undo_sb.is_none() {
            tx.undo_sb = Some(self.sb.clone());
        }
    }
    pub fn save_gd(&self, tx: &mut Tx, g: u32) {
        tx.undo_gd.entry(g).or_insert_with(|| self.gd.desc(g).to_vec());
    }
    /// Forgets a transaction that will not be committed: the in-memory superblock, descriptors and inodes
    /// are as before it (the disk never saw it).
    pub fn abort(&mut self, mut tx: Tx) {
        self.dirx.abort(&tx.settle_dirs());
        let late = self.flights.late_among(&tx.freed);
        self.flights.late_unfreed(late);
        if let Some(s) = tx.undo_sb.take() {
            self.sb = s;
        }
        for (g, d) in core::mem::take(&mut tx.undo_gd) {
            self.gd.desc_mut(g).copy_from_slice(&d);
        }
        for (ino, raw) in core::mem::take(&mut tx.undo_nodes) {
            if let Some(n) = self.nodes.get_mut(&ino) {
                n.di.raw = raw;
                n.blocks.store(n.di.blocks512(&self.geo), Ordering::Relaxed);
            }
        }
    }
    /// A failed write leaves memory ahead of the disk: no more writes until e2fsck (Linux errors=remount-ro).
    pub fn failed(&mut self, e: i64) -> i64 {
        self.dirx.clear();
        if self.writable {
            self.writable = false;
            self.stopped.store(true, Ordering::Release);
            klog::event!(Error, "ext4", "write.failed", errno = e; "volume now read-only (errors=remount-ro)");
        }
        if e == ETIMEDOUT { EIO } else { e }
    }
    /// VS-H CR 5, "a slow pool must not turn into a read-only /data": a commit that failed on the device's timeout
    /// wrote nothing a later commit cannot write again, so the volume stays writable and the caller answers EIO.
    /// False for a media error and for a volume another step already stopped: those go to `failed`.
    /// `Dev::take_timed_out` was forgotten when the commit began (`timeout_begin`), so an older data write's timeout
    /// does not excuse this failure.
    pub fn just_slow(&mut self, e: i64) -> bool {
        // ETIMEDOUT: the failed request itself timed out (`CachedDiskDev`); the device-wide flag only for devices
        // that cannot say so per request.
        if self.writable && (e == ETIMEDOUT || (e == EIO && self.dev.take_timed_out())) {
            klog::event!(Warn, "ext4", "commit.timeout", errno = e; "the device timed out; the volume stays writable, the next commit writes it again");
            return true;
        }
        false
    }
    /// The commit a full log asked for in the middle of an operation (`join`) found no memory for the log
    /// writer's buffers: nothing of it is on the disk that the next commit does not write again (`commit_failed`
    /// lets the same failure of the 5-second commit pass), and the transaction that waited for it has not joined.
    /// So the operation answers ENOMEM and the volume stays writable; a /data that went read-only because memory
    /// was short for a moment would need a restart and an e2fsck. False once something else stopped the volume
    /// (failed home writes: `end_commit`).
    pub fn just_nomem(&mut self, e: i64) -> bool {
        if self.writable && e == ENOMEM {
            klog::event!(Warn, "ext4", "commit.nomem"; "no memory for a commit in the middle of an operation; the operation fails, the volume stays writable, the next commit writes it again");
            return true;
        }
        false
    }
    pub fn timeout_begin(&self) {
        let _ = self.dev.take_timed_out();
    }
    pub fn set_free(&mut self, tx: &mut Tx, blocks: u64, inodes: u32) {
        self.save_sb(tx);
        self.sb = sb::with_counts(&self.sb, &self.geo, blocks, inodes);
        tx.sb_dirty = true;
    }
    /// Group `g`'s descriptor changed: reseal it and mark its table block.
    pub fn gd_changed(&mut self, tx: &mut Tx, g: u32) {
        self.gd.seal(&self.geo, g);
        tx.gd_dirty.insert(g as u64 / self.geo.descs_per_block());
    }

    /// Runs one change in a transaction of its own: committed when `f` succeeds, forgotten when it fails.
    pub fn with_tx<T>(&mut self, f: impl FnOnce(&mut State, &mut Tx) -> Result<T, i64>) -> Result<T, i64> {
        let mut tx = Tx::new();
        match f(self, &mut tx) {
            Ok(v) => {
                self.commit(tx)?;
                Ok(v)
            }
            Err(e) => {
                self.abort(tx);
                Err(e)
            }
        }
    }

    /// Writes a transaction (see `tx`): joined to the running journal transaction, or (no journal) to the
    /// blocks' home places.
    pub fn commit(&mut self, mut tx: Tx) -> Result<(), i64> {
        if tx.is_empty() {
            // It changed no block; whatever it noted of a directory is not worth trusting.
            self.dirx.abort(&tx.settle_dirs());
            return Ok(());
        }
        if !self.writable {
            self.dirx.abort(&tx.settle_dirs());
            return Err(EROFS);
        }
        if self.frozen {
            klog::event!(Warn, "ext4", "commit.frozen"; "a change reached a frozen volume; refused");
            self.abort(tx);
            return Err(EBUSY);
        }
        let before = if self.dirty { None } else { tx.undo_sb.clone() };
        self.timeout_begin();
        let r = self.ensure_dirty_from(before).and_then(|()| if self.jnl.is_some() { self.join_tx(&mut tx) } else { self.commit_inner(&mut tx) });
        let Err(e) = r else {
            // Written or joined: the indexes are as the disk will be.
            tx.settle_dirs();
            return Ok(());
        };
        // With a journal, a failure here left this transaction out of the running one (`join` commits the running
        // one before it adds to it; a write around the log stops the volume itself): forgotten like a frozen
        // volume's. Without a journal its blocks may be half written, so it stops the volume whatever the cause.
        if self.jnl.is_some() && (self.just_slow(e) || self.just_nomem(e)) {
            self.abort(tx);
            return Err(if e == ETIMEDOUT { EIO } else { e });
        }
        // `failed` forgets every index.
        tx.settle_dirs();
        Err(self.failed(e))
    }
    /// The blocks of `tx` in FS-8a's order (early, descriptors, superblock, the rest).
    fn tx_blocks(&mut self, tx: &mut Tx, sb_block: bool) -> Result<Vec<(u64, Vec<u8>)>, i64> {
        let (early, late) = tx.take();
        let mut out = early;
        for nr in core::mem::take(&mut tx.gd_dirty) {
            let dpb = self.geo.descs_per_block() as usize;
            let ds = self.geo.desc_size;
            let first = nr as usize * dpb * ds;
            // Unused tail of the last table block: as it was on disk (mkfs leaves zeros).
            let mut blk = vec![0u8; self.bs()];
            let end = (first + dpb * ds).min(self.gd.raw.len());
            if first < end {
                blk[..end - first].copy_from_slice(&self.gd.raw[first..end]);
            }
            out.push((gd::desc_block(&self.geo, nr), blk));
        }
        if tx.sb_dirty && sb_block {
            self.stamp_super();
            out.push(self.sb_block()?);
        }
        out.extend(late);
        Ok(out)
    }
    fn join_tx(&mut self, tx: &mut Tx) -> Result<(), i64> {
        let blocks = self.tx_blocks(tx, true)?;
        let freed = core::mem::take(&mut tx.freed);
        // The frees leave `tx` here: if the join fails, `abort` no longer sees them.
        let late = self.flights.late_among(&freed);
        let r = self.join(blocks, freed);
        if r.is_err() {
            self.flights.late_unfreed(late);
        }
        r
    }
    fn commit_inner(&mut self, tx: &mut Tx) -> Result<(), i64> {
        let late = tx.take_late();
        let blocks = self.tx_blocks(tx, false)?;
        for (b, d) in &blocks {
            self.write_blocks(*b, d)?;
        }
        if tx.sb_dirty {
            self.write_super()?;
        }
        for (b, d) in &late {
            self.write_blocks(*b, d)?;
        }
        Ok(())
    }
    /// Before the first change after a mount or a clean sync: the superblock on disk says "not clean" (and
    /// "needs recovery" with a journal), as of `before` (the superblock before the change being committed)
    /// when given, so the disk never holds counts ahead of its bitmaps.
    pub fn ensure_dirty(&mut self) -> Result<(), i64> {
        self.ensure_dirty_from(None)
    }
    pub fn ensure_dirty_from(&mut self, before: Option<Vec<u8>>) -> Result<(), i64> {
        if self.dirty || !self.writable {
            return Ok(());
        }
        let t = self.now().sec;
        let journal = self.jnl.is_some();
        let mark = |sb: &mut Vec<u8>| {
            let s = g16(sb, sb::STATE) & !sb::STATE_VALID;
            p16(sb, sb::STATE, s);
            p32(sb, sb::MTIME, t as u32);
            let mc = g16(sb, sb::MNT_COUNT).wrapping_add(1);
            p16(sb, sb::MNT_COUNT, mc);
            if journal {
                let f = g32(sb, sb::FEATURE_INCOMPAT) | sb::incompat::RECOVER;
                p32(sb, sb::FEATURE_INCOMPAT, f);
            }
        };
        mark(&mut self.sb);
        match before {
            Some(mut b) => {
                mark(&mut b);
                self.write_sb_image(&mut b)?;
            }
            None => self.write_super()?,
        }
        self.dirty = true;
        Ok(())
    }
    /// The write time and bytes written, into the in-memory superblock (sealed).
    fn stamp_super(&mut self) {
        let t = self.now().sec;
        p32(&mut self.sb, sb::WTIME, t as u32);
        p8(&mut self.sb, 0x274, (t >> 32) as u8);
        let kb = g64(&self.sb, sb::KBYTES_WRITTEN) + self.written / 1024;
        self.written %= 1024;
        p64(&mut self.sb, sb::KBYTES_WRITTEN, kb);
        sb::set_checksum(&mut self.sb, &self.geo);
    }
    /// The primary superblock (byte 1024) written directly, with the time of this write and the bytes
    /// written (state changes outside a transaction: dirty/clean marks).
    pub fn write_super(&mut self) -> Result<(), i64> {
        self.stamp_super();
        let s = self.sb.clone();
        self.dev.write(sb::OFFSET, &s)
    }
    fn write_sb_image(&mut self, img: &mut [u8]) -> Result<(), i64> {
        self.stamp_super();
        for f in [sb::WTIME, sb::KBYTES_WRITTEN, sb::KBYTES_WRITTEN + 4] {
            let v = g32(&self.sb, f);
            p32(img, f, v);
        }
        p8(img, 0x274, g8(&self.sb, 0x274));
        sb::set_checksum(img, &self.geo);
        self.dev.write(sb::OFFSET, img)
    }
}

impl State {
    /// Promises blocks for the unmapped blocks of file pages [first, last] (see `Volume::reserve`).
    pub fn reserve_pages(&mut self, ino: u32, first: u64, last: u64) -> Result<(), i64> {
        let bs = self.geo.bs;
        let bpp = (4096 / bs).max(1);
        let Some(n) = self.nodes.get(&ino) else { return Ok(()) };
        let di = n.di.clone();
        let mapped_end = di.size().div_ceil(4096);
        let mut add: Vec<(u64, u32)> = Vec::new();
        let mut runs = crate::runs::Runs::default();
        for p in first..=last {
            if n.reserved.contains_key(&p) {
                continue;
            }
            let mut need = 0u32;
            for k in 0..bpp {
                let l = p * bpp + k;
                // A block a step in flight writes is mapped when the step ends (its blocks are claimed).
                let mapped = self.flights.covers(ino, l) || (p < mapped_end && l < 1 << 32 && runs.mapped(self, &di, l as u32)?);
                if !mapped {
                    need += 1;
                }
            }
            if need > 0 {
                add.push((p, need));
            }
        }
        let total: u64 = add.iter().map(|a| a.1 as u64).sum();
        if total == 0 {
            return Ok(());
        }
        // The root reserve is for root (and s_def_resuid/resgid) only; extent-tree blocks a write-back may
        // need come out of it for anyone.
        // The caller's credentials are asked only when the reserve decides (not on every write).
        if self.free_now() < self.keep_for(None) + total {
            let who = vfs::inode::current_cred().map(|c| (c.uid, c.gid));
            if who.is_none() || self.free_now() < self.keep_for(who) + total {
                return Err(ENOSPC);
            }
        }
        self.reserved += total;
        if let Some(n) = self.nodes.get_mut(&ino) {
            n.reserved.extend(add);
        }
        Ok(())
    }

    /// Free blocks a metadata allocation for `who` (uid, gid; None: not known, treated as a user) must leave:
    /// the blocks promised to dirty pages, and the root reserve unless `who` may use it (root, `s_def_resuid`
    /// or `s_def_resgid`: `ext4_has_free_clusters`, linux-7.3.1/fs/ext4/balloc.c:624).
    pub fn keep_for(&self, who: Option<(u32, u32)>) -> u64 {
        let (resuid, resgid) = (g16(&self.sb, sb::DEF_RESUID) as u32, g16(&self.sb, sb::DEF_RESGID) as u32);
        let root = who.is_some_and(|(u, g)| u == 0 || u == resuid || (resgid != 0 && g == resgid));
        self.reserved + if root { 0 } else { crate::sb::reserved_blocks(&self.sb, &self.geo) }
    }

    /// Gives back the promises for pages in `pages` (written now, or truncated away); returns the blocks.
    pub fn release_reserved(&mut self, ino: u32, pages: core::ops::Range<u64>) -> u64 {
        let Some(n) = self.nodes.get_mut(&ino) else { return 0 };
        let keys: Vec<u64> = n.reserved.range(pages).map(|(k, _)| *k).collect();
        let mut sum = 0u64;
        for k in keys {
            sum += n.reserved.remove(&k).unwrap_or(0) as u64;
        }
        self.reserved = self.reserved.saturating_sub(sum);
        sum
    }
}

/// Who commits a running transaction that is due (`State::journal_need_commit`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommitDue {
    /// It holds a quarter of the log (W67): the flusher's commit, kicked.
    Flusher,
    /// Space runs out while blocks freed in the running (or flying) one stay busy, or the running one holds half the
    /// log: a change commits first, the volume lock released (`lock_change`), not the allocator under it
    /// (`alloc.commit_for_busy`).
    Now,
}
