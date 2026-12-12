//! Wave 46 (DF): the registers of the RX 9070 XT's flip, placed by the card's DMU bases (`dcnmap::DcnMap`, from the
//! generated instances, never a stride), and the flip's two lists for the pipes the firmware lit: what it writes,
//! exactly the registers of the W lines of kwin's flip (`linuxseq/dcn/flip.txt`) on those pipes, and what it reads
//! (those, the in-use address, the position, the frame counter and the CRC's result). The take-over's `dcnmap` stays
//! as it was: its arrays are the take-over's reads, which its own tests enumerate.

use super::dcnmap::{DcnMap, inst as i};
use alloc::vec::Vec;
use dcn401_regs::{Reg, dcn_4_1_0 as d};

/// The OTG registers of the flip that the take-over does not read.
pub mod inst {
    use super::{Reg, d};
    pub const GLOBAL_CONTROL2: [Reg; 4] = [d::OTG0_OTG_GLOBAL_CONTROL2, d::OTG1_OTG_GLOBAL_CONTROL2, d::OTG2_OTG_GLOBAL_CONTROL2, d::OTG3_OTG_GLOBAL_CONTROL2];
    pub const TRIGA_MANUAL_TRIG: [Reg; 4] = [d::OTG0_OTG_TRIGA_MANUAL_TRIG, d::OTG1_OTG_TRIGA_MANUAL_TRIG, d::OTG2_OTG_TRIGA_MANUAL_TRIG, d::OTG3_OTG_TRIGA_MANUAL_TRIG];
    pub const STATUS_POSITION: [Reg; 4] = [d::OTG0_OTG_STATUS_POSITION, d::OTG1_OTG_STATUS_POSITION, d::OTG2_OTG_STATUS_POSITION, d::OTG3_OTG_STATUS_POSITION];
    pub const STATUS_FRAME_COUNT: [Reg; 4] = [d::OTG0_OTG_STATUS_FRAME_COUNT, d::OTG1_OTG_STATUS_FRAME_COUNT, d::OTG2_OTG_STATUS_FRAME_COUNT, d::OTG3_OTG_STATUS_FRAME_COUNT];
    pub const CRC_CNTL: [Reg; 4] = [d::OTG0_OTG_CRC_CNTL, d::OTG1_OTG_CRC_CNTL, d::OTG2_OTG_CRC_CNTL, d::OTG3_OTG_CRC_CNTL];
    pub const CRC0_DATA_RG: [Reg; 4] = [d::OTG0_OTG_CRC0_DATA_RG, d::OTG1_OTG_CRC0_DATA_RG, d::OTG2_OTG_CRC0_DATA_RG, d::OTG3_OTG_CRC0_DATA_RG];
    pub const CRC0_DATA_B: [Reg; 4] = [d::OTG0_OTG_CRC0_DATA_B, d::OTG1_OTG_CRC0_DATA_B, d::OTG2_OTG_CRC0_DATA_B, d::OTG3_OTG_CRC0_DATA_B];
}

/// One OTG's flip registers as BAR5 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OtgAt {
    pub control2: u32,
    pub lock: u32,
    pub trigger: u32,
    pub position: u32,
    pub frame_count: u32,
    pub crc_cntl: u32,
    pub crc_rg: u32,
    pub crc_b: u32,
}

/// One HUBP's flip registers as BAR5 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HubpAt {
    pub flip2: u32,
    pub flip: u32,
    pub vmid: u32,
    pub surface: u32,
    pub addr_high: u32,
    pub addr: u32,
    pub inuse: u32,
    pub inuse_high: u32,
}

/// DCN 4.0.1's OTG and HUBP instances (the generated tables' four of each).
pub const OTGS: usize = 4;
pub const HUBPS: usize = 4;

/// Every instance's flip registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlipMap {
    pub otg: [OtgAt; OTGS],
    pub hubp: [HubpAt; HUBPS],
}

impl FlipMap {
    /// None when one of the registers has no place in BAR5 (a table without the display's bases).
    pub fn new(map: &DcnMap) -> Option<FlipMap> {
        let mut otg = [OtgAt { control2: 0, lock: 0, trigger: 0, position: 0, frame_count: 0, crc_cntl: 0, crc_rg: 0, crc_b: 0 }; OTGS];
        let mut hubp = [HubpAt { flip2: 0, flip: 0, vmid: 0, surface: 0, addr_high: 0, addr: 0, inuse: 0, inuse_high: 0 }; HUBPS];
        for k in 0..OTGS {
            let b = |r: [Reg; 4]| map.byte(r[k]);
            otg[k] = OtgAt {
                control2: b(inst::GLOBAL_CONTROL2)?,
                lock: b(i::OTG_LOCK)?,
                trigger: b(inst::TRIGA_MANUAL_TRIG)?,
                position: b(inst::STATUS_POSITION)?,
                frame_count: b(inst::STATUS_FRAME_COUNT)?,
                crc_cntl: b(inst::CRC_CNTL)?,
                crc_rg: b(inst::CRC0_DATA_RG)?,
                crc_b: b(inst::CRC0_DATA_B)?,
            };
            hubp[k] = HubpAt {
                flip2: b(i::FLIP_CONTROL2)?,
                flip: b(i::FLIP_CONTROL)?,
                vmid: b(i::VMID)?,
                surface: b(i::SURFACE_CONTROL)?,
                addr_high: b(i::ADDRESS_HIGH)?,
                addr: b(i::ADDRESS)?,
                inuse: b(i::INUSE)?,
                inuse_high: b(i::INUSE_HIGH)?,
            };
        }
        Some(FlipMap { otg, hubp })
    }

    /// OTG `k`'s registers (the callers pass an OTG the take-over found, below `OTGS`).
    pub fn otg_at(&self, k: u32) -> &OtgAt {
        &self.otg[k as usize % OTGS]
    }

    pub fn hubp_at(&self, p: u8) -> &HubpAt {
        &self.hubp[usize::from(p) % HUBPS]
    }

    /// The lists of the flip on OTG `otg` with the HUBPs `hubps` (the take-over's `FlipTarget`).
    pub fn lists(&self, otg: u8, hubps: [bool; HUBPS]) -> Lists {
        let o = *self.otg_at(u32::from(otg));
        let lit = (0..HUBPS).filter(|p| hubps[*p]).map(|p| self.hubp[p]);
        let mut writes: Vec<u32> = [o.control2, o.lock, o.trigger].into();
        let mut reads: Vec<u32> = [o.control2, o.lock, o.position, o.frame_count, o.crc_cntl, o.crc_rg, o.crc_b].into();
        for h in lit {
            writes.extend([h.flip2, h.flip, h.vmid, h.surface, h.addr_high, h.addr]);
            reads.extend([h.flip2, h.flip, h.vmid, h.surface, h.inuse, h.inuse_high]);
        }
        writes.sort_unstable();
        reads.sort_unstable();
        Lists { writes, reads }
    }
}

/// The BAR5 bytes the flip may write and read, sorted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lists {
    pub writes: Vec<u32>,
    pub reads: Vec<u32>,
}
