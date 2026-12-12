//! Wave 45 (item VM): the GFX 12 entries, update and walker against Linux 7.3.1's source (the load trace's replay is
//! the amdgpu crate's tests/vm12_trace.rs), a seeded property test against a reference model, hostile requests.

use std::collections::BTreeMap;
use std::vec;
use std::vec::Vec;

use super::Rng;
use crate::pte12::{self as p, BoFlags, Entry, Place, uapi};
use crate::store::TableRead;
use crate::vm12::{Backing, MAX_PFN, Note, Tables12, Vm12, VmError12};
use crate::walk12::{self, Miss};

/// Tables in a flat VRAM of 4 KiB slots from `base` on, a budget of tables, the notes.
pub struct Mem12 {
    tables: BTreeMap<u64, Vec<u64>>,
    free: Vec<u64>,
    next: u64,
    pub budget: usize,
    pub notes: Vec<Note>,
    pub freed: usize,
}

impl Mem12 {
    pub fn new(budget: usize) -> Mem12 {
        Mem12 { tables: BTreeMap::new(), free: Vec::new(), next: 0x3_F000_0000, budget, notes: Vec::new(), freed: 0 }
    }
    pub fn live(&self) -> usize {
        self.tables.len()
    }
}

impl Tables12 for Mem12 {
    fn alloc(&mut self) -> Option<u64> {
        if self.tables.len() >= self.budget {
            return None;
        }
        let t = self.free.pop().unwrap_or_else(|| {
            self.next += 4096;
            self.next
        });
        self.tables.insert(t, vec![0x5A5A_5A5A_5A5A_5A5A; 512]);
        Some(t)
    }
    fn free(&mut self, table: u64) {
        assert!(self.tables.remove(&table).is_some(), "a table freed twice or never handed out: {table:#x}");
        self.free.push(table);
        self.freed += 1;
    }
    fn write(&mut self, table: u64, index: usize, value: u64) {
        self.tables.get_mut(&table).expect("a live table")[index] = value;
    }
    fn note(&mut self, n: Note) {
        self.notes.push(n);
    }
}

impl TableRead for Mem12 {
    fn read(&self, table: u64, index: usize) -> Option<u64> {
        self.tables.get(&table).and_then(|t| t.get(index)).copied()
    }
}

const VRAM: Place = Place::Vram { bus_cached: false };
const RW: u32 = uapi::PAGE_READABLE | uapi::PAGE_WRITEABLE;
const RWX: u32 = RW | uapi::PAGE_EXECUTABLE;

fn ptes(notes: &[Note]) -> Vec<(u64, u64, u64, u64)> {
    notes
        .iter()
        .filter_map(|n| match *n {
            Note::Ptes { start, end, flags, incr, .. } => Some((start, end, flags, incr)),
            _ => None,
        })
        .collect()
}

fn frag(f: u64) -> u32 {
    ((f & p::FRAG_MASK) >> p::FRAG_SHIFT) as u32
}

