//! The mapping calls of an address space (MM-5a, MM-5b; split out of `mod.rs`): `mmap`, `munmap`, `mprotect`,
//! `brk` and the kernel's own `map_fixed`/`map_anywhere`. The `_by` forms are the syscalls: they take the caller's
//! RLIMIT_AS and RLIMIT_DATA (`limits::Caller`, Linux `may_expand_vm`); the plain forms map for the kernel (exec,
//! the vDSO), which has no limits.

use super::{linux_prot, page_flags, read_only, keep_read_only, to_mm, AsCore, Fill, Inner, CACHE_BITS, UNCONFIRMED};
use crate::commit;
use crate::limits::Caller;
use crate::linux::{BrkPlan, Errno, MmapPlan, Space, MAP_ANONYMOUS, MAP_PRIVATE};
use crate::vma::{FileRef, Prot, VmaKind};
use crate::{MmError, PAGE};
use super::rmap;
use alloc::vec::Vec;
use hal::paging::{self, tlb, PageFlags};
use vfs::mmap::Mapped;

impl AsCore {
    /// The mapping of a planned `mmap` (`who`: the caller's RLIMIT_AS and RLIMIT_DATA).
    pub(crate) fn mmap_locked(&self, g: &mut Inner, plan: &MmapPlan, kind: VmaKind, file: Option<FileRef>, who: &Caller) -> Result<u64, Errno> {
        let end = plan.addr + plan.len;
        g.space.tree.reserve(3).map_err(|_| Errno::NoMem)?;
        // `may_expand_vm` with what MAP_FIXED replaces subtracted (mm/vma.c:2575); the old mapping is still there.
        let replaced: u64 = g.space.tree.overlapping(plan.addr, end).iter().map(|v| (v.end.min(end) - v.start.max(plan.addr)) / PAGE).sum();
        let shared = plan.shared || file.as_ref().is_some_and(|f| f.shared);
        let data = crate::vma::is_data_mapping(plan.prot.write, shared, plan.growsdown || kind == VmaKind::Stack);
        if !who.may_expand(g.space.tree.pages(), g.space.tree.data_pages(), plan.len / PAGE - replaced, data) {
            return Err(Errno::NoMem);
        }
        // linux-7.3.1/mm/vma.c:2575-2588 (`__mmap_setup`): the charge comes while what MAP_FIXED replaces still
        // stands, and only the pages it did not already hold accounted (the old VMAs' VM_ACCOUNT pages pass to the
        // new one). A refusal leaves the old mapping in place, as `vms_abort_munmap_vmas` reattaches it (2490-2500).
        let before = g.space.committed;
        let need = if plan.account { plan.len / PAGE - g.space.accounted(plan.addr, end) } else { 0 };
        g.charge(need)?;
        // From here every way out settles the space's commit against `before` and `need` (`settle`): the system
        // keeps exactly what the space holds.
        if plan.replaces
            && let Err(e) = self.unmap_range(g, plan.addr, end, tlb::Cause::MapFixed)
        {
            g.settle(before, need);
            return Err(e);
        }
        // MM-rmap: the file's reverse-map entry (a refusal changes nothing more than MAP_FIXED did).
        let key = file.as_ref().and_then(rmap::key_of);
        if let Some(k) = key
            && !rmap::add(k, &self.me)
        {
            g.settle(before, need);
            return Err(Errno::NoMem);
        }
        let p = MmapPlan { replaces: false, ..*plan };
        if let Err(e) = g.space.commit_mmap_with(&p, kind, file) {
            if let Some(k) = key {
                self.rmap_forget_key(g, k);
            }
            g.settle(before, need);
            return Err(e);
        }
        g.settle(before, need);
        // A failed MAP_POPULATE alone is ignored, as on Linux; an eager space must not keep empty pages.
        if (g.fill == Fill::Eager || plan.populate)
            && let Err(e) = self.populate(g, plan.addr, end, true)
            && g.fill == Fill::Eager
        {
            let undone = self.remove_range(g, plan.addr, end, tlb::Cause::Munmap);
            klog::event!(Warn, "mm", "as.populate_failed", addr = klog::Hex(plan.addr), len = plan.len, reason = e.text(), replaced = plan.replaces,
                undone = alloc::format!("{undone:?}");
                "mmap refused with ENOMEM; with replaced=true the old mapping there is gone too (as on Linux)");
            return Err(Errno::NoMem);
        }
        Ok(plan.addr)
    }

