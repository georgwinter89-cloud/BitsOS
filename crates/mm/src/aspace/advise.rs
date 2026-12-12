//! `madvise` and `mincore` (MM-5b) with Linux 6.6's semantics (mm/madvise.c, mm/mincore.c).
//!
//! madvise walks the VMAs of the range like `madvise_walk_vmas`: holes are skipped but answer ENOMEM at the end,
//! a VMA that refuses the advice answers at once. What each advice does here:
//! - DONTNEED (and DONTNEED_LOCKED): the pages go (frames back, or back to the file/page cache); the next access
//!   reads zero for anonymous memory, the file's content for a file mapping. The commit stays (Linux).
//! - FREE: anonymous memory only (else EINVAL); freed at once (Linux frees lazily under memory pressure, V2 has
//!   no reclaim, so it gives the memory back now; the content after FREE is undefined on both).
//! - WILLNEED: a file VMA's range is read ahead (BL-4, `vfs_fadvise(WILLNEED)`). COLD, PAGEOUT, MERGEABLE/UNMERGEABLE, DONTDUMP/DODUMP: accepted (no swap, no KSM, no core dumps in
//!   V2), with Linux's refusals for device VMAs.
//! - NORMAL/RANDOM/SEQUENTIAL: Linux's VM_RAND_READ/VM_SEQ_READ, HUGEPAGE/NOHUGEPAGE: VM_HUGEPAGE/VM_NOHUGEPAGE
//!   (split at the range like Linux; MM-13: a huge page the split cuts is split first; HUGEPAGE is what mode
//!   `madvise` asks for, NOHUGEPAGE keeps the VMA page by page). RANDOM and NOHUGEPAGE switch the anonymous
//!   fault-around (MM-12) off for the VMA; NORMAL, SEQUENTIAL and HUGEPAGE leave it on.
//! - DONTFORK/DOFORK, WIPEONFORK/KEEPONFORK: VMA flags `fork` obeys (split at the range like Linux).
//! - POPULATE_READ/WRITE: faults the pages in (a write breaks copy-on-write); EINVAL without the right, EFAULT
//!   for a page past the end of a file.
//! - REMOVE: EINVAL/EACCES as Linux; on a shared mapping of a writable fd the cached pages of the range are
//!   zeroed, so every mapping and read(2) sees zeros as after Linux's hole punch; the frames stay until the page
//!   cache can punch holes (FS change request), the file size stays.
//! - COLLAPSE: EINVAL (MM-13 has no khugepaged and no synchronous collapse). HWPOISON/SOFT_OFFLINE: EPERM (`plan_madvise`).
//! - GUARD_INSTALL (linux-7.3.1/mm/madvise.c:1124): EINVAL on a device or locked VMA; the pages of the range go as
//!   with DONTNEED (their data is lost) and the range is guarded (`guard.rs`): a touch is SIGSEGV, a kernel copy
//!   EFAULT. GUARD_REMOVE (:1252): EINVAL on a device VMA (a locked one is fine); the range is no longer guarded and
//!   reads zero or the file again. Neither splits a VMA.
//!
//! Device VMAs count as Linux's VM_PFNMAP|VM_IO|VM_DONTEXPAND: DONTNEED/FREE/COLD/PAGEOUT/POPULATE, DOFORK and
//! DODUMP are EINVAL there.

use super::{AsCore, Inner, Zap};
use crate::fault::FaultReason;
use crate::linux::{madv, plan_madvise, Errno};
use crate::vma::Vma;
use crate::PAGE;
use alloc::vec::Vec;
use hal::paging::{self, tlb, PageFlags};

klog::counter!(DONTNEED_CALLS, "mm.as.dontneed_calls");

/// Linux `access_ok` on x86-64 for a run-time size: the end must not wrap and must stay in the lower half.
fn access_ok(addr: u64, len: u64) -> bool {
    let sum = addr.wrapping_add(len);
    (sum as i64) >= 0 && sum >= addr
}

