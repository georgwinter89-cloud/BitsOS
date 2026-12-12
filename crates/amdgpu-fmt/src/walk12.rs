//! A software walker of a GFX 12 client VM's tables, the way GCVM's L2 walks them for a VMID whose context has
//! PAGE_TABLE_DEPTH 3 and block size 9 (hubseq's `context_n_cntl`): root PDB2, PDB1, PDB0, the page table; a
//! directory entry with IS_PTE is a leaf of its level's span. The tests' oracle and the fake card's walker.
//! Tables and VRAM pages are named by their VRAM offset (the page-table base, every link and every VRAM leaf carry
//! `vram_base_offset` + offset, which is 0 on this card).

use crate::pte12::{self, Entry};
use crate::store::TableRead;
use crate::vm12::{ENTRIES, MAX_PFN, PTB};

/// Bytes one entry of a level covers.
pub const fn span(level: usize) -> u64 {
    crate::GPU_PAGE << match level {
        0 => 27,
        1 => 18,
        2 => 9,
        _ => 0,
    }
}

/// Where an address leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Translation {
    /// The byte: a VRAM offset, or a system (DMA) address when `system`.
    pub addr: u64,
    pub system: bool,
    pub snooped: bool,
    pub readable: bool,
    pub writeable: bool,
    pub executable: bool,
    pub mtype: u64,
    pub frag: u32,
    /// The level of the leaf (0 the root .. 3 the page table).
    pub level: usize,
}

/// What the walk found instead of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Miss {
    /// Past the VM's last page (the context's END_ADDR).
    Range,
    /// A directory entry without VALID at this level.
    InvalidPde(usize),
    /// A leaf (page table or a directory's leaf) without VALID and without PRT.
    InvalidPte(usize),
    /// A PRT range: the access reads zero and its writes are dropped (no fault).
    Prt,
    /// The table an entry names is none the store knows (the hardware would read whatever lies there).
    NoTable { level: usize, table: u64 },
    /// An entry with bits Linux never writes on this card.
    Reserved { level: usize, entry: u64 },
}

/// Walks `va` (a byte of the VM's index space) from the page-table base `pd_addr` (`amdgpu_gmc_pd_addr`'s value).
pub fn walk(mem: &dyn TableRead, pd_addr: u64, base_offset: u64, va: u64) -> Result<Translation, Miss> {
    walk_with(&mut |_, table, index| mem.read(table, index), pd_addr, base_offset, va)
}

/// `walk` with every entry read through `read(level, table, index)`: the fake hub's cache of directory entries.
pub fn walk_with(read: &mut dyn FnMut(usize, u64, usize) -> Option<u64>, pd_addr: u64, base_offset: u64, va: u64) -> Result<Translation, Miss> {
    let pfn = va >> 12;
    if pfn >= MAX_PFN {
        return Err(Miss::Range);
    }
    if pd_addr & pte12::VALID == 0 {
        return Err(Miss::InvalidPde(0));
    }
    let mut table = (pd_addr & pte12::ADDR_MASK).wrapping_sub(base_offset);
    for level in 0..=PTB {
        let shift = (span(level) >> 12).trailing_zeros();
        let index = ((pfn >> shift) as usize) & (ENTRIES - 1);
        let e = read(level, table, index).ok_or(Miss::NoTable { level, table })?;
        let ptb = level == PTB;
        match pte12::decode(e, ptb).map_err(|_| Miss::Reserved { level, entry: e })? {
            Entry::Table { addr, .. } => table = addr.wrapping_sub(base_offset),
            Entry::Invalid if ptb || e & pte12::IS_PTE != 0 => return Err(Miss::InvalidPte(level)),
            Entry::Invalid => return Err(Miss::InvalidPde(level)),
            Entry::Prt { .. } => return Err(Miss::Prt),
            Entry::Page { addr, flags, frag } => {
                // The offset inside the leaf's span is added to the leaf's address, which Linux does not align to
                // the span (vm12's module comment). A VRAM page is named by its offset, as the writer took it.
                let system = flags & pte12::SYSTEM != 0;
                let at = if system { addr } else { addr.wrapping_sub(base_offset) };
                return Ok(Translation {
                    addr: at + (va & (span(level) - 1)),
                    system,
                    snooped: flags & pte12::SNOOPED != 0,
                    readable: flags & pte12::READABLE != 0,
                    writeable: flags & pte12::WRITEABLE != 0,
                    executable: flags & pte12::EXECUTABLE != 0,
                    mtype: (flags & pte12::MTYPE_MASK) >> pte12::MTYPE_SHIFT,
                    frag,
                    level,
                });
            }
        }
    }
    Err(Miss::InvalidPte(PTB))
}
