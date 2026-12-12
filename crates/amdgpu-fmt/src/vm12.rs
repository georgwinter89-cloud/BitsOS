//! A GFX 12 client VM (the RX 9070 XT): Linux 7.3.1's page-table code for this card, written by the CPU.
//!
//! Geometry (gmc_v12_0.c:835-842, `amdgpu_vm_adjust_size(adev, 256 * 1024, 9, 3, 48)`): a 48-bit VM of
//! 2^36 pages, the root at PDB2, then PDB1, PDB0 and the page table, 512 entries of 8 bytes in every table (one
//! 4 KiB page of VRAM each). Leaves may sit on every level: Linux's fragment rule picks the level
//! (`amdgpu_vm_ptes_update`), so a block of 2^9 pages or more is a PDB0 leaf, 2^18 a PDB1 leaf, 2^27 a root leaf.
//!
//! The update itself (`ptes`) is Linux's, line by line, so what it writes equals what Linux's own update writes for
//! the same request: the trace's `amdgpu_vm_update_ptes` and `amdgpu_vm_set_ptes` events
//! (crates/drivers/amdgpu/tests/vm12_trace.rs holds them against Linux's load trace). Around it this file keeps the
//! mappings as `amdgpu_vm_bo_map`/`_unmap`/`_clear_mappings` do (amdgpu_vm.c:1806-2160) and runs a change in the
//! order of `amdgpu_gem_va_update_vm`: the freed ranges cleared, the new mapping written, then the links of new
//! tables (`amdgpu_vm_update_pdes`).
//!
//! BitsOS's choices (each one a rule, plan/spec/gpu-rdna4.md piece 10):
//! - the CPU writes every entry (Linux's `amdgpu_vm_cpu.c`; Linux's default for GFX is SDMA): the caller flushes
//!   the HDP once after a change and the VMID's TLB before a job uses it (`vm->use_cpu_for_update`, so every job
//!   flushes, amdgpu_ids.c:345 and :371);
//! - a table that an update unlinks goes back to the store only after the TLB flush of the update's sequence number
//!   (`reclaim`), and also when the update stopped with an error (Linux skips `amdgpu_vm_pt_free_list` then);
//! - a map that runs out of tables is taken back whole: Linux's own unlocked clear of the range (the MMU notifier's
//!   form, which allocates nothing) and the mapping is gone, where Linux leaves it half written for a retry.
//!
//! - Linux's fragment rule looks at the VA alone: its load trace writes fragments and PDB0 leaves whose VRAM address
//!   is less aligned than their VA (a 2 MiB leaf at 0x3d9100000, 8-page fragments on unaligned pages). Whether the
//!   hub adds the offset inside such a leaf or masks the leaf's address to its span is in no source, so BitsOS's own
//!   maps (`map` and the pieces a clear keeps) cut a fragment, and with it the level, to the alignment the VA and
//!   the address share: either reading of the hub then finds the same page. `update_range` stays Linux's as it is
//!   (the trace's replay needs it).
//! - a mapping's place and memory agree as Linux's `mem->mem_type` makes them: VRAM runs only in VRAM, system pages
//!   only in GTT or with no place yet (whose entries Linux writes invalid from address 0).

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::errno;
use crate::pte12::{self, BoFlags, Place};

mod ptes;
mod tree;

use tree::Node;

/// Entries per table on every level.
pub const ENTRIES: usize = 512;
/// The levels: PDB2 (the root), PDB1, PDB0, the page table.
pub const LEVELS: usize = 4;
pub const PTB: usize = 3;
/// `vm_manager.max_pfn` (hub41's `MAX_PFN`): pages of the VM.
pub const MAX_PFN: u64 = 1 << 36;
/// AMDGPU_VA_RESERVED_BOTTOM and AMDGPU_VA_RESERVED_TOP (amdgpu_vm.h:160-182): 64 KiB at the bottom; the trap
/// handler's 64 KiB, the seq64 area's 2 MiB and the CSA's 2 MiB at the top are the kernel's.
pub const RESERVED_BOTTOM: u64 = 1 << 16;
pub const RESERVED_TOP: u64 = (1 << 16) + (2 << 20) + (2 << 20);

/// The byte range of the VM's index space a program may map (`amdgpu_gem_va_ioctl`'s checks, amdgpu_gem.c:860-880,
/// after the hole is masked away): Linux 7.3.1's numbers.
pub const fn user_range() -> core::ops::Range<u64> {
    RESERVED_BOTTOM..(MAX_PFN << 12) - RESERVED_TOP
}