    /// `mmap` of anonymous memory with Linux's semantics (MAP_SHARED: `shm.rs`; file mappings: `sys_mmap_file`),
    /// for a program with the limits `who`.
    pub fn sys_mmap_by(&self, who: &Caller, addr: u64, len: u64, prot: u64, flags: u64, off: u64) -> Result<u64, Errno> {
        if flags & MAP_ANONYMOUS != 0 && flags & crate::linux::MAP_TYPE == crate::linux::MAP_SHARED {
            return self.mmap_shared_anon(addr, len, prot, flags, off, who);
        }
        let mut g = self.inner.lock();
        let plan = g.space.plan_mmap(addr, len, prot, flags, off)?;
        self.mmap_locked(&mut g, &plan, VmaKind::Anonymous, None, who)
    }

    /// `sys_mmap_by` for the kernel's own mappings (no limits).
    pub fn sys_mmap(&self, addr: u64, len: u64, prot: u64, flags: u64, off: u64) -> Result<u64, Errno> {
        self.sys_mmap_by(&Caller::KERNEL, addr, len, prot, flags, off)
    }

    /// FS-5: `mmap` of a file. The syscall layer checked the offset alignment, the fd (EBADF) and MAP_HUGETLB
    /// (EINVAL) first, as Linux's `ksys_mmap_pgoff`; here come the address checks (`do_mmap` up to EEXIST),
    /// then `check(len)` with the file's own checks (`vfs::mmap::check`), then the mapping. Errors are errnos.
    /// A private writable file mapping is charged like anonymous memory (its pages become private copies).
    pub fn sys_mmap_file_by(&self, who: &Caller, addr: u64, len: u64, prot: u64, flags: u64, off: u64, check: &mut dyn FnMut(u64) -> Result<Mapped, i64>) -> Result<u64, i64> {
        let mut g = self.inner.lock();
        let mut plan = g.space.plan_mmap_file(addr, len, prot, flags, off).map_err(|e| e.code())?;
        let m = check(plan.len)?;
        plan.account = crate::linux::accountable(m.backing.may_share(), plan.noreserve, plan.prot);
        let file = FileRef::file(m.backing, off >> 12, m.shared, m.may_write).exec(m.may_exec);
        self.mmap_locked(&mut g, &plan, VmaKind::File, Some(file), who).map_err(|e| e.code())
    }

    /// `sys_mmap_file_by` for the kernel's own mappings (exec's image: no limits).
    pub fn sys_mmap_file(&self, addr: u64, len: u64, prot: u64, flags: u64, off: u64, check: &mut dyn FnMut(u64) -> Result<Mapped, i64>) -> Result<u64, i64> {
        self.sys_mmap_file_by(&Caller::KERNEL, addr, len, prot, flags, off, check)
    }

    pub fn sys_munmap(&self, addr: u64, len: u64) -> Result<(), Errno> {
        let mut g = self.inner.lock();
        let (start, end) = g.space.plan_munmap(addr, len)?;
        self.remove_range(&mut g, start, end, tlb::Cause::Munmap)
    }

    /// `sys_mprotect_by` for the kernel's own mappings (no limits).
    pub fn sys_mprotect(&self, addr: u64, len: u64, prot: u64) -> Result<(), Errno> {
        self.sys_mprotect_by(&Caller::KERNEL, addr, len, prot)
    }

