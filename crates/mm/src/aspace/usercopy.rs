//! The user copies of an address space (MM-5a, MM-5b; split out of `fault.rs`): `copy_from_user`, `copy_to_user`,
//! the page-cache frame copies, the nofault forms, `read_cstr`, `read_u64`/`write_u64` and the loader's forced
//! writes. A copy first makes its range ready (`ensure`): it fills missing pages the VMAs allow and breaks
//! copy-on-write for writes, as the fault path would.

use super::huge;
use super::{AsCore, Inner};
use crate::fault::FaultReason;
use crate::{share, MmError, PAGE};
use alloc::vec::Vec;
use hal::paging::{self, tlb, PageFlags, PageSize};
use ksync::MutexGuard;

klog::counter!(COPY_FILLS, "mm.as.copy_fills");

/// What a user copy needs from a page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    Read,
    Write,
    /// The loader: any page of a mapping that is not PROT_NONE, read-only ones too.
    Load,
}

/// The bytes from `a` to the end of its page, at most `left` (a copy by a thread that does not own the root goes
/// page by page with interrupts off, `tlb::without_lazy`).
fn page_chunk(a: u64, left: usize) -> usize {
    ((PAGE - (a & (PAGE - 1))) as usize).min(left)
}

impl AsCore {
    /// Makes [addr, addr+len) ready for a copy: fills missing pages the VMAs allow (file pages from their file,
    /// a private copy for a write), breaks copy-on-write for writes (and for the loader's forced writes), refuses
    /// the rest.
    pub(crate) fn ensure(&self, g: &mut Inner, addr: u64, len: usize, need: Need) -> Result<(), MmError> {
        if len == 0 {
            return Ok(());
        }
        let end = addr.checked_add(len as u64).filter(|&e| e <= hal::USER_TOP).ok_or(MmError::Fault)?;
        let mut va = addr & !(PAGE - 1);
        let to_mm = |r: FaultReason| match r {
            FaultReason::NoMemory => MmError::NoMemory,
            _ => MmError::Fault,
        };
        while va < end {
            match paging::translate_leaf(self.root, va) {
                Some(l) => {
                    let (phys, fl) = (l.phys, l.flags);
                    if !fl.contains(PageFlags::USER) {
                        return Err(MmError::Fault);
                    }
                    if !fl.contains(PageFlags::WRITABLE) && need != Need::Read {
                        let v = g.space.tree.find(va).cloned().ok_or(MmError::Fault)?;
                        if need == Need::Write {
                            if !v.prot.write {
                                return Err(MmError::Fault);
                            }
                            self.write_present(g, va, &v, phys).map_err(to_mm)?;
                        } else if l.size == PageSize::Size2M {
                            // MM-13: the loader's write through a read-only 2 MiB leaf another space shares: split it,
                            // then the 4 KiB rule below copies the page.
                            if v.private() && !huge::own_exclusive(phys, l.size) {
                                if !self.split_huge_at(g, va, tlb::Cause::Cow) {
                                    return Err(MmError::NoMemory);
                                }
                                continue;
                            }
                        } else if v.private() && !(mm_core::is_user_frame(phys) && share::exclusive(phys)) {
                            // The loader writes through read-only pages: never into a frame another space or
                            // the page cache holds.
                            self.copy_into_place(g, va, &v, phys).map_err(to_mm)?;
                        }
                    }
                }
                None => {
                    let v = g.space.tree.find(va).cloned().ok_or(MmError::Fault)?;
                    if g.guards.contains(va) {
                        return Err(MmError::Fault);
                    }
                    let allowed = match need {
                        Need::Read | Need::Load => v.prot.accessible(),
                        Need::Write => v.prot.write,
                    };
                    if !allowed {
                        return Err(MmError::Fault);
                    }
                    g.space.tree.mark_anon(va);
                    // MM-13: a write into fresh memory takes a huge page as the program's own fault would.
                    if need == Need::Write
                        && let Some(base) = self.huge_base(g, &v, va)
                        && self.fill_huge_now(g, base, &v)
                    {
                        COPY_FILLS.inc();
                        continue;
                    }
                    self.fill_at(va, &v, need == Need::Write).map_err(to_mm)?;
                    COPY_FILLS.inc();
                }
            }
            va += PAGE;
        }
        Ok(())
    }