/// MADV_REMOVE without a hole punch in the page cache: the cached pages of file pages `first..first + n` read zero
/// from now on (pages not cached are holes already). Bounded by what exists, not by the range: the walk stops at
/// the end of the file and, for tmpfs, jumps from one cached page to the next (`seek_data`), so a huge sparse
/// range does not hold the address-space lock for millions of empty lookups (B4).
fn zero_cached(f: &crate::vma::FileRef, first: u64, n: u64) {
    let Some(cache) = f.backing.file().and_then(|m| m.inode().page_cache()) else { return };
    let zeros = [0u8; 512];
    let end = first.saturating_add(n).min(cache.size().div_ceil(PAGE));
    let mut pgoff = first;
    while pgoff < end {
        // The next page with data at or after `pgoff` (tmpfs: the next cached page; with a backend: `pgoff`).
        let Some(at) = pgoff.checked_mul(PAGE).and_then(|pos| cache.seek_data(pos, false)) else { break };
        pgoff = pgoff.max(at / PAGE);
        if pgoff >= end {
            break;
        }
        if let Some(p) = cache.cached(pgoff) {
            for off in (0..PAGE as usize).step_by(zeros.len()) {
                p.write(off, &zeros);
            }
            p.set_dirty();
        }
        pgoff += 1;
    }
}

impl AsCore {
    /// L7-VFS D4, for the measurement ktest `mm.as.ptr_measure` only: MADV_DONTNEED of [start, end) as Linux
    /// 7.3.1 with CONFIG_PT_RECLAIM does it (mm/madvise.c:860): the page tables the range empties whole go too.
    #[cfg(not(bitsos_no_ktests))]
    pub(crate) fn test_dontneed_reclaim(&self, start: u64, end: u64) -> Result<(), Errno> {
        let mut g = self.inner.lock();
        let segs = Self::segments(&g, start, end)?;
        self.unmap_pages(&mut g, start, end, &segs, tlb::Cause::Madvise, (start, end));
        Ok(())
    }

    /// `madvise(start, len, behavior)`.
    pub fn sys_madvise(&self, start: u64, len: u64, behavior: u64) -> Result<(), Errno> {
        let Some((start, end)) = plan_madvise(start, len, behavior)? else { return Ok(()) };
        let mut g = self.inner.lock();
        // MM-11: what DONTNEED and FREE take out of every VMA of the call goes in one round, also when a later
        // VMA ends the walk with an error (the earlier ones changed, as in Linux's `madvise_walk_vmas`).
        let zaps = matches!(behavior, madv::DONTNEED | madv::DONTNEED_LOCKED | madv::FREE | madv::GUARD_INSTALL);
        let mut z = zaps.then(|| Zap::begin(self, &g, tlb::Cause::Madvise));
        let r = self.advise_range(&mut g, start, end, behavior, z.as_mut());
        if let Some(z) = z {
            self.zap_end(&mut g, z);
        }
        r
    }

    fn advise_range(&self, g: &mut Inner, start: u64, end: u64, behavior: u64, mut z: Option<&mut Zap>) -> Result<(), Errno> {
        let mut at = start;
        let mut unmapped = false;
        loop {
            let Some(v) = g.space.tree.next_from(at).cloned() else { return Err(Errno::NoMem) };
            if at < v.start {
                unmapped = true;
                at = v.start;
                if at >= end {
                    break;
                }
            }
            let to = v.end.min(end);
            self.advise_one(g, &v, at, to, behavior, z.as_deref_mut())?;
            at = to;
            if at >= end {
                break;
            }
        }
        if unmapped { Err(Errno::NoMem) } else { Ok(()) }
    }