#[test]
fn bits_are_linuxs() {
    // amdgpu_vm.h:57-140 for GC 12.
    assert_eq!((p::VALID, p::SYSTEM, p::SNOOPED, p::TMZ, p::EXECUTABLE, p::READABLE, p::WRITEABLE), (1, 2, 4, 8, 0x10, 0x20, 0x40));
    assert_eq!((p::PRT, p::DCC, p::NOALLOC, p::IS_PTE, p::BUS_ATOMICS), (1 << 56, 1 << 58, 1 << 58, 1 << 63, 1 << 59));
    assert_eq!((p::MTYPE_SHIFT, p::MTYPE_MASK), (54, 3 << 54));
    assert_eq!(p::GART_FLAGS, 0x80C0_0000_0000_0010);
    assert_eq!((p::NORETRY_FLAGS, p::NORETRY_FLAGS_TF), (0x0140_0000_0000_0010, 0x0008_0000_0000_0003));
    assert_eq!((p::clear_value(false), p::clear_value(true)), (0x8000_0000_0000_0000, 0x10));
    // The trace's leaf flags: a cached GTT page read-write-execute, VRAM with DCC, the seq64 buffer uncached.
    assert_eq!(p::mapping_flags(Place::Gtt { cached: true }, BoFlags::default(), RWX), 0x8000_0000_0000_0077);
    assert_eq!(p::mapping_flags(VRAM, BoFlags { dcc: true, ..BoFlags::default() }, RWX), 0x8400_0000_0000_0071);
    assert_eq!(p::mapping_flags(Place::Gtt { cached: true }, BoFlags::default(), uapi::PAGE_READABLE | uapi::MTYPE_UC), 0x80C0_0000_0000_0027);
    // WC, CC and RW are NC on GFX 12; an UNCACHED buffer is UC whatever was asked.
    for m in [uapi::MTYPE_DEFAULT, uapi::MTYPE_NC, uapi::MTYPE_WC, uapi::MTYPE_CC, uapi::MTYPE_RW] {
        assert_eq!(p::mapping_flags(VRAM, BoFlags::default(), RW | m) & p::MTYPE_MASK, 0);
    }
    assert_eq!(p::mapping_flags(VRAM, BoFlags { uncached: true, ..BoFlags::default() }, RW) & p::MTYPE_MASK, p::MTYPE_MASK);
    // A read-only buffer loses WRITEABLE; NOALLOC is DCC's bit.
    assert_eq!(p::mapping_flags(VRAM, BoFlags { readonly: true, ..BoFlags::default() }, RW) & p::WRITEABLE, 0);
    assert_eq!(p::mapping_flags(VRAM, BoFlags::default(), RW | uapi::PAGE_NOALLOC) & p::DCC, p::DCC);
    // PRT without a buffer: not valid, PRT | SNOOPED | SYSTEM | IS_PTE.
    assert_eq!(p::prt_flags(RW), p::PRT | p::SNOOPED | p::SYSTEM | p::IS_PTE);
}

#[test]
fn level_flags_are_amdgpu_vm_pte_update_flags() {
    // A directory gets IS_PTE; an invalid page-table entry EXECUTABLE (init_pte_flags is 0 on GC 12.0.1).
    assert_eq!(p::level_flags(false, 0x500), 0x8000_0000_0000_0500);
    assert_eq!(p::level_flags(true, 0x380), 0x390);
    assert_eq!(p::level_flags(true, p::PRT | 0x80), p::PRT | 0x80);
    // The no-retry rewrite as Linux has it: EXECUTABLE, bit 54 and bit 56 together become VALID|SYSTEM|bit 51.
    let f = p::EXECUTABLE | (1 << 54) | p::PRT | p::READABLE;
    assert_eq!(p::level_flags(true, f), p::READABLE | p::VALID | p::SYSTEM | (1 << 51));
    assert_eq!(p::level_flags(false, f), f | p::IS_PTE);
    assert_eq!(p::noretry(p::EXECUTABLE | (1 << 54)), p::EXECUTABLE | (1 << 54));
}

#[test]
fn decode_takes_what_linux_writes_and_refuses_the_rest() {
    assert_eq!(p::decode(0x3_F7DF_4001, false), Ok(Entry::Table { addr: 0x3_F7DF_4000, system: false, snooped: false }));
    assert_eq!(p::decode(0x8000_0000_0000_0000, false), Ok(Entry::Invalid));
    assert_eq!(p::decode(0x8000_0000_0040_0500, false), Ok(Entry::Invalid));
    assert_eq!(p::decode(0x390, true), Ok(Entry::Invalid));
    assert_eq!(p::decode(0x8400_0003_F680_0571, false), Ok(Entry::Page { addr: 0x3_F680_0000, flags: 0x8400_0000_0000_0571, frag: 10 }));
    assert_eq!(p::decode(p::prt_flags(RW) | 0x480, false), Ok(Entry::Prt { frag: 9 }));
    // A link with reserved low bits or a BFS, a page with the old PRT bit, snooped VRAM.
    for bad in [0x3_F7DF_4009u64, 0x3_F7DF_4001 | (9 << 58), p::VALID | (1 << 51), p::VALID | p::SNOOPED] {
        let ptb = bad & (1 << 51) != 0 || bad == p::VALID | p::SNOOPED;
        assert!(p::decode(bad, ptb).is_err(), "{bad:#x}");
    }
    assert_eq!(p::pde(0x3_F7DF_F000, 0), Ok((0x3_F7DF_F000, p::VALID)));
    assert_eq!(p::pd_addr(0x3_F7DF_F000, 0), Ok(0x3_F7DF_F001));
    assert!(p::pde(0x3_F7DF_F008, 0).is_err() && p::pde(1 << 48, 0).is_err());
}