    pub fn sys_mprotect_by(&self, who: &Caller, addr: u64, len: u64, prot: u64) -> Result<(), Errno> {
        let mut g = self.inner.lock();
        let Some(mut p) = g.space.plan_mprotect(addr, len, prot)? else { return Ok(()) };
        if p.applied_end <= p.start {
            return p.error.map_or(Ok(()), Err);
        }
        g.space.tree.reserve(2).map_err(|_| Errno::NoMem)?;
        // RLIMIT_DATA and the commit, VMA by VMA in address order (mm/mprotect.c:808-816): a refusal stops there
        // with ENOMEM after the VMAs before it changed, as Linux's loop does. A VMA that becomes data is refused
        // only when RLIMIT_DATA is what says no (the old flags would have passed).
        let mut charged = 0;
        // VmData as each VMA before this one left it (Linux counts every changed VMA before the next).
        let (total, mut data) = (g.space.tree.pages(), g.space.tree.data_pages());
        for v in g.space.tree.overlapping(p.start, p.applied_end) {
            let pages = (v.end.min(p.applied_end) - v.start.max(p.start)) / PAGE;
            let (was, becomes) = (v.is_data(), v.data_with(p.prot));
            let refused = p.prot.write && !who.may_expand(total, data, pages, becomes) && who.may_expand(total, data, pages, was);
            if refused || (Space::protect_charges(v, p.prot) && g.charge(pages).is_err()) {
                p.applied_end = v.start.max(p.start);
                p.error = Some(Errno::NoMem);
                break;
            }
            if Space::protect_charges(v, p.prot) {
                charged += pages;
            }
            data = match (was, becomes) {
                (false, true) => data + pages,
                (true, false) => data.saturating_sub(pages),
                _ => data,
            };
        }
        if p.applied_end > p.start {
            if g.fill == Fill::Eager && p.prot.accessible() && self.populate(&mut g, p.start, p.applied_end, false).is_err() {
                commit::uncharge(charged);
                return Err(Errno::NoMem);
            }
            let before = g.space.committed;
            if let Err(e) = g.space.commit_mprotect(&p) {
                commit::uncharge(charged);
                return Err(e);
            }
            g.settle(before, charged);
            // MM-13: a 2 MiB leaf the range cuts becomes 4 KiB entries first (Linux change_pmd_range, mprotect.c:393).
            self.split_edges(&mut g, p.start, p.applied_end, tlb::Cause::Mprotect);
            let (fl, ro, tree) = (page_flags(p.prot), read_only(p.prot), &g.space.tree);
            let mut leaf = |u: hal::paging::Unmapped| {
                let keep = p.prot.write && !u.flags.contains(PageFlags::WRITABLE) && tree.find(u.virt).is_some_and(|v| keep_read_only(v, u.phys, u.size));
                // The accessed and dirty bits stay (smaps' Referenced and Dirty, as Linux's mprotect keeps them).
                Some(PageFlags((if keep { ro } else { fl }).0 | (u.flags.0 & (CACHE_BITS | PageFlags::ACCESSED | PageFlags::DIRTY))))
            };
            let r = paging::protect_user(self.root, p.start, p.applied_end - p.start, tlb::Cause::Mprotect, &mut leaf);
            if let Ok((n, o)) = &r {
                self.ctr.shot((*n > 0) as u64, o.ipis as u64);
            }
            match r {
                Err(e) => klog::event!(Error, "mm", "as.protect_failed", start = klog::Hex(p.start), error = alloc::format!("{e:?}")),
                Ok((_, o)) if !o.confirmed() => {
                    UNCONFIRMED.inc();
                    klog::event!(Warn, "mm", "as.shootdown_unconfirmed", root = klog::Hex(self.root), start = klog::Hex(p.start),
                        end = klog::Hex(p.applied_end), cpus = o.unanswered, resends = o.resends, not_ready = o.not_ready;
                        "a CPU did not answer the TLB shootdown of an mprotect: its pending IPI flushes before it runs user code again");
                }
                Ok(_) => {}
            }
        }
        p.error.map_or(Ok(()), Err)
    }

