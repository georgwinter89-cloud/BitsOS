//! The child's address space for fork (MM-5b, AB-4 calls `fork`; Linux `dup_mmap` + `copy_page_range`).
//!
//! The child gets every VMA except MADV_DONTFORK ones (MADV_WIPEONFORK ones empty) and, for the private ones,
//! the parent's present frames shared copy-on-write: one shootdown makes the parent's writable program frames
//! read-only, then each frame's share count goes up and the child maps it read-only too; the first write in
//! either space copies it (or takes it back once that space is the last holder, `fault.rs`). Page-cache frames
//! of file mappings and device pages are not copied: the child faults them in from the file or the device
//! (Linux skips such VMAs too, `vma_needs_copy`). An `Fill::Eager` space (no fault path) gets copies instead.
//!
//! Commit: the child is charged every accounted VMA it gets (Linux charges `vma_pages` per VM_ACCOUNT VMA in
//! `dup_mmap`), all before anything is copied: ENOMEM refuses the fork and the parent is unchanged.
//!
//! Huge pages (MM-13, Linux `copy_huge_pmd`, linux-7.3.1/mm/huge_memory.c:1950): a 2 MiB leaf stays a 2 MiB leaf in
//! both spaces, read-only; its frames are split into 512 order-0 frames first (still mapped by the parent's 2 MiB
//! entry), each shared with its own count, so either side can later split its entry and copy single pages, or
//! take the 2 MiB back writable once it holds all 512 alone (`huge.rs`). The child takes a page table for its
//! later split (Linux allocates the child's deposit too); PR_SET_THP_DISABLE goes to the child.

use super::huge::{own_huge, HUGE_PAGES};
use super::{AddressSpace, AsCore, Class, Counters, Fill, Inner};
use crate::vma::Vma;
use crate::{commit, share, MmError, PAGE};
use alloc::vec::Vec;
use hal::paging::{self, PageFlags, PageSize, Unmapped};

klog::counter!(FORKS, "mm.as.forks");
klog::counter!(FORK_SHARED, "mm.as.fork_shared_pages");
klog::counter!(FORK_COPIED, "mm.as.fork_copied_pages");

/// Does the child get the parent's frames of `v` (shared copy-on-write, or copied)?
fn copies_pages(v: &Vma) -> bool {
    !v.flags.dontfork && !v.flags.wipeonfork && v.private()
}