#[test]
fn a_new_vm_is_one_cleared_root() {
    let mut m = Mem12::new(64);
    let vm = Vm12::new(&mut m, 0).unwrap();
    assert_eq!(m.notes, vec![Note::Set { table: vm.root(), index: 0, addr: 0, incr: 0, flags: 0x8000_0000_0000_0000, count: 512 }]);
    assert!((0..512).all(|i| m.read(vm.root(), i) == Some(0x8000_0000_0000_0000)));
    assert_eq!(vm.pd_addr(), vm.root() | 1);
}

#[test]
fn the_first_map_of_the_trace_in_linuxs_steps() {
    // kwin's first VRAM buffer: 2688 pages at page 0x800000000 (trace-load raw lines 109426-109449).
    let mut m = Mem12::new(64);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    m.notes.clear();
    let c = vm.map(&mut m, 0x8_0000_0000 << 12, 2688 << 12, Backing::Vram(vec![(0x3_F700_0000, 2688)]), VRAM, BoFlags::default(), RWX).unwrap();
    assert_eq!(ptes(&m.notes), vec![
        (0x8_0000_0000, 0x8_0000_0800, 0x8000_0000_0000_05F1, 0x20_0000),
        (0x8_0000_0800, 0x8_0000_0A00, 0x8000_0000_0000_04F1, 0x20_0000),
        (0x8_0000_0A00, 0x8_0000_0A80, 0x8000_0000_0000_03F1, 0x1000),
    ]);
    // Three new tables (PDB1, PDB0, PTB), cleared, then linked newest first.
    assert_eq!((c.links, c.needs_flush, vm.table_count()), (3, false, 4));
    let t = walk12::walk(&m, vm.pd_addr(), 0, (0x8_0000_0A7F << 12) + 8).unwrap();
    assert_eq!((t.addr, t.level, t.frag), (0x3_F700_0000 + (0xA7F << 12) + 8, 3, 7));
    let t = walk12::walk(&m, vm.pd_addr(), 0, (0x8_0000_0900 << 12) + 5).unwrap();
    assert_eq!((t.addr, t.level, t.frag, t.executable, t.writeable), (0x3_F700_0000 + (0x900 << 12) + 5, 2, 9, true, true));
}

#[test]
fn a_leaf_over_an_old_page_table_frees_it_after_the_flush() {
    // Pages unmapped leave their page table (Linux frees no empty table); a 2 MiB block mapped there later is a
    // PDB0 leaf that replaces it (amdgpu_vm_pt.c:921-933): the table goes once the TLB of that sequence is flushed.
    let mut m = Mem12::new(64);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    vm.map(&mut m, 0x20_0000, 4 << 12, Backing::Vram(vec![(0x40_0000, 4)]), VRAM, BoFlags::default(), RW).unwrap();
    vm.unmap(&mut m, 0x20_0000).unwrap();
    assert_eq!(vm.table_count(), 4);
    let c = vm.map(&mut m, 0x20_0000, 512 << 12, Backing::Vram(vec![(0x60_0000, 512)]), VRAM, BoFlags::default(), RW).unwrap();
    assert!(c.needs_flush);
    assert_eq!((vm.table_count(), vm.pending_count()), (3, 1));
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, 0x20_1234).unwrap(), walk12::walk(&m, vm.pd_addr(), 0, 0x20_1234).unwrap());
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, 0x20_1234).unwrap().level, 2);
    assert_eq!(vm.reclaim(&mut m, vm.tlb_seq() - 1), 0);
    assert_eq!(vm.reclaim(&mut m, vm.tlb_seq()), 1);
    // A clear of one page inside the leaf: a new page table under it, the rest of the block written again there.
    vm.clear(&mut m, 0x20_3000, 4096).unwrap();
    assert!(walk12::walk(&m, vm.pd_addr(), 0, 0x20_3000).is_err());
    let t = walk12::walk(&m, vm.pd_addr(), 0, 0x20_4008).unwrap();
    assert_eq!((t.addr, t.level), (0x60_4008, 3));
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, 0x3F_F000).unwrap().addr, 0x60_0000 + 0x1F_F000);
}

