//! Wave 46 (DU): the DMUB's registers the stage `dmub` reaches, as BAR5 bytes placed by the card's own DMU bases
//! (`dcn401-regs`, base 2). Its own table and not `dcnmap::DcnMap`: the read-only look refuses the DMUB's mailboxes
//! by name, and the stage writes exactly those (`dmub_dcn401_reset`, `_setup_mailbox`, `_setup_out_mailbox`,
//! `_setup_outbox0`, dmub_dcn401.c:69-125, :264-290, :405-410).

use crate::gpucore::disc::Discovery;
use alloc::vec::Vec;
use dcn401_regs::{Reg, dcn_4_1_0 as d};
use rdna4_core::ipfacts::hw;

/// The five windows the driver sets up (`dmub_dcn401_setup_windows`, :208-262): CW3 to CW6 with an offset pair and a
/// DMUB address, REGION5 and REGION6 with an offset pair only.
pub const TOPS: [Reg; 6] = [d::DMCUB_REGION3_CW2_TOP_ADDRESS, d::DMCUB_REGION3_CW3_TOP_ADDRESS, d::DMCUB_REGION3_CW4_TOP_ADDRESS, d::DMCUB_REGION3_CW5_TOP_ADDRESS, d::DMCUB_REGION3_CW6_TOP_ADDRESS, d::DMCUB_REGION3_CW7_TOP_ADDRESS];
pub const CW: [[Reg; 3]; 4] = [
    [d::DMCUB_REGION3_CW3_OFFSET, d::DMCUB_REGION3_CW3_OFFSET_HIGH, d::DMCUB_REGION3_CW3_BASE_ADDRESS],
    [d::DMCUB_REGION3_CW4_OFFSET, d::DMCUB_REGION3_CW4_OFFSET_HIGH, d::DMCUB_REGION3_CW4_BASE_ADDRESS],
    [d::DMCUB_REGION3_CW5_OFFSET, d::DMCUB_REGION3_CW5_OFFSET_HIGH, d::DMCUB_REGION3_CW5_BASE_ADDRESS],
    [d::DMCUB_REGION3_CW6_OFFSET, d::DMCUB_REGION3_CW6_OFFSET_HIGH, d::DMCUB_REGION3_CW6_BASE_ADDRESS],
];
pub const REGION5: [Reg; 3] = [d::DMCUB_REGION5_OFFSET, d::DMCUB_REGION5_OFFSET_HIGH, d::DMCUB_REGION5_TOP_ADDRESS];
pub const REGION6: [Reg; 3] = [d::DMCUB_REGION6_OFFSET, d::DMCUB_REGION6_OFFSET_HIGH, d::DMCUB_REGION6_TOP_ADDRESS];
/// The windows' address fields: 29 bits (`DMCUB_REGION3_CW*_TOP_ADDRESS`, `DMCUB_REGION*_TOP_ADDRESS`).
pub const TOP_MASK: u32 = 0x1fff_ffff;
/// The windows' enable bit in the same registers.
pub const TOP_ENABLE: u32 = 1 << 31;
/// The reset's pointers in its order (:117-123).
pub const POINTERS: [Reg; 6] = [d::DMCUB_INBOX1_RPTR, d::DMCUB_INBOX1_WPTR, d::DMCUB_OUTBOX1_RPTR, d::DMCUB_OUTBOX1_WPTR, d::DMCUB_OUTBOX0_RPTR, d::DMCUB_OUTBOX0_WPTR];
/// (base, size) of the three mailboxes, in the order `dmub_srv_hw_init` sets them up (dmub_srv.c:921-927).
pub const OUTBOX0: [Reg; 2] = [d::DMCUB_OUTBOX0_BASE_ADDRESS, d::DMCUB_OUTBOX0_SIZE];
pub const INBOX1: [Reg; 2] = [d::DMCUB_INBOX1_BASE_ADDRESS, d::DMCUB_INBOX1_SIZE];
pub const OUTBOX1: [Reg; 2] = [d::DMCUB_OUTBOX1_BASE_ADDRESS, d::DMCUB_OUTBOX1_SIZE];
pub const SINGLES: [Reg; 7] = [d::DMCUB_SCRATCH0, d::DMCUB_GPINT_DATAIN1, d::HOST_INTERRUPT_CSR, d::DMCUB_SCRATCH14, d::MMHUBBUB_SOFT_RESET, d::DMCUB_SCRATCH15, d::DMCUB_CNTL];

/// Every register the stage writes: Linux's 44 of the section.
pub fn written() -> Vec<Reg> {
    let mut v: Vec<Reg> = TOPS.to_vec();
    v.extend(CW.iter().flatten());
    v.extend(REGION5.iter().chain(&REGION6).chain(&POINTERS).chain(&OUTBOX0).chain(&INBOX1).chain(&OUTBOX1).chain(&SINGLES));
    v.push(d::DMCUB_CNTL2);
    v
}

/// The stage's registers with their BAR5 bytes, placed once by the card's DMU bases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmubRegs {
    table: Vec<(Reg, u32)>,
}

impl DmubRegs {
    /// `None` when the table has no display or a register of the stage would lie past BAR5.
    pub fn from(disc: &Discovery) -> Option<DmubRegs> {
        let bases = &disc.find(hw::DMU, 0)?.bases;
        let table = written().into_iter().chain([d::CC_DC_PIPE_DIS]).map(|r| Some((r, r.bar5_byte(bases)?))).collect::<Option<Vec<_>>>()?;
        Some(DmubRegs { table })
    }

    /// The register's BAR5 byte; `None` for a register the stage does not reach.
    pub fn byte(&self, r: Reg) -> Option<u32> {
        self.table.iter().find(|(x, _)| *x == r).map(|(_, b)| *b)
    }

    /// The guard's list: the 44 registers' bytes (CC_DC_PIPE_DIS, the table's last, is only read).
    pub fn bytes(&self) -> Vec<u32> {
        self.table[..self.table.len() - 1].iter().map(|(_, b)| *b).collect()
    }

    /// The register at a BAR5 byte, of those the stage reaches.
    pub fn reg_at(&self, byte: u32) -> Option<Reg> {
        self.table.iter().find(|(_, b)| *b == byte).map(|(r, _)| *r)
    }
}
