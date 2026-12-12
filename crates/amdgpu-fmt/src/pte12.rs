//! GFX 12 page-table entries of a client VM (the RX 9070 XT; GFX 11's are [`crate::pte`]).
//!
//! Bits are Linux 7.3.1's macros (amdgpu_vm.h:57-140) as GC 12.0.1 uses them; the format comment is
//! gmc_v12_0.c:450-483. Against GFX 11: the memory type sits at 55:54, PRT at 56, bit 63 says "PTE" (on a
//! directory level "this entry is a leaf"), NOALLOC and DCC share bit 58. The flags of a mapping are built the
//! way Linux builds them, in Linux's order: `amdgpu_ttm_tt_pte_flags` (amdgpu_ttm.c:1439-1484), the read and
//! write filter of `amdgpu_vm_bo_update` (amdgpu_vm.c:1373-1378), `gmc_v12_0_get_vm_pte` (gmc_v12_0.c:507-540),
//! then per level `amdgpu_vm_pte_update_flags` (amdgpu_vm_pt.c:675-715) with `gmc_v12_0_get_vm_pde`
//! (gmc_v12_0.c:485-505). An entry's value is `amdgpu_gmc_set_pte_pde`'s (amdgpu_gmc.c:155-171).

pub const VALID: u64 = 1 << 0;
pub const SYSTEM: u64 = 1 << 1;
pub const SNOOPED: u64 = 1 << 2;
pub const TMZ: u64 = 1 << 3;
pub const EXECUTABLE: u64 = 1 << 4;
pub const READABLE: u64 = 1 << 5;
pub const WRITEABLE: u64 = 1 << 6;
pub const FRAG_SHIFT: u32 = 7;
pub const FRAG_MASK: u64 = 0x1F << FRAG_SHIFT;
/// AMDGPU_PTE_PRT: GFX 11's PRT bit; on GFX 12 it is only what the no-retry rewrite sets (`noretry`).
pub const PRT_OLD: u64 = 1 << 51;
/// AMDGPU_PDE_PTE: GFX 11's leaf bit; on GFX 12 the low bit of the memory type (see `noretry`).
pub const PDE_PTE_OLD: u64 = 1 << 54;
pub const MTYPE_SHIFT: u32 = 54;
pub const MTYPE_MASK: u64 = 3 << MTYPE_SHIFT;
/// AMDGPU_PTE_TF: GFX 11's translate-further bit; on GFX 12 it is PRT's place.
pub const TF_OLD: u64 = 1 << 56;
pub const PRT: u64 = 1 << 56;
/// AMDGPU_PTE_NOALLOC and AMDGPU_PTE_DCC: one bit on GFX 12.
pub const NOALLOC: u64 = 1 << 58;
pub const DCC: u64 = 1 << 58;
pub const BUS_ATOMICS: u64 = 1 << 59;
/// AMDGPU_PTE_IS_PTE = AMDGPU_PDE_PTE_GFX12.
pub const IS_PTE: u64 = 1 << 63;
/// AMDGPU_PDE_BFS_GFX12: never written here (`translate_further` is off on this card).
pub const BFS_MASK: u64 = 0x1F << 58;

/// `adev->gmc.pte_addr_mask` for GC 12.0.x (gmc_v12_0.c:844).
pub const ADDR_MASK: u64 = 0x0000_FFFF_FFFF_F000;
/// The bits `gmc_v12_0_get_vm_pde` refuses in a table address (gmc_v12_0.c:491, a BUG_ON there).
pub const PDE_BAD_BITS: u64 = 0xFFFF_0000_0000_003F;

/// include/soc24_enum.h.
pub const MTYPE_NC: u64 = 0;
pub const MTYPE_WC: u64 = 1;
pub const MTYPE_CC: u64 = 2;
pub const MTYPE_UC: u64 = 3;

/// `adev->gart.gart_pte_flags` (gmc_v12_0.c:794-796): every mapping's flags start from these.
pub const GART_FLAGS: u64 = (MTYPE_UC << MTYPE_SHIFT) | EXECUTABLE | IS_PTE;
/// `adev->gmc.init_pte_flags`: 0 on GC 12.0.x (gmc_v12_0.c:644-653 sets IS_PTE only for 12.1.0).
pub const INIT_PTE_FLAGS: u64 = 0;
/// AMDGPU_VM_NORETRY_FLAGS (amdgpu_vm.h:86-87) with GFX 11's bit names, and `adev->gmc.noretry_flags` =
/// AMDGPU_VM_NORETRY_FLAGS_TF (gmc_v12_0.c:671, amdgpu_vm.h:90-92).
pub const NORETRY_FLAGS: u64 = EXECUTABLE | PDE_PTE_OLD | TF_OLD;
pub const NORETRY_FLAGS_TF: u64 = VALID | SYSTEM | PRT_OLD;