#[test]
fn an_unmap_writes_linuxs_invalid_entries() {
    let mut m = Mem12::new(64);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    vm.map(&mut m, 0x8_0000_0C00 << 12, 0xA80 << 12, Backing::Vram(vec![(0x3_F680_0000, 0xA80)]), VRAM, BoFlags::default(), RWX).unwrap();
    m.notes.clear();
    let c = vm.unmap(&mut m, 0x8_0000_0C00 << 12).unwrap();
    assert!(c.needs_flush);
    // trace-load raw lines 109957-109966: the fragment stays in the invalid entries, the address counts on.
    let sets: Vec<(u64, u64, u32)> = m.notes.iter().filter_map(|n| match *n {
        Note::Set { addr, flags, count, .. } => Some((addr, flags, count)),
        _ => None,
    }).collect();
    assert_eq!(sets, vec![(0, 0x8000_0000_0000_0500, 2), (0x40_0000, 0x8000_0000_0000_0500, 2), (0x80_0000, 0x8000_0000_0000_0480, 1), (0xA0_0000, 0x390, 128)]);
    let miss = walk12::walk(&m, vm.pd_addr(), 0, 0x8_0000_0C00 << 12).unwrap_err();
    assert_eq!(miss, Miss::InvalidPte(2));
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, 0x8_0000_167F << 12), Err(Miss::InvalidPte(3)));
    assert_eq!(vm.unmap(&mut m, 0x8_0000_0C00 << 12), Err(VmError12::NotMapped(0x8_0000_0C00 << 12)));
}

#[test]
fn system_pages_in_a_row_become_one_block_and_scattered_ones_frag_0() {
    let mut m = Mem12::new(64);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    // 512 pages that follow one another: one 2 MiB leaf (the seq64 buffer of the trace, raw line 108755).
    let row: Vec<u64> = (0..512).map(|k| 0x4_1260_0000 + k * 4096).collect();
    vm.map(&mut m, 0xF_FFFF_FC00 << 12, 512 << 12, Backing::System(row), Place::Gtt { cached: true }, BoFlags::default(), uapi::PAGE_READABLE | uapi::MTYPE_UC).unwrap();
    assert_eq!(ptes(&m.notes), vec![(0xF_FFFF_FC00, 0xF_FFFF_FE00, 0x80C0_0000_0000_04A7, 0x20_0000)]);
    // Two scattered pages, then two in a row: frag 0 by the page list, then Linux's one block of two.
    m.notes.clear();
    let pages = vec![0x10_0000, 0x50_0000, 0x90_0000, 0x90_1000];
    vm.map(&mut m, 0x1000 << 12, 4 << 12, Backing::System(pages.clone()), Place::Gtt { cached: true }, BoFlags::default(), RW).unwrap();
    let got: Vec<(u64, u64, u32)> = m.notes.iter().filter_map(|n| match *n {
        Note::Ptes { start, end, flags, .. } => Some((start, end, frag(flags))),
        _ => None,
    }).collect();
    assert_eq!(got, vec![(0x1000, 0x1002, 0), (0x1002, 0x1004, 1)]);
    // The scattered pair by hand from `amdgpu_vm_cpu_update` with `amdgpu_vm_map_gart` (no trace holds one): two
    // entries from the page list's byte offset 0 in steps of a page, each the page's own address with the flags.
    let (table, index) = m.notes.iter().find_map(|n| match *n {
        Note::Set { table, index, addr: 0, incr: 0x1000, count: 2, .. } => Some((table, index)),
        _ => None,
    }).unwrap();
    assert_eq!((m.read(table, index), m.read(table, index + 1)), (Some(0x8000_0000_0010_0067), Some(0x8000_0000_0050_0067)));
    for (k, want) in pages.iter().enumerate() {
        let t = walk12::walk(&m, vm.pd_addr(), 0, ((0x1000 + k as u64) << 12) + 0x10).unwrap();
        assert_eq!((t.addr, t.system, t.snooped), (want + 0x10, true, true));
    }
}