impl AsCore {
    /// A copy of this address space for a fork's child (see the module docs). Fails with `NoMemory` when the
    /// commit, a page table or a copy does not fit; the parent is then unchanged except that some of its
    /// writable pages became read-only (their next write simply takes them back).
    pub fn fork(&self) -> Result<AddressSpace, MmError> {
        let g = self.inner.lock();
        let kept: Vec<&Vma> = {
            let mut v = Vec::new();
            v.try_reserve(g.space.tree.len()).map_err(|_| MmError::NoMemory)?;
            v.extend(g.space.tree.iter().filter(|x| !x.flags.dontfork));
            v
        };
        // L7-VFS: guards are copied with the page tables (VM_MAYBE_GUARD is in VM_COPY_ON_FORK), except in WIPEONFORK
        // VMAs, whose tables the child does not get.
        let guards = g.guards.for_child(kept.iter().filter(|v| !v.flags.wipeonfork).map(|v| (v.start, v.end))).map_err(|_| MmError::NoMemory)?;
        // `dup_mmap` charges every VM_ACCOUNT VMA on its own (kernel/fork.c `security_vm_enough_memory_mm(oldmm,
        // len)`): in mode 0 each one alone is held against RAM, never their sum.
        let mut charge = 0;
        for v in kept.iter().filter(|v| v.flags.account) {
            if g.charge(v.pages()).is_err() {
                commit::uncharge(charge);
                klog::event!(Info, "mm", "as.fork_refused", pages = v.pages(), charged = charge;
                    "fork refused: a private writable mapping of the child does not fit the overcommit policy");
                return Err(MmError::NoMemory);
            }
            charge += v.pages();
        }
        let root = match paging::new_user_root(crate::kernel_root(), &mut super::alloc_root_block) {
            Some(r) => r,
            None => {
                commit::uncharge(charge);
                return Err(MmError::NoMemory);
            }
        };
        let mut c = Inner::new(g.fill);
        c.guards = guards;
        c.space.brk_start = g.space.brk_start;
        c.space.brk = g.space.brk;
        c.space.mmap_top = g.space.mmap_top;
        c.space.committed = charge;
        let mut built = c.space.tree.reserve(kept.len()).is_ok();
        for v in &kept {
            if built {
                // `dup_mmap`: mlock is not inherited.
                let mut v = (*v).clone();
                (v.flags.locked, v.flags.lock_onfault) = (false, false);
                built = c.space.tree.insert(v).is_ok();
            }
        }
        // From here the child cleans up after itself (its drop gives the charge, shared frames and tables back).
        // Its counters hold what was mapped, also after a failure half-way (Linux dup_mm: hiwater_rss = rss and
        // hiwater_vm = total_vm of the child; the tree's peak is its size, built by inserts only).
        let ctr = Counters::default();
        let mut done = built && self.copy_pages(&g, &kept, root, &ctr, &mut c.deposit);
        let child = AddressSpace::from_inner(root, c, ctr);
        child.set_thp_disabled(self.thp_disabled());
        for v in &kept {
            if let Some(d) = v.file.as_ref().and_then(|f| f.device.as_ref()) {
                done &= d.add_space(&child.me);
            }
            // MM-rmap: the child maps the parent's files too (Linux dup_mmap links each VMA into the file's
            // i_mmap). Without taking the child's lock: the parent's `mm.as` is held here.
            if let Some(k) = v.file.as_ref().and_then(super::rmap::key_of) {
                done &= super::rmap::add(k, &child.me);
            }
        }
        if !done {
            klog::event!(Warn, "mm", "as.fork_no_memory", vmas = kept.len(); "fork refused: no memory for the child's tables or copies");
            return Err(MmError::NoMemory);
        }
        FORKS.inc();
        Ok(child)
    }