/// Table memory and the writes into it: VRAM offsets of 4 KiB tables (MM's heap behind it on the card).
pub trait Tables12 {
    /// A table's VRAM offset, `None` when the VM may have no more.
    fn alloc(&mut self) -> Option<u64>;
    /// A table the GPU can no longer reach.
    fn free(&mut self, table: u64);
    /// One 8-byte entry, one store.
    fn write(&mut self, table: u64, index: usize, value: u64);
    /// Linux's two tracepoints of an update, for the tests that hold them against the trace.
    fn note(&mut self, _n: Note) {}
}

/// What Linux's tracepoints would show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// `trace_amdgpu_vm_update_ptes` (amdgpu_vm_pt.c:892): pages `[start, end)`, the first address, the flags with
    /// the fragment.
    Ptes { start: u64, end: u64, nptes: u32, dst: u64, incr: u64, flags: u64 },
    /// `trace_amdgpu_vm_set_ptes` (amdgpu_vm_cpu.c:83): `count` entries from `index` of `table`.
    Set { table: u64, index: usize, addr: u64, incr: u32, flags: u64, count: u32 },
}

/// The memory of an update.
#[derive(Clone, Copy, Debug)]
pub enum Pages<'a> {
    /// No memory (a clear, a PRT range): Linux's address 0.
    None,
    /// VRAM runs (offset, pages) in order, like the nodes of a TTM resource.
    Vram(&'a [(u64, u64)]),
    /// System pages, one DMA address per 4 KiB page.
    System(&'a [u64]),
}

/// Why a change was refused. Nothing changed when one is returned, except for `Broken`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VmError12 {
    /// Not on a page, a length of 0, past the VM (`amdgpu_vm_verify_parameters`).
    BadRange { va: u64, size: u64 },
    /// A VRAM address or a system page off its page, or past what the card reaches.
    BadAddr(u64),
    PageCount { expected: u64, got: u64 },
    /// The memory does not fit the buffer's place (VRAM runs outside VRAM, system pages in VRAM).
    Place,
    /// The range overlaps the mapping that starts at this page (`amdgpu_vm_bo_map`: -EINVAL).
    Overlap(u64),
    /// No mapping starts here (`amdgpu_vm_bo_unmap`: -ENOENT).
    NotMapped(u64),
    NoMemory,
    /// The store handed out a table a PDE cannot hold.
    BadTable(u64),
    /// An invariant broke in the middle of a write: the VM takes no further change.
    Broken,
}

impl VmError12 {
    pub fn errno(&self) -> i32 {
        match self {
            VmError12::NotMapped(_) => errno::ENOENT,
            VmError12::NoMemory => errno::ENOMEM,
            VmError12::BadTable(_) | VmError12::Broken => errno::EIO,
            _ => errno::EINVAL,
        }
    }
}

/// The memory of a mapping as kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backing {
    Vram(Vec<(u64, u64)>),
    System(Vec<u64>),
    Prt,
}

impl Backing {
    /// The memory an update of a mapping with `flags` writes: none when the entries are invalid (a buffer with no
    /// place yet, TTM_PL_SYSTEM: `amdgpu_vm_update_range` takes address 0 and no page list then).
    fn pages(&self, flags: u64) -> Pages<'_> {
        if flags & (pte12::VALID | pte12::PRT) == 0 {
            return Pages::None;
        }
        match self {
            Backing::Vram(r) => Pages::Vram(r),
            Backing::System(p) => Pages::System(p),
            Backing::Prt => Pages::None,
        }
    }

    /// The part from page `skip` on, `n` pages.
    fn part(&self, skip: u64, n: u64) -> Backing {
        match self {
            Backing::Vram(runs) => {
                let mut out = Vec::new();
                let (mut skip, mut n) = (skip, n);
                for &(off, len) in runs {
                    if n == 0 {
                        break;
                    }
                    if skip >= len {
                        skip -= len;
                        continue;
                    }
                    let take = (len - skip).min(n);
                    out.push((off + (skip << 12), take));
                    n -= take;
                    skip = 0;
                }
                Backing::Vram(out)
            }
            Backing::System(p) => Backing::System(p.get(skip as usize..(skip + n) as usize).unwrap_or_default().to_vec()),
            Backing::Prt => Backing::Prt,
        }
    }
}