#[test]
fn huge_blocks_land_on_pdb1_and_the_root() {
    let mut m = Mem12::new(64);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    // 1 GiB aligned: a PDB1 leaf; a PRT range of 512 GiB at an aligned page: a root leaf (frag 27).
    vm.map(&mut m, 1 << 30, 1 << 30, Backing::Vram(vec![(1 << 30, 1 << 18)]), VRAM, BoFlags::default(), RW).unwrap();
    let t = walk12::walk(&m, vm.pd_addr(), 0, (1 << 30) + 0x1234_5678).unwrap();
    assert_eq!((t.addr, t.level, t.frag), ((1 << 30) + 0x1234_5678, 1, 18));
    m.notes.clear();
    vm.map(&mut m, 1 << 39, 1 << 39, Backing::Prt, VRAM, BoFlags::default(), RW | uapi::PAGE_PRT).unwrap();
    assert_eq!(ptes(&m.notes), vec![(1 << 27, 2 << 27, p::prt_flags(RW) | (27 << 7), 1 << 39)]);
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, (1 << 39) + 77), Err(Miss::Prt));
    // A clear over all of it writes root and PDB1 entries invalid, and drops the PDB1 table under the GiB.
    let c = vm.clear(&mut m, 0, 1 << 40).unwrap();
    assert!(c.needs_flush && vm.mappings().count() == 0);
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, (1 << 30) + 1).unwrap_err(), Miss::InvalidPte(1));
    assert!(matches!(walk12::walk(&m, vm.pd_addr(), 0, (1 << 39) + 1), Err(Miss::InvalidPte(_))));
}

#[test]
fn requests_linux_refuses_are_refused_and_change_nothing() {
    let mut m = Mem12::new(64);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    let v = |o| Backing::Vram(vec![(o, 16)]);
    vm.map(&mut m, 0x10_0000, 16 << 12, v(0x10_0000), VRAM, BoFlags::default(), RW).unwrap();
    let before = (m.notes.len(), vm.table_count());
    assert_eq!(vm.map(&mut m, 0x10_8000, 16 << 12, v(0), VRAM, BoFlags::default(), RW), Err(VmError12::Overlap(0x100)));
    assert!(matches!(vm.map(&mut m, 0x10_0800, 16 << 12, v(0), VRAM, BoFlags::default(), RW), Err(VmError12::BadRange { .. })));
    assert!(matches!(vm.map(&mut m, MAX_PFN << 12, 4096, Backing::Vram(vec![(0, 1)]), VRAM, BoFlags::default(), RW), Err(VmError12::BadRange { .. })));
    assert!(matches!(vm.map(&mut m, 0, 0, Backing::Vram(vec![]), VRAM, BoFlags::default(), RW), Err(VmError12::BadRange { .. })));
    assert_eq!(vm.map(&mut m, 0x20_0000, 16 << 12, Backing::Vram(vec![(0, 15)]), VRAM, BoFlags::default(), RW), Err(VmError12::PageCount { expected: 16, got: 15 }));
    assert_eq!(vm.map(&mut m, 0x20_0000, 4096, Backing::Vram(vec![(0x123, 1)]), VRAM, BoFlags::default(), RW), Err(VmError12::BadAddr(0x123)));
    assert_eq!(vm.map(&mut m, 0x20_0000, 4096, Backing::System(vec![1 << 48]), Place::Gtt { cached: true }, BoFlags::default(), RW), Err(VmError12::BadAddr(1 << 48)));
    assert_eq!((m.notes.len(), vm.table_count()), before);
}

#[test]
fn a_map_that_runs_out_of_tables_is_taken_back() {
    // Root, then room for two more tables: a map needing three (PDB1, PDB0, PTB) fails on the third.
    let mut m = Mem12::new(3);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    let r = vm.map(&mut m, 0x1000, 4096, Backing::Vram(vec![(0x40_0000, 1)]), VRAM, BoFlags::default(), RW);
    assert_eq!(r, Err(VmError12::NoMemory));
    assert_eq!(vm.mappings().count(), 0);
    // What was made is linked (empty) and the page reads as unmapped; with room the same map works.
    assert!(walk12::walk(&m, vm.pd_addr(), 0, 0x1000).is_err());
    m.budget = 4;
    vm.map(&mut m, 0x1000, 4096, Backing::Vram(vec![(0x40_0000, 1)]), VRAM, BoFlags::default(), RW).unwrap();
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, 0x1008).unwrap().addr, 0x40_0008);
}

#[test]
fn a_clear_keeps_the_parts_outside_and_destroy_gives_every_table_back() {
    let mut m = Mem12::new(64);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    vm.map(&mut m, 0x40_0000, 64 << 12, Backing::Vram(vec![(0x80_0000, 64)]), VRAM, BoFlags::default(), RW).unwrap();
    m.notes.clear();
    vm.clear(&mut m, 0x41_0000, 16 << 12).unwrap();
    // The cleared pages invalid, the pieces written again valid (Linux at their buffer's next update).
    assert!(ptes(&m.notes).iter().all(|&(s, e, f, _)| (s >= 0x410 && e <= 0x420) == (f & p::VALID == 0)));
    let starts: Vec<(u64, u64)> = vm.mappings().map(|m| (m.start, m.last)).collect();
    assert_eq!(starts, vec![(0x400, 0x40F), (0x420, 0x43F)]);
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, 0x42_0000).unwrap().addr, 0x80_0000 + (0x20 << 12));
    assert!(walk12::walk(&m, vm.pd_addr(), 0, 0x41_0000).is_err());
    vm.destroy(&mut m);
    assert_eq!(m.live(), 0);
}