    /// The child's page tables under `root` for the private VMAs in `kept` (shared copy-on-write, or copied for an
    /// eager space). False: out of memory (or a large user leaf); what was mapped stays for the child's drop.
    fn copy_pages(&self, g: &Inner, kept: &[&Vma], root: u64, ctr: &Counters, deposit: &mut Vec<u64>) -> bool {
        let Some((lo, hi)) = kept.iter().filter(|v| copies_pages(v)).fold(None, |r: Option<(u64, u64)>, v| Some(r.map_or((v.start, v.end), |(a, b)| (a.min(v.start), b.max(v.end))))) else {
            return true;
        };
        let tree = &g.space.tree;
        let cow = g.fill == Fill::OnFault;
        let own = |u: &Unmapped| if u.size == PageSize::Size2M { own_huge(u.phys) } else { mm_core::is_user_frame(u.phys) };
        if cow {
            // The parent's writable program frames become read-only everywhere first (one shootdown for all), so
            // no store lands in a frame after the child shares it. A CPU that does not answer is logged; its
            // pending IPI still flushes before it runs the parent's code again.
            let r = paging::protect_user(self.root, lo, hi - lo, paging::tlb::Cause::Fork, &mut |u| {
                let shareable = u.flags.contains(PageFlags::WRITABLE) && own(&u) && tree.find(u.virt).is_some_and(copies_pages);
                shareable.then_some(PageFlags(u.flags.0 & !PageFlags::WRITABLE))
            });
            match r {
                Err(e) => {
                    klog::event!(Error, "mm", "as.fork_protect_failed", error = alloc::format!("{e:?}"));
                    return false;
                }
                Ok((_, o)) if !o.confirmed() => {
                    super::UNCONFIRMED.inc();
                    klog::event!(Warn, "mm", "as.shootdown_unconfirmed", root = klog::Hex(self.root), start = klog::Hex(lo), end = klog::Hex(hi),
                        cpus = o.unanswered, resends = o.resends, not_ready = o.not_ready;
                        "a CPU did not answer the TLB shootdown of a fork: until it does, the parent's stores there could reach the child");
                }
                Ok(_) => {}
            }
        }
        let (mut ok, mut shared, mut copied) = (true, 0u64, 0u64);
        let fail_after = g.fork_fail_after;
        paging::for_each_leaf(self.root, lo, hi, &mut |u| {
            if !ok || !own(&u) || !tree.find(u.virt).is_some_and(copies_pages) {
                return;
            }
            if u.size == PageSize::Size2M {
                let injected = fail_after.is_some_and(|n| shared + copied + HUGE_PAGES > n);
                ok = cow && !injected && Self::share_huge(&u, root, ctr, deposit);
                if ok {
                    shared += HUGE_PAGES;
                } else if !cow {
                    klog::event!(Error, "mm", "as.fork_large_leaf", virt = klog::Hex(u.virt); "a 2 MiB page in an eager space: MM never makes one there");
                }
                return;
            }
            if u.size != PageSize::Size4K {
                klog::event!(Error, "mm", "as.fork_large_leaf", virt = klog::Hex(u.virt); "a 1 GiB user page: MM never maps one");
                ok = false;
                return;
            }
            let (frame, fl) = if cow && share::share(u.phys) {
                shared += 1;
                (u.phys, PageFlags(u.flags.0 & !PageFlags::WRITABLE))
            } else {
                // Eager space, or no room for the count: the child gets its own copy (writable as the parent's).
                match mm_core::alloc_copy(u.phys, mm_core::Kind::User) {
                    Some(f) => {
                        copied += 1;
                        (f, u.flags)
                    }
                    None => {
                        ok = false;
                        return;
                    }
                }
            };
            let injected = fail_after.is_some_and(|n| shared + copied > n);
            let mut alloc_table = || {
                let t = mm_core::alloc_table_frame();
                ctr.tables_added(t.is_some() as u64);
                t
            };
            if injected || paging::map_user_4k(root, u.virt, frame, fl, &mut alloc_table).is_err() {
                // Not mapped in the child: give the share (or the copy) back right away.
                if frame == u.phys {
                    let _ = share::release(frame);
                } else {
                    super::free_user(frame);
                }
                ok = false;
                return;
            }
            ctr.add(Class::Anon, 1);
        });
        FORK_SHARED.add(shared);
        FORK_COPIED.add(copied);
        klog::event!(Debug, "mm", "as.forked", shared = shared, copied = copied, pages = (hi - lo) / PAGE, ok = ok);
        ok
    }

    /// The parent's 2 MiB leaf `u` for the child under `root`: its frames as 512 shared order-0 frames, the child's
    /// entry read-only with a page table deposited for its split. False: no memory (nothing left changed but the
    /// frames' split, which the parent's own entry does not mind).
    fn share_huge(u: &Unmapped, root: u64, ctr: &Counters, deposit: &mut Vec<u64>) -> bool {
        let head = u.phys;
        if mm_core::split_user_block(head, mm_core::HUGE_ORDER) {
            crate::thp::block_gone();
            crate::thp::SPLIT_PAGE.inc();
        }
        let n = (0..HUGE_PAGES).take_while(|&i| share::share(head + i * PAGE)).count() as u64;
        let undo = |n: u64| (0..n).for_each(|i| {
            let _ = share::release(head + i * PAGE);
        });
        if n < HUGE_PAGES || deposit.try_reserve(1).is_err() {
            undo(n);
            return false;
        }
        let mut alloc_table = || {
            let t = mm_core::alloc_table_frame();
            ctr.tables_added(t.is_some() as u64);
            t
        };
        let Some(t) = alloc_table() else {
            undo(n);
            return false;
        };
        if paging::map_user_2m(root, u.virt, head, PageFlags(u.flags.0 & !PageFlags::WRITABLE), &mut alloc_table).is_err() {
            undo(n);
            ctr.tables_freed(1);
            if let Some(fa) = mm_core::frames() {
                fa.free(t, 0, mm_core::Kind::PageTable);
            }
            return false;
        }
        deposit.push(t);
        ctr.add(Class::Anon, HUGE_PAGES);
        ctr.huge_add(1);
        crate::thp::FORK_SHARED.inc();
        true
    }
}
