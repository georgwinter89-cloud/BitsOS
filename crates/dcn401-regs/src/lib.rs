//! Register map of the RX 9070 XT's display (DMU 4.1.0, which Linux 7.3.1's DC runs as DCN 4.0.1) as Linux's
//! `asic_reg/dcn/dcn_4_1_0_offset.h` and `_sh_mask.h` name it (plan/spec/gpu-rdna4.md piece 16).
//!
//! Everything under `generated/` is produced by `host/gen/dcn401`; regenerate instead of editing. A register is a
//! dword offset below one of DMU's discovery bases (`base_idx`), so its place in BAR5 comes from the card's own
//! table (`Reg::dword`), never from a number in code. The types are `rdna4-regs`' (the same generator's form). This
//! crate only names addresses; it never touches hardware. The kernel links only the constants a module names.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

#[rustfmt::skip]
#[allow(non_upper_case_globals)]
mod generated;
pub use generated::*;

/// BAR5 of the card: 512 KiB of registers. Past it lie only the display's audio controller registers (Azalia).
pub const BAR5_DWORDS: u32 = (512 << 10) / 4;

/// A memory-mapped register: dword `offset` below discovery base `base_idx` of its IP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reg {
    pub name: &'static str,
    pub base_idx: u8,
    pub offset: u32,
}

impl Reg {
    pub const fn new(name: &'static str, base_idx: u8, offset: u32) -> Reg {
        Reg { name, base_idx, offset }
    }

    /// The dword in the card's register space, from the IP's bases as its discovery table lists them.
    pub fn dword(&self, bases: &[u32]) -> Option<u32> {
        bases.get(usize::from(self.base_idx))?.checked_add(self.offset)
    }

    /// The byte in BAR5; None when the base is missing or the register lies past BAR5.
    pub fn bar5_byte(&self, bases: &[u32]) -> Option<u32> {
        self.dword(bases).filter(|&d| d < BAR5_DWORDS).map(|d| d * 4)
    }
}

/// An indirect register: the index written to its block's index register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ix {
    pub name: &'static str,
    pub index: u32,
}

impl Ix {
    pub const fn new(name: &'static str, index: u32) -> Ix {
        Ix { name, index }
    }
}

/// A register in PCI configuration space (byte offset).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cfg {
    pub name: &'static str,
    pub offset: u32,
}

impl Cfg {
    pub const fn new(name: &'static str, offset: u32) -> Cfg {
        Cfg { name, offset }
    }
}

/// A bit field of a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub shift: u8,
    pub mask: u32,
}

impl Field {
    pub const fn new(shift: u8, mask: u32) -> Field {
        Field { shift, mask }
    }
    pub const fn get(&self, reg: u32) -> u32 {
        (reg & self.mask) >> self.shift
    }
    /// `reg` with the field set to `value` (bits of `value` past the field are dropped).
    pub const fn put(&self, reg: u32, value: u32) -> u32 {
        (reg & !self.mask) | ((value << self.shift) & self.mask)
    }
}

/// A block's register by its Linux name (without `reg`).
pub fn by_name(block: &str, name: &str) -> Option<Reg> {
    BLOCKS.iter().find(|(b, _)| *b == block)?.1.iter().copied().find(|r| r.name == name)
}

#[cfg(test)]
mod tests;