/// One mapping (`struct amdgpu_bo_va_mapping`): pages `start..=last` of the index space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping12 {
    pub start: u64,
    pub last: u64,
    /// The VA ioctl's flags.
    pub vm_flags: u32,
    /// The flags `amdgpu_vm_bo_update` writes with (`pte12::mapping_flags` / `prt_flags`).
    pub flags: u64,
    pub backing: Backing,
}

/// What one change did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// The update unlinked something or cleared valid entries: the VM's TLB must be flushed before the freed memory
    /// or tables are used again (`params.needs_flush`).
    pub needs_flush: bool,
    /// Links written for new tables.
    pub links: usize,
}

/// One client VM. A clone is a copy of the CPU's view only (tests try an update on it); the tables stay the store's.
#[derive(Clone)]
pub struct Vm12 {
    root: Node,
    /// `vm_manager.vram_base_offset` (hub41's `Layout12::base_offset`, 0 on this card).
    base_offset: u64,
    maps: BTreeMap<u64, Mapping12>,
    /// Tables that wait for their link (`vm->kernel.needs_update`), oldest first.
    needs_update: Vec<(usize, u64)>,
    /// `vm->tlb_seq`: raised by every change that needs a flush.
    seq: u64,
    pending: Vec<(u64, u64)>,
    broken: bool,
}

fn page_ok(a: u64) -> bool {
    a.is_multiple_of(crate::GPU_PAGE) && a & !pte12::ADDR_MASK == 0
}

impl Vm12 {
    /// `amdgpu_vm_init`'s root (amdgpu_vm.c:2650-2680): a table, cleared as Linux clears a directory.
    pub fn new(t: &mut dyn Tables12, base_offset: u64) -> Result<Vm12, VmError12> {
        let table = t.alloc().ok_or(VmError12::NoMemory)?;
        if pte12::pd_addr(table, base_offset).is_err() || !table.is_multiple_of(crate::GPU_PAGE) {
            t.free(table);
            return Err(VmError12::BadTable(table));
        }
        let mut p = ptes::Params { t, unlocked: false, needs_flush: false, aligned: false, doomed: Vec::new() };
        Self::update(&mut p, None, table, 0, 0, ENTRIES as u32, 0, pte12::clear_value(false))?;
        Ok(Vm12 { root: Node::new(table, 0), base_offset, maps: BTreeMap::new(), needs_update: Vec::new(), seq: 0, pending: Vec::new(), broken: false })
    }

    pub fn root(&self) -> u64 {
        self.root.table
    }

    /// The page-table base a VMID of this VM is given (`amdgpu_gmc_pd_addr`).
    pub fn pd_addr(&self) -> u64 {
        // The root's address was checked when it was allocated.
        pte12::pd_addr(self.root.table, self.base_offset).unwrap_or(0)
    }

    /// `amdgpu_vm_tlb_seq`.
    pub fn tlb_seq(&self) -> u64 {
        self.seq
    }

    pub fn mappings(&self) -> impl Iterator<Item = &Mapping12> {
        self.maps.values()
    }

    /// Tables reachable from the root, the root included.
    pub fn table_count(&self) -> usize {
        self.root.count()
    }

    /// Unlinked tables waiting for a TLB flush.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Tables that have no link yet (tests).
    pub fn unlinked(&self) -> usize {
        self.needs_update.len()
    }

    /// The mapping that holds page `pfn`.
    pub fn lookup(&self, pfn: u64) -> Option<&Mapping12> {
        let (_, m) = self.maps.range(..=pfn).next_back()?;
        (pfn <= m.last).then_some(m)
    }

    /// `amdgpu_vm_update_range` (amdgpu_vm.c:1130-1262) on pages `start..=last` with entry `flags`: Linux's update
    /// as it is, the primitive the mapping calls below are made of (tests drive it with the trace's requests).
    /// `flush_tlb` is the caller's (`amdgpu_vm_bo_update`'s `clear`, `amdgpu_vm_clear_freed`'s true); `unlocked`
    /// the MMU notifier's form that allocates nothing. The links of new tables wait for `update_pdes`.
    #[allow(clippy::too_many_arguments)]
    pub fn update_range(&mut self, t: &mut dyn Tables12, start: u64, last: u64, flags: u64, pages: Pages, flush_tlb: bool, unlocked: bool) -> Result<Change, VmError12> {
        self.update_range_as(t, start, last, flags, pages, flush_tlb, unlocked, false)
    }

