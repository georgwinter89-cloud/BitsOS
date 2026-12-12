//! Wave 46 (IN fix): what the fake DMUB checks at its release beyond "every register written": the DMUB's side of
//! each window, mailbox and boot option as Linux's `dmub_srv_hw_init` (dmub_srv.c:877-927) sets them for the file
//! the secure processor loaded. The sizes come from that file's meta (found here by its magic alone, not through
//! the stage's parser) and Linux's own constants, so a stage that wrote a smaller window, swapped two windows of one
//! size or moved a mailbox is refused even where the trace's address rules let a place vary.

use super::dmubregs::{CW, INBOX1, OUTBOX0, OUTBOX1, REGION5, REGION6, TOP_ENABLE as ENABLE, TOP_MASK, TOPS};
use super::fakemodel::Model;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use dcn401_regs::Reg;
use dcn401_regs::dcn_4_1_0::{self as d, f};

/// `DMUB_CW3_BASE` .. `DMUB_CW6_BASE`, `DMUB_REGION5_BASE` (dmub_srv.c:83-88), `TRACE_BUFFER_ENTRY_OFFSET`
/// (dmub_cmd.h:163), `DMUB_RB_SIZE` (dmub_cmd.h:1818-1828: 64 bytes times 128 entries).
const CW_BASE: [u32; 4] = [0x6300_0000, 0x6400_0000, 0x6500_0000, 0x6600_0000];
const REGION5_BASE: u32 = 0xA000_0000;
const TRACE_ENTRY: u32 = 16;
const RB: u32 = 64 * 128;
/// Linux's defaults without a meta (`DMUB_FW_STATE_SIZE`, `DMUB_TRACE_BUFFER_SIZE`, dmub_srv.c:66-67) and the
/// least shared state (`DMUB_FW_HEADER_SHARED_STATE_SIZE`: six blocks of 256 bytes, dmub_cmd.h:1392).
const DEFAULTS: Meta = Meta { fw_region: 64 << 10, trace: 64 << 10, shared: 6 * 256 };
const MAGIC: u32 = 0x444D_5542;

/// The meta's three sizes (`dmub_fw_meta_info`: magic, fw_region_size, trace_buffer_size, fw_version, dal_fw,
/// shared_state_size, dmub_cmd.h).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meta {
    pub fw_region: u32,
    pub trace: u32,
    pub shared: u32,
}

impl Meta {
    /// The first meta block in `image`, Linux's defaults without one.
    pub fn of(image: &[u8]) -> Meta {
        let word = |at: usize| crate::gpucore::ucode::le32(image, at);
        match image.windows(4).position(|w| w == MAGIC.to_le_bytes()) {
            Some(at) => match (word(at + 4), word(at + 8), word(at + 20)) {
                (Some(fw_region), Some(trace), Some(shared)) => Meta { fw_region, trace, shared },
                _ => DEFAULTS,
            },
            None => DEFAULTS,
        }
    }
}

fn a64(v: u32) -> u32 {
    v.next_multiple_of(64)
}

impl Model {
    fn dv(&self, r: Reg) -> u32 {
        self.dmub.regs.byte(r).and_then(|b| self.dmub.vals.get(&b)).copied().unwrap_or(0)
    }

    /// Why the DMUB's values are not Linux's for the loaded file; None when they are.
    pub(super) fn dmub_values_wrong(&self) -> Option<String> {
        let m = self.dmub.meta;
        let shared = a64(m.shared.max(DEFAULTS.shared));
        // (register, Linux's value): the windows' DMUB addresses and tops, the regions, the mailboxes, the boot options.
        let sizes = [a64(self.dmub.vbios.len() as u32), 2 * RB, a64(m.trace), a64(m.fw_region)];
        let mut want: Vec<(Reg, u32)> = Vec::new();
        for (i, [_, _, base]) in CW.into_iter().enumerate() {
            want.push((base, CW_BASE[i]));
            want.push((TOPS[i + 1], ((CW_BASE[i] + sizes[i]) & TOP_MASK) | ENABLE));
        }
        want.extend([
            (REGION5[2], ((sizes[2] - 1) & TOP_MASK) | ENABLE),
            (REGION6[2], ((shared - 1) & TOP_MASK) | ENABLE),
            (OUTBOX0[0], REGION5_BASE + TRACE_ENTRY),
            (OUTBOX0[1], sizes[2] - TRACE_ENTRY),
            (INBOX1[0], CW_BASE[1]),
            (INBOX1[1], RB),
            (OUTBOX1[0], CW_BASE[1] + RB),
            (OUTBOX1[1], RB),
            (d::DMCUB_SCRATCH14, 0),
            (d::DMCUB_SCRATCH15, 0),
        ]);
        if let Some((r, v)) = want.iter().find(|(r, v)| self.dv(*r) != *v) {
            return Some(format!("{} {:#010x}, Linux's {v:#010x} for the loaded file (dmub_srv.c:877-927)", r.name, self.dv(*r)));
        }
        // REGION5 is the trace buffer's own window (dmub_dcn401_setup_windows, :208-262).
        if (self.dv(REGION5[0]), self.dv(REGION5[1])) != (self.dv(CW[2][0]), self.dv(CW[2][1])) {
            return Some(String::from("REGION5 is not over CW5's memory, the trace buffer"));
        }
        // No two windows share VRAM (each is its own range of `dmub_srv_calc_regions_for_memory_type`).
        let at = |lo: Reg, hi: Reg| u64::from(self.dv(lo)) | u64::from(self.dv(hi)) << 32;
        let mut ranges: Vec<(u64, u64)> = CW.iter().zip(sizes).map(|(c, s)| (at(c[0], c[1]), u64::from(s))).collect();
        ranges.push((at(REGION6[0], REGION6[1]), u64::from(shared)));
        ranges.sort_unstable();
        if ranges.windows(2).any(|w| w[0].0 + w[0].1 > w[1].0) {
            return Some(format!("two of the DMUB's windows overlap in VRAM: {ranges:x?}"));
        }
        // Both mailbox interrupts on (`_enable_reg_inbox0_rsp_int`, `_outbox0_rdy_int`, :646, :675).
        let ints = f::HOST_INTERRUPT_CSR__HOST_REG_INBOX0_RSP_INT_EN.mask | f::HOST_INTERRUPT_CSR__HOST_REG_OUTBOX0_RDY_INT_EN.mask;
        if self.dv(d::HOST_INTERRUPT_CSR) & ints != ints {
            return Some(String::from("HOST_INTERRUPT_CSR without both of Linux's interrupt enables"));
        }
        None
    }
}
