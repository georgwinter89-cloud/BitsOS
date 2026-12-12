//! Linux's page-table update for GFX 12, line by line: `amdgpu_vm_update_range` (amdgpu_vm.c:1130-1262),
//! `amdgpu_vm_ptes_update` and what it calls (amdgpu_vm_pt.c:496-940), `amdgpu_vm_update_pdes` (amdgpu_vm.c:995-1047)
//! and the CPU's writer `amdgpu_vm_cpu_update` (amdgpu_vm_cpu.c:60-102). Where BitsOS differs it says so.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::tree::{self, Cursor, Node, ancestor, descendant, entry, next, parent_shift, shift};
use super::{Note, PTB, Pages, Tables12, Vm12, VmError12};
use crate::pte12;

/// One update's state (`struct amdgpu_vm_update_params`).
pub(super) struct Params<'a> {
    pub t: &'a mut dyn Tables12,
    pub unlocked: bool,
    pub needs_flush: bool,
    /// BitsOS's own maps: no fragment and no leaf above the page table wider than the VA and the address agree on
    /// (`Vm12::map`'s rule). Off for Linux's update as it is (`update_range`).
    pub aligned: bool,
    /// `tlb_flush_waitlist`: the slots whose tables go at the end.
    pub doomed: Vec<(usize, u64)>,
}

/// `amdgpu_vm_pte_fragment` (amdgpu_vm_pt.c:725-760) with `max_frag` 31. `ffs` takes an `int`: Linux's start page
/// is cut to its low 32 bits there, and `ffs(0) - 1` wraps to the largest unsigned value.
pub(super) fn fragment(scattered: bool, start: u64, end: u64) -> (u32, u64) {
    const MAX_FRAG: u32 = 31;
    if scattered {
        return (0, end);
    }
    let low = start as u32;
    let a = if low == 0 { u32::MAX } else { low.trailing_zeros() };
    let n = end - start;
    let b = if n == 0 { u32::MAX } else { 63 - n.leading_zeros() };
    let frag = a.min(b);
    if frag >= MAX_FRAG { (MAX_FRAG, end & !((1u64 << MAX_FRAG) - 1)) } else { (frag, start + (1u64 << frag)) }
}

/// `fragment` cut to `limit`: the fragment then starts at `start`, which is aligned to it, as the one it replaces.
fn fragment_within(scattered: bool, start: u64, end: u64, limit: u32) -> (u32, u64) {
    let (frag, frag_end) = fragment(scattered, start, end);
    if frag > limit { (limit, start + (1u64 << limit)) } else { (frag, frag_end) }
}