/// The VA ioctl's AMDGPU_VM_PAGE_* and AMDGPU_VM_MTYPE_* (include/uapi/drm/amdgpu_drm.h:536-558).
pub mod uapi {
    pub const PAGE_READABLE: u32 = 1 << 1;
    pub const PAGE_WRITEABLE: u32 = 1 << 2;
    pub const PAGE_EXECUTABLE: u32 = 1 << 3;
    pub const PAGE_PRT: u32 = 1 << 4;
    pub const MTYPE_MASK: u32 = 0xF << 5;
    pub const MTYPE_DEFAULT: u32 = 0;
    pub const MTYPE_NC: u32 = 1 << 5;
    pub const MTYPE_WC: u32 = 2 << 5;
    pub const MTYPE_CC: u32 = 3 << 5;
    pub const MTYPE_UC: u32 = 4 << 5;
    pub const MTYPE_RW: u32 = 5 << 5;
    pub const PAGE_NOALLOC: u32 = 1 << 9;
}

/// Where a buffer object lies, which decides the PDE flags of `amdgpu_ttm_tt_pde_flags`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// TTM_PL_VRAM; `bus_cached` is a VRAM bus caching of ttm_cached (never on this card: no XGMI, no APU).
    Vram { bus_cached: bool },
    /// TTM_PL_TT: system pages; `cached` for ttm_cached pages (snooped).
    Gtt { cached: bool },
    /// TTM_PL_SYSTEM: a buffer with no place the card reaches yet (not VALID: its entries are written invalid).
    Cpu,
}

/// What of the buffer object itself changes the flags (`gmc_v12_0_get_vm_pte`'s last two tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoFlags {
    /// AMDGPU_GEM_CREATE_GFX12_DCC.
    pub dcc: bool,
    /// AMDGPU_GEM_CREATE_UNCACHED.
    pub uncached: bool,
    /// The TTM pages are read-only (`amdgpu_ttm_tt_is_readonly`: a userptr of read-only memory).
    pub readonly: bool,
    /// An encrypted buffer (`amdgpu_bo_encrypted`).
    pub tmz: bool,
}

/// `amdgpu_ttm_tt_pde_flags` (amdgpu_ttm.c:1439-1461).
pub const fn pde_flags(p: Place) -> u64 {
    match p {
        Place::Vram { bus_cached: false } => VALID,
        Place::Vram { bus_cached: true } => VALID | SNOOPED,
        Place::Gtt { cached: false } => VALID | SYSTEM,
        Place::Gtt { cached: true } => VALID | SYSTEM | SNOOPED,
        Place::Cpu => 0,
    }
}

/// `gmc_v12_0_get_vm_pte` (gmc_v12_0.c:507-540) on `flags`, for a mapping with the ioctl's `vm_flags` of a buffer
/// with `bo` (None: a PRT mapping without a buffer).
pub fn vm_pte(flags: u64, vm_flags: u32, bo: Option<BoFlags>) -> u64 {
    let mut f = flags;
    if vm_flags & uapi::PAGE_EXECUTABLE != 0 {
        f |= EXECUTABLE;
    } else {
        f &= !EXECUTABLE;
    }
    // DEFAULT, NC and every unknown type are NC; only UC is UC (WC, CC and RW too are NC on GFX 12).
    let mtype = if vm_flags & uapi::MTYPE_MASK == uapi::MTYPE_UC { MTYPE_UC } else { MTYPE_NC };
    f = (f & !MTYPE_MASK) | (mtype << MTYPE_SHIFT);
    if vm_flags & uapi::PAGE_NOALLOC != 0 {
        f |= NOALLOC;
    } else {
        f &= !NOALLOC;
    }
    if vm_flags & uapi::PAGE_PRT != 0 {
        f |= PRT | SNOOPED | SYSTEM | IS_PTE;
        f &= !VALID;
    }
    if let Some(b) = bo {
        if b.dcc {
            f |= DCC;
        }
        if b.uncached {
            f = (f & !MTYPE_MASK) | (MTYPE_UC << MTYPE_SHIFT);
        }
    }
    f
}

/// The flags `amdgpu_vm_bo_update` hands `amdgpu_vm_update_range` for one mapping of a buffer in `place`
/// (amdgpu_vm.c:1341-1385): `amdgpu_ttm_tt_pte_flags`, TMZ, the mapping's read and write filter, then
/// `gmc_v12_0_get_vm_pte`.
pub fn mapping_flags(place: Place, bo: BoFlags, vm_flags: u32) -> u64 {
    let mut f = pde_flags(place) | GART_FLAGS | READABLE;
    if !bo.readonly {
        f |= WRITEABLE;
    }
    if bo.tmz {
        f |= TMZ;
    }
    if vm_flags & uapi::PAGE_READABLE == 0 {
        f &= !READABLE;
    }
    if vm_flags & uapi::PAGE_WRITEABLE == 0 {
        f &= !WRITEABLE;
    }
    vm_pte(f, vm_flags, Some(bo))
}

/// The flags of a PRT mapping without a buffer (`amdgpu_vm_bo_update` with `bo` NULL: flags 0, then
/// `get_vm_pte`).
pub fn prt_flags(vm_flags: u32) -> u64 {
    vm_pte(0, vm_flags | uapi::PAGE_PRT, None)
}