    /// `update_range`, with BitsOS's alignment rule when `aligned` (the module comment).
    #[allow(clippy::too_many_arguments)]
    fn update_range_as(&mut self, t: &mut dyn Tables12, start: u64, last: u64, flags: u64, pages: Pages, flush_tlb: bool, unlocked: bool, aligned: bool) -> Result<Change, VmError12> {
        if self.broken {
            return Err(VmError12::Broken);
        }
        if last < start || last >= MAX_PFN {
            return Err(VmError12::BadRange { va: start << 12, size: 0 });
        }
        let mut p = ptes::Params { t, unlocked, needs_flush: flush_tlb, aligned, doomed: Vec::new() };
        let r = self.walk_range(&mut p, start, last, flags, &pages);
        let needs_flush = p.needs_flush;
        if needs_flush {
            self.seq += 1;
        }
        let seq = self.seq;
        self.free_list(&mut p, seq);
        if matches!(r, Err(VmError12::Broken)) {
            self.broken = true;
        }
        r.map(|_| Change { needs_flush, links: 0 })
    }

    /// `amdgpu_vm_update_pdes`: the links of every table made since the last call.
    pub fn update_pdes(&mut self, t: &mut dyn Tables12) -> Result<usize, VmError12> {
        if self.broken {
            return Err(VmError12::Broken);
        }
        let mut p = ptes::Params { t, unlocked: false, needs_flush: false, aligned: false, doomed: Vec::new() };
        let r = self.link_all(&mut p);
        if r.is_err() {
            self.broken = true;
        }
        r
    }

    fn pages_of(va: u64, size: u64) -> Result<(u64, u64), VmError12> {
        // amdgpu_vm_verify_parameters (amdgpu_vm.c:1827-1857).
        let bad = VmError12::BadRange { va, size };
        if !va.is_multiple_of(crate::GPU_PAGE) || !size.is_multiple_of(crate::GPU_PAGE) || size == 0 {
            return Err(bad);
        }
        let end = va.checked_add(size).ok_or(bad)?;
        if (end - 1) >> 12 >= MAX_PFN {
            return Err(bad);
        }
        Ok((va >> 12, (end - 1) >> 12))
    }

    fn overlapping(&self, s: u64, e: u64) -> Vec<u64> {
        let first = self.maps.range(..s).next_back().filter(|(_, m)| m.last >= s).map(|(k, _)| *k);
        first.into_iter().chain(self.maps.range(s..=e).map(|(k, _)| *k)).collect()
    }

    /// Maps `size` bytes at `va` (index space) to `backing` with the ioctl's `vm_flags`, the buffer in `place` with
    /// `bo` (`amdgpu_vm_bo_map` + `amdgpu_vm_bo_update` + `amdgpu_vm_update_pdes`). Refused when it overlaps.
    #[allow(clippy::too_many_arguments)]
    pub fn map(&mut self, t: &mut dyn Tables12, va: u64, size: u64, backing: Backing, place: Place, bo: BoFlags, vm_flags: u32) -> Result<Change, VmError12> {
        let (s, e) = Self::pages_of(va, size)?;
        let n = e - s + 1;
        match &backing {
            Backing::Vram(runs) => {
                let got: u64 = runs.iter().map(|r| r.1).sum();
                if got != n {
                    return Err(VmError12::PageCount { expected: n, got });
                }
                if let Some(&(off, _)) = runs.iter().find(|(off, len)| !page_ok(*off) || !page_ok(off + (len << 12))) {
                    return Err(VmError12::BadAddr(off));
                }
            }
            Backing::System(pages) => {
                if pages.len() as u64 != n {
                    return Err(VmError12::PageCount { expected: n, got: pages.len() as u64 });
                }
                if let Some(&a) = pages.iter().find(|a| !page_ok(**a)) {
                    return Err(VmError12::BadAddr(a));
                }
            }
            Backing::Prt => {}
        }
        let fits = match (&backing, place) {
            (Backing::Vram(_), Place::Vram { .. }) | (Backing::System(_), Place::Gtt { .. } | Place::Cpu) => true,
            // A PRT range has no buffer: its place is not looked at.
            (Backing::Prt, _) => true,
            _ => false,
        };
        if !fits {
            return Err(VmError12::Place);
        }
        if let Some(&k) = self.overlapping(s, e).first() {
            return Err(VmError12::Overlap(k));
        }
        let flags = match backing {
            Backing::Prt => pte12::prt_flags(vm_flags),
            _ => pte12::mapping_flags(place, bo, vm_flags),
        };
        let m = Mapping12 { start: s, last: e, vm_flags, flags, backing };
        match self.update_range_as(t, s, e, flags, m.backing.pages(flags), false, false, true) {
            Ok(mut c) => {
                c.links = self.update_pdes(t)?;
                self.maps.insert(s, m);
                Ok(c)
            }
            Err(VmError12::NoMemory) => {
                // Taken back whole: the range cleared without allocating; the tables made so far stay (empty).
                self.update_range(t, s, e, 0, Pages::None, true, true)?;
                self.update_pdes(t)?;
                Err(VmError12::NoMemory)
            }
            Err(err) => Err(err),
        }
    }