    fn advise_one(&self, g: &mut Inner, v: &Vma, s: u64, e: u64, behavior: u64, z: Option<&mut Zap>) -> Result<(), Errno> {
        let device = v.file.as_ref().is_some_and(|f| f.device.is_some());
        // MM-13: advice that splits the VMA at an unaligned address splits the 2 MiB leaf there first (Linux
        // `__split_vma` -> `vma_adjust_trans_huge`), so a huge leaf never spans two VMAs.
        let set = |g: &mut Inner, f: &mut dyn FnMut(&mut Vma)| {
            self.split_edges(g, s, e, tlb::Cause::Madvise);
            g.space.tree.update(s, e, f).map_err(|_| Errno::Again)
        };
        match behavior {
            madv::DONTNEED | madv::DONTNEED_LOCKED | madv::FREE => {
                // `madvise_dontneed_free_valid_vma`: VM_LOCKED only for DONTNEED_LOCKED.
                if device || (behavior == madv::FREE && v.file.is_some()) || (v.flags.locked && behavior != madv::DONTNEED_LOCKED) {
                    return Err(Errno::Inval);
                }
                let segs = Self::segments(g, s, e)?;
                // The VMA stays: no page table is freed, so the round need not ask CPUs that hold the space lazily.
                // Linux 7.3.1 with CONFIG_PT_RECLAIM (CachyOS) frees a page table a DONTNEED empties whole
                // (linux-7.3.1/mm/madvise.c:860, memory.c:2113); measured slower here (plan/spec/storage.md §3.4),
                // for 4 KiB per 2 MiB, so V2 keeps it.
                match z {
                    Some(z) => self.zap_pages(g, z, s, e, &segs, (0, 0)),
                    None => self.unmap_pages(g, s, e, &segs, tlb::Cause::Madvise, (0, 0)),
                }
                DONTNEED_CALLS.inc();
                Ok(())
            }
            // `is_valid_guard_vma`: VM_SPECIAL (V2's device VMAs) never; VM_LOCKED not for an install.
            madv::GUARD_INSTALL if device || v.flags.locked => Err(Errno::Inval),
            madv::GUARD_INSTALL => {
                let segs = Self::segments(g, s, e)?;
                g.guards.add(s, e).map_err(|_| Errno::NoMem)?;
                match z {
                    Some(z) => self.zap_pages(g, z, s, e, &segs, (0, 0)),
                    None => self.unmap_pages(g, s, e, &segs, tlb::Cause::Madvise, (0, 0)),
                }
                Ok(())
            }
            madv::GUARD_REMOVE if device => Err(Errno::Inval),
            madv::GUARD_REMOVE => {
                g.guards.reserve_cut().map_err(|_| Errno::NoMem)?;
                g.guards.remove(s, e);
                Ok(())
            }
            madv::COLD | madv::PAGEOUT if device => Err(Errno::Inval),
            madv::POPULATE_READ | madv::POPULATE_WRITE => self.populate_advice(g, v, s, e, behavior == madv::POPULATE_WRITE),
            madv::REMOVE => match &v.file {
                None => Err(Errno::Inval),
                // `vma_is_shared_maywrite` (CachyOS 7.2; 6.6 still asked for VM_WRITE): MAP_SHARED of a writable fd
                // (VM_MAYWRITE). A shared mapping of a read-only fd must never zero the file.
                Some(f) if !f.shared || !f.may_write => Err(Errno::Acces),
                Some(f) if f.device.is_some() => Err(Errno::OpNotSupp),
                Some(f) => {
                    zero_cached(f, v.pgoff_at(s).unwrap_or(0), (e - s) / PAGE);
                    Ok(())
                }
            },
            madv::DODUMP if device => Err(Errno::Inval),
            // linux-7.3.1/mm/madvise.c:1381-1389: each one clears the other.
            madv::NORMAL => set(g, &mut |x| (x.flags.rand_read, x.flags.seq_read) = (false, false)),
            madv::RANDOM => set(g, &mut |x| (x.flags.rand_read, x.flags.seq_read) = (true, false)),
            madv::SEQUENTIAL => set(g, &mut |x| (x.flags.rand_read, x.flags.seq_read) = (false, true)),
            // linux-7.3.1/mm/khugepaged.c:450-468 (`hugepage_madvise`).
            madv::HUGEPAGE => set(g, &mut |x| (x.flags.hugepage, x.flags.nohugepage) = (true, false)),
            madv::NOHUGEPAGE => set(g, &mut |x| (x.flags.hugepage, x.flags.nohugepage) = (false, true)),
            madv::DONTFORK => set(g, &mut |x| x.flags.dontfork = true),
            madv::DOFORK if device => Err(Errno::Inval),
            madv::DOFORK => set(g, &mut |x| x.flags.dontfork = false),
            madv::WIPEONFORK if v.file.is_some() => Err(Errno::Inval),
            madv::WIPEONFORK => set(g, &mut |x| x.flags.wipeonfork = true),
            madv::KEEPONFORK => set(g, &mut |x| x.flags.wipeonfork = false),
            // BL-4: a file VMA's range is read ahead (`madvise_willneed`); anonymous memory has no swap to read.
            madv::WILLNEED => {
                super::fault::file_will_need(v, s, e);
                Ok(())
            }
            madv::COLLAPSE => Err(Errno::Inval),
            _ => Ok(()),
        }
    }

