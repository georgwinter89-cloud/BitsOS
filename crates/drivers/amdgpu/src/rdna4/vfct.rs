//! Wave 46 (DU): the card's VBIOS image as Linux fetches it on this board, from the firmware's ACPI table VFCT
//! (`amdgpu_acpi_vfct_bios`, amdgpu_bios.c:420-476; the dmesg of 18.11. says "Fetched VBIOS from VFCT"), and
//! Linux's check that it is an ATOM BIOS (`check_atom_bios`, amdgpu_bios.c:51-86). The DMUB's start copies it into
//! its window 3 (amdgpu_dm_dmub.c:217-218). Pure: the table's bytes in, the image's range out. On the card the table
//! comes from the boot's ACPI tables (`livevbios`), on the fake from `fakefiles::Stick`, both through the stage's
//! file source under `PATH`.

use crate::gpucore::ucode::{le16, le32};
use core::ops::Range;

/// The name under which a stage's file source hands out the whole VFCT table.
pub const PATH: &str = "acpi:VFCT";

/// `sizeof(UEFI_ACPI_VFCT)` and `VBIOSImageOffset` in it; `sizeof(VFCT_IMAGE_HEADER)` (atombios.h:9265-9290).
const TABLE_HEAD: usize = 0x4C;
const IMAGE_OFFSET_AT: usize = 0x34;
const IMAGE_HEAD: usize = 0x1C;

/// The card as Linux matches it (`amdgpu_acpi_vfct_match`, amdgpu_bios.c:396-418).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ident {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub vendor: u16,
    pub device: u16,
}

/// Why no image is taken: Linux's own "skipping" reasons, and the ATOM check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    /// Shorter than `UEFI_ACPI_VFCT` ("too short #1").
    Short(usize),
    /// An image's header runs past the table ("image header truncated"), at this offset.
    HeaderCut(usize),
    /// An image runs past the table ("image truncated"): (offset, length).
    ImageCut(usize, u32),
    /// No image for this card ("too short #2").
    NoMatch,
    /// The image is no ATOM BIOS (`check_atom_bios`): its length.
    NotAtom(u32),
}

/// The image Linux takes, and whether the bus number differed (Linux matches by identity then and says so).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub image: Range<usize>,
    pub other_bus: Option<u8>,
}

/// The walk of `amdgpu_acpi_vfct_bios`: images one after the other from `VBIOSImageOffset`, the first with a length
/// that matches the card is the one, its bytes then held to `check_atom_bios`.
pub fn find(table: &[u8], me: Ident) -> Result<Found, Bad> {
    let size = table.len();
    if size < TABLE_HEAD {
        return Err(Bad::Short(size));
    }
    let mut at = le32(table, IMAGE_OFFSET_AT).ok_or(Bad::Short(size))? as usize;
    while at < size {
        let head = at;
        at = at.checked_add(IMAGE_HEAD).filter(|e| *e <= size).ok_or(Bad::HeaderCut(head))?;
        // Every field below lies in the header just checked to be whole: a `None` is a cut header all the same.
        let w32 = |o: usize| le32(table, head + o).ok_or(Bad::HeaderCut(head));
        let w16 = |o: usize| le16(table, head + o).ok_or(Bad::HeaderCut(head));
        let len = w32(0x18)?;
        at = at.checked_add(len as usize).filter(|e| *e <= size).ok_or(Bad::ImageCut(head, len))?;
        let (bus, slot, func) = (w32(0)?, w32(4)?, w32(8)?);
        let same = w16(0xC)? == me.vendor && w16(0xE)? == me.device && slot == u32::from(me.slot) && func == u32::from(me.func);
        if len != 0 && same {
            let image = head + IMAGE_HEAD..at;
            if !atom(&table[image.clone()]) {
                return Err(Bad::NotAtom(len));
            }
            let other_bus = (bus != u32::from(me.bus)).then_some(bus as u8);
            return Ok(Found { image, other_bus });
        }
    }
    Err(Bad::NoMatch)
}

/// `check_atom_bios`: at least 0x49 bytes, the ROM signature 0x55 0xAA, a BIOS header place at 0x48, and "ATOM"
/// (or "MOTA") 4 bytes into that header.
pub fn atom(bios: &[u8]) -> bool {
    if bios.len() < 0x49 || bios[0] != 0x55 || bios[1] != 0xAA {
        return false;
    }
    // Linux reads byte 0x49 although it checked only 0x49 bytes; a 0x49-byte image has no header beyond it anyway.
    let start = usize::from(bios[0x48]) | usize::from(*bios.get(0x49).unwrap_or(&0)) << 8;
    if start == 0 || bios.len() < start + 4 {
        return false;
    }
    matches!(bios.get(start + 4..start + 8), Some(b"ATOM") | Some(b"MOTA"))
}