/// The reference: what every page should translate to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    Page(u64, bool),
    Prt,
}

#[test]
fn seeded_property_map_unmap_clear_against_a_model() {
    for seed in 1..=24u64 {
        let mut rng = Rng::new(seed);
        let mut m = Mem12::new(40 + rng.below(80) as usize);
        let mut vm = Vm12::new(&mut m, 0).unwrap();
        let mut model: BTreeMap<u64, Want> = BTreeMap::new();
        let window = 1u64 << 21;
        for _ in 0..120 {
            let align = [1, 8, 512, 1 << 18][rng.below(4) as usize].min(window);
            let start = rng.below(window / align) * align;
            let pages = (if rng.chance(30) { align } else { 1 + rng.below(1200) }).min(window - start).max(1);
            match rng.below(10) {
                0..=5 => {
                    let (backing, place) = match rng.below(3) {
                        0 => {
                            let off = (rng.below(1 << 20) + if rng.chance(60) { start % (1 << 18) } else { 0 }) << 12;
                            (Backing::Vram(vec![(off, pages)]), VRAM)
                        }
                        1 if pages <= 600 => {
                            let mut v = Vec::new();
                            let mut a = (1 + rng.below(1 << 30)) << 12;
                            for _ in 0..pages {
                                v.push(a);
                                a = if rng.chance(70) { a + 4096 } else { (1 + rng.below(1 << 30)) << 12 };
                            }
                            (Backing::System(v), Place::Gtt { cached: true })
                        }
                        _ => (Backing::Prt, VRAM),
                    };
                    let flags = if matches!(backing, Backing::Prt) { RW | uapi::PAGE_PRT } else { RW };
                    let free = model.range(start..start + pages).next().is_none();
                    let kept = backing.clone();
                    match vm.map(&mut m, start << 12, pages << 12, backing, place, BoFlags::default(), flags) {
                        Ok(_) => {
                            assert!(free, "seed {seed}: a map over a mapping went through");
                            for k in 0..pages {
                                let w = match &kept {
                                    Backing::Vram(r) => Want::Page(r[0].0 + (k << 12), false),
                                    Backing::System(v) => Want::Page(v[k as usize], true),
                                    Backing::Prt => Want::Prt,
                                };
                                model.insert(start + k, w);
                            }
                        }
                        Err(VmError12::Overlap(_)) => assert!(!free, "seed {seed}"),
                        Err(VmError12::NoMemory) => {}
                        Err(e) => panic!("seed {seed}: {e:?}"),
                    }
                }
                6..=7 => {
                    let Some(&s) = vm.mappings().nth(rng.below(vm.mappings().count().max(1) as u64) as usize).map(|m| &m.start) else { continue };
                    let last = vm.lookup(s).unwrap().last;
                    vm.unmap(&mut m, s << 12).unwrap();
                    (s..=last).for_each(|k| {
                        model.remove(&k);
                    });
                }
                _ => {
                    let r = vm.clear(&mut m, start << 12, pages << 12);
                    assert!(matches!(r, Ok(_) | Err(VmError12::NoMemory)), "seed {seed}: {r:?}");
                    (start..start + pages).for_each(|k| {
                        model.remove(&k);
                    });
                    // A kept part that found no table is gone.
                    model.retain(|&k, _| vm.lookup(k).is_some());
                }
            }
            vm.reclaim(&mut m, vm.tlb_seq());
            for _ in 0..24 {
                let any = rng.below(window);
                let pfn = if rng.chance(60) { model.range(any..).next().map_or(any, |(k, _)| *k) } else { any };
                let got = walk12::walk(&m, vm.pd_addr(), 0, (pfn << 12) + 0x40);
                match (model.get(&pfn), got) {
                    (Some(Want::Page(a, sys)), Ok(t)) => {
                        assert_eq!((t.addr, t.system), (a + 0x40, *sys), "seed {seed} page {pfn:#x}");
                        // BitsOS's rule: a fragment (and a leaf above the page table) only where VA and address agree.
                        assert_eq!(((pfn << 12) + 0x40 ^ t.addr) & ((1u64 << (12 + t.frag)) - 1), 0, "seed {seed} page {pfn:#x}: {t:?}");
                    }
                    (Some(Want::Prt), Err(Miss::Prt)) => {}
                    (None, Err(Miss::InvalidPte(_) | Miss::InvalidPde(_))) => {}
                    (w, g) => panic!("seed {seed} page {pfn:#x}: model {w:?}, walk {g:?}"),
                }
            }
        }
        vm.destroy(&mut m);
        assert_eq!(m.live(), 0, "seed {seed}: a table was lost");
    }
}