impl Vm12 {
    /// `vm->update_funcs->update` of the CPU (amdgpu_vm_cpu_update): `count` entries from `index` of `table`, each
    /// `amdgpu_gmc_set_pte_pde(addr, flags)`, `addr` growing by `incr`. Linux's `incr` is 32 bits here.
    /// `pages` is `pages_addr`: scattered system pages, indexed by the byte offset `addr`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn update(p: &mut Params, pages: Option<&[u64]>, table: u64, index: usize, addr: u64, count: u32, incr: u32, flags: u64) -> Result<(), VmError12> {
        p.t.note(Note::Set { table, index, addr, incr, flags, count });
        let mut a = addr;
        for i in 0..count as usize {
            let value = match pages {
                // amdgpu_vm_map_gart (amdgpu_vm.c:956-979): the page's DMA address, with 4 KiB CPU pages.
                Some(pages) => *pages.get((a >> 12) as usize).ok_or(VmError12::Broken)? & !0xFFF,
                None => a,
            };
            if index + i >= super::ENTRIES {
                return Err(VmError12::Broken);
            }
            p.t.write(table, index + i, pte12::entry(value, flags));
            a = a.wrapping_add(u64::from(incr));
        }
        Ok(())
    }

    /// `amdgpu_vm_pt_alloc` (amdgpu_vm_pt.c:496-533) with `amdgpu_vm_pt_clear` (:361-430): a new table, filled, in
    /// its slot; its link waits for `update_pdes` (`amdgpu_vm_bo_needs_update` puts it at the list's head).
    fn pt_alloc(&mut self, p: &mut Params, c: &Cursor) -> Result<(), VmError12> {
        if entry(&self.root, c).is_some() {
            return Ok(());
        }
        let table = p.t.alloc().ok_or(VmError12::NoMemory)?;
        if table % crate::GPU_PAGE != 0 || pte12::pde(table, self.base_offset).is_err() {
            p.t.free(table);
            return Err(VmError12::BadTable(table));
        }
        let slot = tree::parent_mut(&mut self.root, c).and_then(|n| n.slot_mut(c.path[c.level - 1])).ok_or(VmError12::Broken)?;
        *slot = Some(Box::new(Node::new(table, c.level)));
        Self::update(p, None, table, 0, 0, super::ENTRIES as u32, 0, pte12::clear_value(c.level == PTB))?;
        self.needs_update.push(tree::key(c));
        Ok(())
    }

    /// `amdgpu_vm_pt_add_list` (amdgpu_vm_pt.c:585-600): the table in the cursor's slot and everything below it are
    /// freed at the end of this update; a table that never got its link is no longer waiting for one.
    fn add_list(&mut self, p: &mut Params, c: &Cursor) {
        let k = tree::key(c);
        self.needs_update.retain(|n| !tree::within(k, *n));
        if let Some(n) = tree::parent_mut(&mut self.root, c).and_then(|n| n.slot_mut(c.path[c.level - 1])).and_then(|s| s.as_deref_mut()) {
            n.doomed = true;
        }
        p.doomed.push(k);
    }

    /// `amdgpu_vm_pt_free_list` (amdgpu_vm_pt.c:557-580): the slots of the list emptied. Their tables wait for the
    /// TLB flush of this update's sequence number before they go back (`reclaim`).
    pub(super) fn free_list(&mut self, p: &mut Params, seq: u64) {
        for k in core::mem::take(&mut p.doomed) {
            let Some(c) = tree::find(&self.root, k) else { continue };
            let Some(slot) = tree::parent_mut(&mut self.root, &c).and_then(|n| n.slot_mut(c.path[c.level - 1])) else { continue };
            if slot.as_ref().is_some_and(|n| n.doomed)
                && let Some(n) = slot.take()
            {
                let mut tables = Vec::new();
                (*n).tables(&mut tables);
                self.pending.extend(tables.into_iter().map(|t| (seq, t)));
            }
        }
    }

    /// `amdgpu_vm_pte_update_flags` (amdgpu_vm_pt.c:675-715).
    #[allow(clippy::too_many_arguments)]
    fn pte_update_flags(p: &mut Params, pages: Option<&[u64]>, table: u64, level: usize, pe: u64, addr: u64, count: u32, incr: u64, flags: u64) -> Result<(), VmError12> {
        let f = pte12::level_flags(level == PTB, flags);
        if level != PTB && addr & pte12::PDE_BAD_BITS != 0 {
            // gmc_v12_0_get_vm_pde's BUG_ON.
            return Err(VmError12::Broken);
        }
        Self::update(p, pages, table, (pe / 8) as usize, addr, count, incr as u32, f)
    }

    /// `amdgpu_vm_ptes_update` (amdgpu_vm_pt.c:788-940).
    pub(super) fn ptes_update(&mut self, p: &mut Params, pages: Option<&[u64]>, start: u64, end: u64, mut dst: u64, flags: u64) -> Result<(), VmError12> {
        let mut frag_start = start;
        // The pages of one call follow its address at a fixed distance, so one limit holds for the whole call.
        let limit = if p.aligned && flags & pte12::VALID != 0 && pages.is_none() { (start ^ (dst >> 12)).trailing_zeros() } else { u32::MAX };
        let (mut frag, mut frag_end) = fragment_within(pages.is_some(), frag_start, end, limit);
        let mut c = Cursor::start(start);
        while c.pfn < end {
            if !p.unlocked {
                self.pt_alloc(p, &c)?;
            }
            let mut sh = shift(c.level);
            let psh = parent_shift(c.level);
            // Linux's two branches: an unlocked update only writes the leaves; a fragment below this level's shift
            // goes down one level.
            if p.unlocked || frag < sh {
                if descendant(&self.root, &mut c) {
                    continue;
                }
            } else if frag >= psh {
                if !ancestor(&mut c) {
                    return Err(VmError12::Broken);
                }
                continue;
            }
            if entry(&self.root, &c).is_none() {
                if flags & pte12::VALID != 0 {
                    return Err(VmError12::Broken);
                }
                if !ancestor(&mut c) {
                    return Err(VmError12::Broken);
                }
                sh = psh;
                frag_end = frag_end.max((frag_start + 1).next_multiple_of(1u64 << sh));
            }
            let table = entry(&self.root, &c).map(|n| n.table).ok_or(VmError12::Broken)?;
            let incr = crate::GPU_PAGE << sh;
            let mask = tree::mask(c.level);
            let mut pe_start = ((c.pfn >> sh) & mask) * 8;
            let mut entry_end = if c.level < PTB && p.unlocked { 1u64 << sh } else { (mask + 1) << sh };
            entry_end += c.pfn & !(entry_end - 1);
            entry_end = entry_end.min(end);
            loop {
                let upd_end = entry_end.min(frag_end);
                let nptes = (((upd_end - frag_start) >> sh) as u32).max(1);
                let upd_flags = flags | ((u64::from(frag) & 0x1F) << pte12::FRAG_SHIFT);
                let first = match pages {
                    Some(pages) => pages.get((dst >> 12) as usize).copied().unwrap_or(0) & !0xFFF,
                    None => dst,
                };
                p.t.note(Note::Ptes { start: frag_start, end: upd_end, nptes: nptes.min(32), dst: first, incr, flags: upd_flags });
                Self::pte_update_flags(p, pages, table, c.level, pe_start, dst, nptes, incr, upd_flags)?;
                pe_start += u64::from(nptes) * 8;
                dst = dst.wrapping_add(u64::from(nptes) * incr);
                frag_start = upd_end;
                if frag_start >= frag_end {
                    (frag, frag_end) = fragment_within(pages.is_some(), frag_start, end, limit);
                    if frag < sh {
                        break;
                    }
                }
                if frag_start >= entry_end {
                    break;
                }
            }
            if descendant(&self.root, &mut c) {
                while c.pfn < frag_start {
                    if entry(&self.root, &c).is_some() {
                        p.needs_flush = true;
                        self.add_list(p, &c);
                    }
                    next(&self.root, &mut c);
                }
            } else if frag >= sh {
                next(&self.root, &mut c);
            }
        }
        Ok(())
    }

    /// `amdgpu_vm_update_range`'s walk over the memory (amdgpu_vm.c:1178-1222): VRAM in its runs, system pages in
    /// runs of contiguous pages (written as one block, so fragments and huge leaves apply) or of scattered ones.
    pub(super) fn walk_range(&mut self, p: &mut Params, start: u64, last: u64, flags: u64, pages: &Pages) -> Result<(), VmError12> {
        let total = last - start + 1;
        let mut s = start;
        match pages {
            Pages::None => self.ptes_update(p, None, s, s + total, 0, flags)?,
            Pages::Vram(runs) => {
                let mut left = total;
                for &(offset, n) in runs.iter() {
                    if left == 0 {
                        break;
                    }
                    let n = n.min(left);
                    let addr = if flags & (pte12::VALID | pte12::PRT) != 0 { self.base_offset + offset } else { 0 };
                    self.ptes_update(p, None, s, s + n, addr, flags)?;
                    s += n;
                    left -= n;
                }
                if left != 0 {
                    return Err(VmError12::PageCount { expected: total, got: total - left });
                }
            }
            Pages::System(all) => {
                if all.len() as u64 != total {
                    return Err(VmError12::PageCount { expected: total, got: all.len() as u64 });
                }
                let mut cur = 0usize;
                while cur < all.len() {
                    let mut num = all.len() - cur;
                    let mut contiguous = true;
                    if num > 1 {
                        contiguous = all[cur + 1] == all[cur] + crate::GPU_PAGE;
                        let mut count = 2;
                        while count < num {
                            let idx = cur + count;
                            if contiguous != (all[idx] == all[idx - 1] + crate::GPU_PAGE) {
                                break;
                            }
                            count += 1;
                        }
                        if !contiguous {
                            count -= 1;
                        }
                        num = count;
                    }
                    let (addr, scattered) = if contiguous { (all[cur], None) } else { ((cur as u64) << 12, Some(&all[..])) };
                    self.ptes_update(p, scattered, s, s + num as u64, addr, flags)?;
                    cur += num;
                    s += num as u64;
                }
            }
        }
        Ok(())
    }

    /// `amdgpu_vm_update_pdes` (amdgpu_vm.c:995-1047) with `amdgpu_vm_pde_update` (amdgpu_vm_pt.c:626-646): every
    /// new table's link, the newest first.
    pub(super) fn link_all(&mut self, p: &mut Params) -> Result<usize, VmError12> {
        let list = core::mem::take(&mut self.needs_update);
        let n = list.len();
        for k in list.into_iter().rev() {
            let c = tree::find(&self.root, k).ok_or(VmError12::Broken)?;
            let child = entry(&self.root, &c).map(|n| n.table).ok_or(VmError12::Broken)?;
            let parent = tree::parent_mut(&mut self.root, &c).map(|n| n.table).ok_or(VmError12::Broken)?;
            let (addr, flags) = pte12::pde(child, self.base_offset).map_err(|e| VmError12::BadTable(e.0))?;
            Self::update(p, None, parent, c.path[c.level - 1], addr, 1, 0, flags)?;
        }
        Ok(n)
    }
}