    /// `brk(new)`: the new break, or the old one when it cannot move (Linux semantics; growth is charged to the
    /// commit like `do_brk_flags`, a refusal keeps the old break). `data_seg`: the ELF data segment's size
    /// (end_data - start_data), which RLIMIT_DATA counts with the heap (`check_data_rlimit`, mm/mmap.c:151).
    pub fn sys_brk_by(&self, who: &Caller, new: u64, data_seg: u64) -> u64 {
        let mut g = self.inner.lock();
        let old = g.space.brk;
        let plan = g.space.plan_brk(new);
        if matches!(plan, BrkPlan::Move { .. }) && !who.brk_fits(new, g.space.brk_start, data_seg) {
            return old;
        }
        let need = match plan {
            BrkPlan::Move { map: Some((s, e)), .. } => (e - s) / PAGE,
            _ => 0,
        };
        // `do_brk_flags`: may_expand_vm for a data mapping, then the commit (mm/vma.c:3028).
        if !who.may_expand(g.space.tree.pages(), g.space.tree.data_pages(), need, true) {
            return old;
        }
        // A shrink takes its guards (`remove` cannot fail with the room taken first).
        if g.guards.reserve_cut().is_err() || g.charge(need).is_err() {
            return old;
        }
        let before = g.space.committed;
        let Ok(b) = g.space.commit_brk(&plan) else {
            commit::uncharge(need);
            return old;
        };
        g.settle(before, need);
        if let BrkPlan::Move { unmap, map, .. } = plan {
            if let Some((s, e)) = unmap {
                let free = g.space.tree.gap_around(s, e);
                self.unmap_pages(&mut g, s, e, &Vec::new(), tlb::Cause::Munmap, free);
                g.guards.remove(s, e);
            }
            if let Some((s, e)) = map
                && (g.fill == Fill::Eager || (g.space.def_lock.0 && !g.space.def_lock.1))
                && self.populate(&mut g, s, e, true).is_err()
            {
                let undone = self.remove_range(&mut g, s, e, tlb::Cause::Munmap);
                g.space.brk = old;
                klog::event!(Warn, "mm", "as.brk_populate_failed", from = klog::Hex(s), to = klog::Hex(e), undone = alloc::format!("{undone:?}"));
                return old;
            }
        }
        b
    }

    /// Maps anonymous zeroed memory at exactly [start, start+len) (both page-aligned, nothing mapped there);
    /// writable memory is charged to the commit.
    pub fn map_fixed(&self, start: u64, len: u64, prot: Prot, kind: VmaKind) -> Result<(), MmError> {
        if !start.is_multiple_of(PAGE) || len == 0 || !len.is_multiple_of(PAGE) || start < PAGE {
            return Err(MmError::Invalid);
        }
        let end = start.checked_add(len).filter(|&e| e <= hal::USER_TOP).ok_or(MmError::Invalid)?;
        let mut g = self.inner.lock();
        if !g.space.tree.is_free(start, end) {
            return Err(MmError::Exists);
        }
        let plan = MmapPlan { addr: start, len, prot, replaces: false, populate: false, shared: false, account: prot.write, noreserve: false, nohugepage: false, growsdown: false };
        self.mmap_locked(&mut g, &plan, kind, None, &Caller::KERNEL).map(|_| ()).map_err(to_mm)
    }

    /// `mmap(0, len, prot, MAP_PRIVATE|MAP_ANONYMOUS)`: returns the chosen address.
    pub fn map_anywhere(&self, len: u64, prot: Prot) -> Result<u64, MmError> {
        self.sys_mmap(0, len, linux_prot(prot), MAP_PRIVATE | MAP_ANONYMOUS, 0).map_err(to_mm)
    }

    pub fn unmap(&self, start: u64, len: u64) -> Result<(), MmError> {
        self.sys_munmap(start, len).map_err(to_mm)
    }

    pub fn protect(&self, start: u64, len: u64, prot: Prot) -> Result<(), MmError> {
        self.sys_mprotect(start, len, linux_prot(prot)).map_err(to_mm)
    }

    /// Sets where top-down placement starts (Linux's `mm->mmap_base`, `arch_pick_mmap_layout`): an exec, before
    /// its first mapping.
    pub fn set_mmap_top(&self, top: u64) {
        self.inner.lock().space.mmap_top = top;
    }

    /// Sets where the heap starts (after the ELF image).
    pub fn init_brk(&self, start: u64) {
        self.inner.lock().space.init_brk(start);
    }

    /// `brk(new)`: returns the current break (Linux semantics: on failure the old value).
    pub fn brk(&self, new: u64) -> u64 {
        self.sys_brk_by(&Caller::KERNEL, new, 0)
    }
}