#[test]
fn a_hostile_length_costs_tables_not_time() {
    // A clear of the whole VM on an empty one and a map of all of it as PRT: bounded, nothing allocated past need.
    let mut m = Mem12::new(8);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    vm.clear(&mut m, 0, MAX_PFN << 12).unwrap();
    vm.map(&mut m, 0, MAX_PFN << 12, Backing::Prt, VRAM, BoFlags::default(), RW | uapi::PAGE_PRT).unwrap();
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, 0x1234_5678_9000), Err(Miss::Prt));
    // A scattered list of a million pages on a budget of 8 tables: refused with ENOMEM after at most 8.
    let pages: Vec<u64> = (0..1u64 << 20).map(|k| (k * 2 + 1) << 12).collect();
    let mut m = Mem12::new(8);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    assert_eq!(vm.map(&mut m, 0, (1 << 20) << 12, Backing::System(pages), Place::Gtt { cached: true }, BoFlags::default(), RW), Err(VmError12::NoMemory));
    assert!(m.live() <= 8);
}

#[test]
fn bitsos_maps_cut_a_leaf_to_what_va_and_address_share() {
    // The trace's case (raw lines 112413-112426): a buffer at VRAM 0x3d9000000 mapped 1 MiB past a 2 MiB boundary.
    // Linux's update writes the second and third MiB as one PDB0 leaf at 0x3d9100000; BitsOS's map keeps to the page
    // table with fragments of 2^8 pages, the alignment VA and address share, so a hub that masks a leaf's address
    // and one that adds the offset find the same pages.
    let (va, pa, n) = (0x1_0010_0000u64, 0x3_D900_0000u64, 768u64);
    let mut m = Mem12::new(64);
    let mut linux = Vm12::new(&mut m, 0).unwrap();
    let flags = p::mapping_flags(VRAM, BoFlags::default(), RW);
    linux.update_range(&mut m, va >> 12, (va >> 12) + n - 1, flags, crate::vm12::Pages::Vram(&[(pa, n)]), false, false).unwrap();
    linux.update_pdes(&mut m).unwrap();
    assert_eq!(walk12::walk(&m, linux.pd_addr(), 0, va + (300 << 12)).unwrap().level, 2, "Linux's leaf");
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    m.notes.clear();
    vm.map(&mut m, va, n << 12, Backing::Vram(vec![(pa, n)]), VRAM, BoFlags::default(), RW).unwrap();
    assert!(ptes(&m.notes).iter().all(|&(_, _, f, incr)| frag(f) == 8 && incr == 0x1000), "{:?}", ptes(&m.notes));
    for k in [0, 255, 256, 300, 511, 767] {
        let t = walk12::walk(&m, vm.pd_addr(), 0, va + (k << 12) + 0x18).unwrap();
        assert_eq!((t.addr, t.level, t.frag), (pa + (k << 12) + 0x18, 3, 8));
    }
    // Where both agree on 2 MiB the leaf stays.
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    vm.map(&mut m, 0x1_0020_0000, 512 << 12, Backing::Vram(vec![(0x3_D920_0000, 512)]), VRAM, BoFlags::default(), RW).unwrap();
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, 0x1_0020_5000).unwrap().level, 2);
}