/// `amdgpu_vm_pte_update_noretry_flags` (amdgpu_vm_pt.c:657-667) with this card's `noretry_flags`. Linux tests
/// GFX 11's bit names, which on GFX 12 are EXECUTABLE, the memory type's low bit and PRT: a PTB entry with all
/// three becomes VALID | SYSTEM | bit 51. Copied as it stands.
pub const fn noretry(flags: u64) -> u64 {
    if flags & NORETRY_FLAGS == NORETRY_FLAGS { (flags & !NORETRY_FLAGS) | NORETRY_FLAGS_TF } else { flags }
}

/// `amdgpu_vm_pte_update_flags` (amdgpu_vm_pt.c:675-715): the flags an update writes at `ptb` (the page-table
/// level) or a directory level. `gmc_v12_0_get_vm_pde` leaves a leaf's address as it is and `translate_further`
/// is off, so only the flags change.
pub const fn level_flags(ptb: bool, flags: u64) -> u64 {
    if !ptb {
        return flags | IS_PTE;
    }
    let f = if flags & VALID == 0 && flags & PRT == 0 { flags | EXECUTABLE | INIT_PTE_FLAGS } else { flags };
    noretry(f)
}

/// What `amdgpu_vm_pt_clear` fills a new table with (amdgpu_vm_pt.c:405-418): a directory with leaf entries that
/// are not valid, a page table with EXECUTABLE | init_pte_flags.
pub const fn clear_value(ptb: bool) -> u64 {
    if ptb { EXECUTABLE | INIT_PTE_FLAGS } else { IS_PTE }
}

/// `amdgpu_gmc_set_pte_pde`'s value (amdgpu_gmc.c:155-171).
pub const fn entry(addr: u64, flags: u64) -> u64 {
    (addr & ADDR_MASK) | flags
}

/// Why a table address cannot go into a PDE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadTable(pub u64);

/// `amdgpu_gmc_get_pde_for_bo` for a table in VRAM (amdgpu_gmc.c:113-131 with gmc_v12_0.c:485-495): the table's
/// VRAM offset counted from `vm_manager.vram_base_offset` (0 on this card), VALID. Linux's BUG_ON is an error.
pub fn pde(table_offset: u64, base_offset: u64) -> Result<(u64, u64), BadTable> {
    let addr = base_offset.wrapping_add(table_offset);
    if addr & PDE_BAD_BITS != 0 {
        return Err(BadTable(table_offset));
    }
    Ok((addr, pde_flags(Place::Vram { bus_cached: false })))
}

/// `amdgpu_gmc_pd_addr` (amdgpu_gmc.c:135-150): the page-table base a VMID is given for this root.
pub fn pd_addr(root_offset: u64, base_offset: u64) -> Result<u64, BadTable> {
    pde(root_offset, base_offset).map(|(a, f)| a | f)
}

/// One entry taken apart as the walker reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A pointer to the next table (directory level, IS_PTE clear, VALID).
    Table { addr: u64, system: bool, snooped: bool },
    /// A page, or a huge leaf on a directory level.
    Page { addr: u64, flags: u64, frag: u32 },
    /// A PRT range: reads give zero, writes are dropped.
    Prt { frag: u32 },
    /// No translation.
    Invalid,
}

/// Why an entry does not decode: bits Linux never writes on this card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reserved(pub u64);

/// The flag bits Linux may write into a valid page entry of this card.
const PAGE_KNOWN: u64 = VALID | SYSTEM | SNOOPED | TMZ | EXECUTABLE | READABLE | WRITEABLE | FRAG_MASK | MTYPE_MASK | DCC | IS_PTE | ADDR_MASK;

/// Decode an entry of a page table (`ptb`) or of a directory level.
pub fn decode(e: u64, ptb: bool) -> Result<Entry, Reserved> {
    let leaf = ptb || e & IS_PTE != 0;
    let frag = ((e & FRAG_MASK) >> FRAG_SHIFT) as u32;
    if !leaf {
        if e & VALID == 0 {
            return Ok(Entry::Invalid);
        }
        // A link: address 47:6, C, SYSTEM, VALID; nothing in 5:3 or above 47 (no BFS: translate_further is off).
        if e & !(0x0000_FFFF_FFFF_FFC0 | SNOOPED | SYSTEM | VALID) != 0 {
            return Err(Reserved(e));
        }
        return Ok(Entry::Table { addr: e & 0x0000_FFFF_FFFF_FFC0, system: e & SYSTEM != 0, snooped: e & SNOOPED != 0 });
    }
    if e & VALID == 0 {
        if e & PRT != 0 {
            return Ok(Entry::Prt { frag });
        }
        return Ok(Entry::Invalid);
    }
    if e & !PAGE_KNOWN != 0 || (e & SNOOPED != 0 && e & SYSTEM == 0) {
        return Err(Reserved(e));
    }
    Ok(Entry::Page { addr: e & ADDR_MASK, flags: e & !ADDR_MASK, frag })
}