    /// MADV_POPULATE_READ/WRITE (linux-7.3.1/mm/madvise.c:966 `madvise_populate`, gup.c:1200 `check_vma_flags`):
    /// every page of [s, e) present (written: writable, copy-on-write broken).
    pub(super) fn populate_advice(&self, g: &mut Inner, v: &Vma, s: u64, e: u64, write: bool) -> Result<(), Errno> {
        let device = v.file.as_ref().is_some_and(|f| f.device.is_some());
        if device || (write && !v.prot.write) || (!write && !v.prot.read) {
            return Err(Errno::Inval);
        }
        let err = |r: FaultReason| match r {
            FaultReason::Bus => Errno::Fault,
            _ => Errno::NoMem,
        };
        g.space.tree.mark_anon(s);
        let mut va = s;
        while va < e {
            // `madvise_populate`: a guard's SIGSEGV is EFAULT.
            if g.guards.contains(va) {
                return Err(Errno::Fault);
            }
            match paging::translate(self.root, va) {
                // MM-13: a written aligned 2 MiB takes a huge page, as Linux's populate faults do.
                None if write
                    && let Some(base) = self.huge_base(g, v, va)
                    && self.fill_huge_now(g, base, v) =>
                {
                    continue
                }
                None => self.fill_at(va, v, write).map_err(err)?,
                Some((phys, fl)) if write && !fl.contains(PageFlags::WRITABLE) => self.write_present(g, va, v, phys).map_err(err)?,
                Some(_) => {}
            }
            va += PAGE;
        }
        Ok(())
    }

    /// `mincore(start, len, vec)`: one byte per page, 1 = resident (a frame mapped here, or a file page in the page
    /// cache). EINVAL for an unaligned start, ENOMEM for a range outside user space or with an unmapped page,
    /// EFAULT for `vec`; results are copied in chunks of 4096 pages, as Linux does (a hole after the first chunk
    /// leaves the earlier bytes written).
    pub fn sys_mincore(&self, start: u64, len: u64, vec: u64) -> Result<(), Errno> {
        if start & (PAGE - 1) != 0 {
            return Err(Errno::Inval);
        }
        if !access_ok(start, len) {
            return Err(Errno::NoMem);
        }
        let mut pages = (len >> 12) + (len & (PAGE - 1) != 0) as u64;
        if !access_ok(vec, pages) {
            return Err(Errno::Fault);
        }
        let mut buf: Vec<u8> = Vec::new();
        buf.try_reserve_exact(pages.min(PAGE) as usize).map_err(|_| Errno::Again)?;
        let (mut at, mut out) = (start, vec);
        while pages > 0 {
            buf.clear();
            {
                let g = self.inner.lock();
                let v = g.space.tree.find(at).ok_or(Errno::NoMem)?;
                let end = v.end.min(at + pages.min(PAGE) * PAGE);
                let mut va = at;
                while va < end {
                    buf.push(self.resident(v, va) as u8);
                    va += PAGE;
                }
            }
            self.copy_to_user(out, &buf).map_err(|_| Errno::Fault)?;
            let n = buf.len() as u64;
            pages -= n;
            out += n;
            at += n * PAGE;
        }
        Ok(())
    }

    /// Is the page at `va` of VMA `v` in memory (mincore's answer)?
    fn resident(&self, v: &Vma, va: u64) -> bool {
        if paging::translate(self.root, va).is_some() {
            return true;
        }
        let (Some(f), Some(pgoff)) = (&v.file, v.pgoff_at(va)) else { return false };
        f.device.is_none() && f.backing.file().and_then(|m| m.inode().page_cache()).is_some_and(|c| c.cached(pgoff).is_some())
    }
}