    #[track_caller]
    fn locked_for(&self, addr: u64, len: usize, need: Need) -> Result<MutexGuard<'_, Inner>, MmError> {
        let mut g = self.inner.lock();
        self.ensure(&mut g, addr, len, need)?;
        Ok(g)
    }

    pub fn copy_from_user(&self, dst: &mut [u8], src: u64) -> Result<(), MmError> {
        let _g = self.locked_for(src, dst.len(), Need::Read)?;
        let root = self.root;
        if tlb::owns_here(root) {
            return hal::usercopy::copy_from_user(root, dst, src).map_err(|_| MmError::Fault);
        }
        let mut off = 0usize;
        while off < dst.len() {
            let a = src.wrapping_add(off as u64);
            let n = page_chunk(a, dst.len() - off);
            let d = &mut dst[off..off + n];
            tlb::without_lazy(root, || hal::usercopy::copy_from_user(root, d, a)).map_err(|_| MmError::Fault)?;
            off += n;
        }
        Ok(())
    }

    pub fn copy_to_user(&self, dst: u64, src: &[u8]) -> Result<(), MmError> {
        let _g = self.locked_for(dst, src.len(), Need::Write)?;
        let root = self.root;
        if tlb::owns_here(root) {
            return hal::usercopy::copy_to_user(root, dst, src).map_err(|_| MmError::Fault);
        }
        let mut off = 0usize;
        while off < src.len() {
            let a = dst.wrapping_add(off as u64);
            let n = page_chunk(a, src.len() - off);
            let s = &src[off..off + n];
            tlb::without_lazy(root, || hal::usercopy::copy_to_user(root, a, s)).map_err(|_| MmError::Fault)?;
            off += n;
        }
        Ok(())
    }

    /// PF-6 (PF-4's CR 2): copies the page-cache frame parts `(frame, off, n)` back to back to user memory from
    /// `dst`, straight from each frame (no buffer in between when this thread owns the space here; else through a
    /// small stack buffer, `frame_via_buffer`), taking `mm.as` once for the whole call and filling
    /// user pages as `copy_to_user` does. Returns the bytes that reached the program: all, or exactly those before
    /// the first user page that cannot be written (Linux's short `copy_page_to_iter`, linux-7.3.1/lib/iov_iter.c:361:
    /// the read ends there). A part that leaves its frame ends the copy too. Never call it under a page-cache
    /// lock (`vfs.inode.index`: `mm.as` is outside it, CONTRACTS §4).
    pub fn copy_frames_to_user(&self, dst: u64, parts: &[(&mm_core::PageFrame, usize, usize)]) -> usize {
        let total = parts.iter().try_fold(0usize, |t, p| t.checked_add(p.2));
        let Some(total) = total.filter(|&t| t > 0) else { return 0 };
        let mut g = self.inner.lock();
        let ok = self.ensure_prefix(&mut g, dst, total, Need::Write);
        let root = self.root;
        let owns = tlb::owns_here(root);
        let mut done = 0usize;
        for &(frame, off, n) in parts {
            if done >= ok {
                break;
            }
            let n = n.min(ok - done);
            let Some(at) = dst.checked_add(done as u64) else { break };
            // Straight from the frame when this thread owns the space here (the fast path); the rest (not owned,
            // the fast path closed) through a small kernel buffer, under the `mm.as` held here, which the walk
            // needs (a walker is no TLB holder).
            let mut got = if owns { frame.copy_to_user(root, off, n, at) } else { 0 };
            if got < n {
                got += Self::frame_via_buffer(root, owns, frame, off + got, n - got, at + got as u64);
            }
            done += got;
            if got < n {
                break;
            }
        }
        drop(g);
        done
    }

    /// `copy_frames_to_user`'s other way, under `mm.as`: `n` bytes of `frame` from `off` to `at` through a stack
    /// buffer and `copy_to_user` (fast path or table walk; for a thread that does not own `root`, the walk with
    /// interrupts off, `tlb::without_lazy`). A chunk never crosses a user page, so a failed chunk is a page that
    /// cannot be written: the bytes before it count.
    fn frame_via_buffer(root: u64, owns: bool, frame: &mm_core::PageFrame, off: usize, n: usize, at: u64) -> usize {
        let mut buf = [0u8; 512];
        let mut k = 0usize;
        while k < n {
            let a = at + k as u64;
            let c = page_chunk(a, n - k).min(buf.len());
            if !frame.read(off + k, &mut buf[..c]) {
                break;
            }
            let s = &buf[..c];
            let r = if owns { hal::usercopy::copy_to_user(root, a, s) } else { tlb::without_lazy(root, || hal::usercopy::copy_to_user(root, a, s)) };
            if r.is_err() {
                break;
            }
            k += c;
        }
        k
    }

    /// PF-6 (PF-5's CR 2): `copy_to_user` that takes no lock and never handles a fault (Linux
    /// `copy_to_user_nofault`): for lockless readers inside a grace section, and as the first try of a copy whose
    /// user pages are usually present. Only a thread that owns this space here (CR3 holds it, not lazily) copies;
    /// otherwise, and at the first user page not present and writable, it ends: the bytes before count, the
    /// caller's locked path (`copy_to_user`, which fills pages) does the rest.
    pub fn copy_to_user_nofault(&self, dst: u64, src: &[u8]) -> usize {
        if !tlb::owns_here(self.root) {
            return 0;
        }
        hal::usercopy::copy_to_user_nofault(self.root, dst, src)
    }

    /// `copy_to_user_nofault` straight from a page-cache frame (`n` bytes from `off`).
    pub fn copy_frame_to_user_nofault(&self, dst: u64, frame: &mm_core::PageFrame, off: usize, n: usize) -> usize {
        if !tlb::owns_here(self.root) {
            return 0;
        }
        frame.copy_to_user_nofault(self.root, off, n, dst)
    }

    /// `ensure` page by page: the bytes from `addr` (at most `len`) whose user pages are ready for `need`, up to
    /// the first page that is not.
    fn ensure_prefix(&self, g: &mut Inner, addr: u64, len: usize, need: Need) -> usize {
        let mut done = 0usize;
        while done < len {
            let Some(a) = addr.checked_add(done as u64) else { break };
            let k = page_chunk(a, len - done);
            if self.ensure(g, a, k, need).is_err() {
                break;
            }
            done += k;
        }
        done
    }

    /// Reads a NUL-terminated string of at most `max` bytes (without the NUL); pages after the NUL stay
    /// untouched.
    pub fn read_cstr(&self, src: u64, max: usize) -> Result<Vec<u8>, MmError> {
        let mut out: Vec<u8> = Vec::new();
        let mut a = src;
        while out.len() < max {
            let n = ((PAGE - (a & (PAGE - 1))) as usize).min(max - out.len());
            let at = out.len();
            out.try_reserve(n).map_err(|_| MmError::NoMemory)?;
            out.resize(at + n, 0);
            self.copy_from_user(&mut out[at..], a)?;
            if let Some(i) = out[at..].iter().position(|&b| b == 0) {
                out.truncate(at + i);
                return Ok(out);
            }
            a += n as u64;
        }
        Err(MmError::Fault)
    }

    pub fn read_u64(&self, src: u64) -> Result<u64, MmError> {
        let mut b = [0u8; 8];
        self.copy_from_user(&mut b, src)?;
        Ok(u64::from_le_bytes(b))
    }

    pub fn write_u64(&self, dst: u64, v: u64) -> Result<(), MmError> {
        self.copy_to_user(dst, &v.to_le_bytes())
    }

    /// Writes into user memory ignoring write protection (the loader fills read-only text pages). Always walks
    /// the tables (`copy_to_user_force`), so a lazily held root's stale entries cannot matter here.
    pub fn write_loader(&self, dst: u64, src: &[u8]) -> Result<(), MmError> {
        let _g = self.locked_for(dst, src.len(), Need::Load)?;
        hal::usercopy::copy_to_user_force(self.root, dst, src).map_err(|_| MmError::Fault)
    }
}