#[test]
fn place_and_memory_must_agree_as_linuxs_mem_type_makes_them() {
    let mut m = Mem12::new(64);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    let gtt = Place::Gtt { cached: true };
    let sys = || Backing::System(vec![0x10_0000]);
    let vram = || Backing::Vram(vec![(0x40_0000, 1)]);
    let before = (m.notes.len(), vm.table_count());
    assert_eq!(vm.map(&mut m, 0x1000, 4096, vram(), gtt, BoFlags::default(), RW), Err(VmError12::Place));
    assert_eq!(vm.map(&mut m, 0x1000, 4096, vram(), Place::Cpu, BoFlags::default(), RW), Err(VmError12::Place));
    assert_eq!(vm.map(&mut m, 0x1000, 4096, sys(), VRAM, BoFlags::default(), RW), Err(VmError12::Place));
    assert_eq!((m.notes.len(), vm.table_count()), before);
    // A buffer with no place yet (TTM_PL_SYSTEM): Linux writes its entries invalid, the address counting from 0.
    vm.map(&mut m, 0x1000, 2 << 12, Backing::System(vec![0x10_0000, 0x77_0000]), Place::Cpu, BoFlags::default(), RW).unwrap();
    let ptes: Vec<(u64, u64)> = m.notes.iter().filter_map(|n| match *n {
        Note::Ptes { dst, flags, .. } => Some((dst, flags & p::VALID)),
        _ => None,
    }).collect();
    assert_eq!(ptes, vec![(0, 0), (0x1000, 0)]);
    assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, 0x1000), Err(Miss::InvalidPte(3)));
    assert_eq!(vm.map(&mut m, 0x10_0000, 4096, sys(), gtt, BoFlags::default(), RW).map(|_| ()), Ok(()));
}

#[test]
fn the_walker_refuses_past_the_vm_and_names_vram_by_its_offset() {
    let mut m = Mem12::new(64);
    let base = 0x80_0000_0000;
    let mut vm = Vm12::new(&mut m, base).unwrap();
    assert_eq!(walk12::walk(&m, vm.pd_addr(), base, MAX_PFN << 12), Err(Miss::Range));
    assert_eq!(walk12::walk(&m, vm.pd_addr(), base, u64::MAX & !0xFFF), Err(Miss::Range));
    // With a VRAM base offset the entries carry base + offset; the walk gives the offset back, as it was mapped.
    vm.map(&mut m, 0x20_0000, 4 << 12, Backing::Vram(vec![(0x40_0000, 4)]), VRAM, BoFlags::default(), RW).unwrap();
    let t = walk12::walk(&m, vm.pd_addr(), base, 0x20_1010).unwrap();
    assert_eq!((t.addr, t.system), (0x40_1010, false));
    vm.map(&mut m, 0x40_0000, 4096, Backing::System(vec![0x9000]), Place::Gtt { cached: true }, BoFlags::default(), RW).unwrap();
    assert_eq!(walk12::walk(&m, vm.pd_addr(), base, 0x40_0010).unwrap().addr, 0x9010);
}

#[test]
fn several_vram_runs_are_one_update_each_from_its_own_address() {
    // `amdgpu_vm_update_range` walks a resource's nodes and calls `amdgpu_vm_ptes_update` once per node with that
    // node's address (amdgpu_vm.c:1178-1222): hand-computed from Linux's source, not from the trace (whose node
    // ends the replay has to fit).
    let mut m = Mem12::new(64);
    let mut vm = Vm12::new(&mut m, 0).unwrap();
    m.notes.clear();
    let runs = vec![(0x80_0000, 16), (0x301_0000, 16), (0x502_0000, 32)];
    vm.map(&mut m, 0x40_0000, 64 << 12, Backing::Vram(runs), VRAM, BoFlags::default(), RW).unwrap();
    let f = p::mapping_flags(VRAM, BoFlags::default(), RW);
    assert_eq!(ptes(&m.notes), vec![(0x400, 0x410, f | 4 << 7, 0x1000), (0x410, 0x420, f | 4 << 7, 0x1000), (0x420, 0x440, f | 5 << 7, 0x1000)]);
    let sets: Vec<(usize, u64, u32)> = m.notes.iter().filter_map(|n| match *n {
        Note::Set { index, addr, count, incr: 0x1000, .. } => Some((index, addr, count)),
        _ => None,
    }).collect();
    assert_eq!(sets, vec![(0, 0x80_0000, 16), (16, 0x301_0000, 16), (32, 0x502_0000, 32)]);
    for (page, want) in [(0x400, 0x80_0000), (0x40F, 0x80_F000), (0x410, 0x301_0000), (0x41F, 0x301_F000), (0x420, 0x502_0000), (0x43F, 0x503_F000)] {
        assert_eq!(walk12::walk(&m, vm.pd_addr(), 0, (page << 12) + 4).unwrap().addr, want + 4, "page {page:#x}");
    }
}