    /// `amdgpu_vm_clear_freed`'s update of one freed range. A clear can need a table (a piece cut out of a leaf is
    /// written one level down); with none left it falls back to the clear that allocates nothing, which invalidates
    /// the deepest entries that exist over the range, so the range is unmapped either way.
    fn clear_range(&mut self, t: &mut dyn Tables12, s: u64, e: u64) -> Result<Change, VmError12> {
        match self.update_range(t, s, e, 0, Pages::None, true, false) {
            Err(VmError12::NoMemory) => self.update_range(t, s, e, 0, Pages::None, true, true),
            r => r,
        }
    }

    /// Writes a kept mapping again (`amdgpu_vm_bo_update` of its pieces); one that finds no table is dropped.
    fn rewrite(&mut self, t: &mut dyn Tables12, m: Mapping12) -> Result<bool, VmError12> {
        match self.update_range_as(t, m.start, m.last, m.flags, m.backing.pages(m.flags), false, false, true) {
            Ok(_) => {
                self.maps.insert(m.start, m);
                Ok(true)
            }
            Err(VmError12::NoMemory) => {
                self.clear_range(t, m.start, m.last)?;
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }

    /// Removes the mapping that starts at `va` (`amdgpu_vm_bo_unmap`, then `amdgpu_vm_clear_freed`).
    pub fn unmap(&mut self, t: &mut dyn Tables12, va: u64) -> Result<Change, VmError12> {
        let s = va >> 12;
        if !va.is_multiple_of(crate::GPU_PAGE) || !self.maps.contains_key(&s) {
            return Err(VmError12::NotMapped(va));
        }
        let m = self.maps.remove(&s).ok_or(VmError12::NotMapped(va))?;
        let mut c = self.clear_range(t, m.start, m.last)?;
        c.links = self.update_pdes(t)?;
        Ok(c)
    }

    /// Removes every translation in `[va, va + size)`, keeping the parts of mappings outside it
    /// (`amdgpu_vm_bo_clear_mappings`, then `amdgpu_vm_clear_freed`). Linux writes the kept parts again at their
    /// buffer's next update; BitsOS at once, as a clear inside a leaf takes the whole leaf's span down with the
    /// new table under it. A kept part that finds no table is dropped, and the answer is then ENOMEM.
    pub fn clear(&mut self, t: &mut dyn Tables12, va: u64, size: u64) -> Result<Change, VmError12> {
        let (s, e) = Self::pages_of(va, size)?;
        let mut c = Change::default();
        let mut kept = Vec::new();
        for k in self.overlapping(s, e) {
            let Some(m) = self.maps.remove(&k) else { continue };
            if m.start < s {
                kept.push(Mapping12 { start: m.start, last: s - 1, backing: m.backing.part(0, s - m.start), ..m.clone() });
            }
            if m.last > e {
                kept.push(Mapping12 { start: e + 1, last: m.last, backing: m.backing.part(e + 1 - m.start, m.last - e), ..m.clone() });
            }
            c.needs_flush |= self.clear_range(t, m.start.max(s), m.last.min(e))?.needs_flush;
        }
        let mut all = true;
        for m in kept {
            all &= self.rewrite(t, m)?;
        }
        c.links = self.update_pdes(t)?;
        if all { Ok(c) } else { Err(VmError12::NoMemory) }
    }

    /// Unlinked tables whose sequence number is at most `flushed` back to the store.
    pub fn reclaim(&mut self, t: &mut dyn Tables12, flushed: u64) -> usize {
        let before = self.pending.len();
        self.pending.retain(|&(seq, table)| {
            if seq <= flushed {
                t.free(table);
                false
            } else {
                true
            }
        });
        before - self.pending.len()
    }

    /// Every table back (`amdgpu_vm_pt_free_root`), once no VMID uses the VM and its TLB is flushed.
    pub fn destroy(self, t: &mut dyn Tables12) {
        let mut tables = Vec::new();
        self.root.tables(&mut tables);
        tables.extend(self.pending.into_iter().map(|(_, table)| table));
        for table in tables {
            t.free(table);
        }
    }
}
