//! Wave 58 (DS): the hub's watermarks and arbitration of kwin's final mode, as DC writes them before it allows the
//! memory's p-state switching (`dcn401_optimize_bandwidth`, hwss/dcn401/dcn401_hwseq.c:1472-1510: program_watermarks,
//! program_arbiter, program_compbuf_segments with safe_to_lower; `H:` hubbub/dcn401/dcn401_hubbub.c). The burst is
//! the trace's (`linuxseq/dcn/dal-mode.txt`, part `hub`), never recomputed: its values are dml2's for that mode.
//!
//! A watermark is one REG_SET (the whole register, H:67-453). The tail is five REG_UPDATEs, a read and a write of
//! the same register: Linux changes only its fields there and keeps the rest as read, so the write here is the
//! card's read with exactly those fields set to the trace's (`UPDATED`): the self-refresh force bits
//! (`hubbub1_allow_self_refresh_control`, hubbub/dcn10/dcn10_hubbub.c:91-102), the USR retraining force bits
//! (`hubbub32_force_usr_retraining_allow`, dcn32_hubbub.c:746-758), the p-state stall threshold and bit 5 of
//! HW_DEBUG (`dcn401_program_arbiter`, H:1197-1227), the compressed buffer's size (`dcn401_program_compbuf_segments`,
//! H:1156-1173).

use super::dcnfix::{self, Line};
use alloc::string::String;
use alloc::vec::Vec;
use dcn401_regs::dcn_4_1_0::f;

/// (register, the bits Linux's REG_UPDATE writes in it).
pub const UPDATED: [(&str, u32); 5] = [
    ("DCHUBBUB_ARB_DRAM_STATE_CNTL", f::DCHUBBUB_ARB_DRAM_STATE_CNTL__DCHUBBUB_ARB_ALLOW_SELF_REFRESH_FORCE_VALUE.mask | f::DCHUBBUB_ARB_DRAM_STATE_CNTL__DCHUBBUB_ARB_ALLOW_SELF_REFRESH_FORCE_ENABLE.mask),
    ("DCHUBBUB_ARB_USR_RETRAINING_CNTL", f::DCHUBBUB_ARB_USR_RETRAINING_CNTL__DCHUBBUB_ARB_ALLOW_USR_RETRAINING_FORCE_VALUE.mask | f::DCHUBBUB_ARB_USR_RETRAINING_CNTL__DCHUBBUB_ARB_ALLOW_USR_RETRAINING_FORCE_ENABLE.mask),
    ("DCHUBBUB_TIMEOUT_DETECTION_CTRL2", f::DCHUBBUB_TIMEOUT_DETECTION_CTRL2__DCHUBBUB_TIMEOUT_PSTATE_STALL_THRESHOLD.mask),
    // HW_DEBUG's bit 5 (`allow_sdpif_rate_limit_when_cstate_req`): the field's other bits are written as read.
    ("DCHUBBUB_CTRL_STATUS", 1 << (5 + f::DCHUBBUB_CTRL_STATUS__DCHUBBUB_HW_DEBUG.shift)),
    ("DCHUBBUB_COMPBUF_CTRL", f::DCHUBBUB_COMPBUF_CTRL__COMPBUF_SIZE.mask),
];

/// The bits a write of `name` changes after its read, or None for a register written whole.
pub fn updated(name: &str) -> Option<u32> {
    UPDATED.iter().find(|(n, _)| *n == name).map(|(_, m)| *m)
}

/// Linux's write of an updated register after the card's read `read`, with the trace's field values `trace`.
pub const fn update(read: u32, trace: u32, mask: u32) -> u32 {
    (read & !mask) | (trace & mask)
}

/// The burst in Linux's order, checked: every read is of a register a following line writes (a REG_UPDATE; Linux
/// reads DCHUBBUB_CTRL_STATUS twice, a REG_GET of HW_DEBUG before it, so a read may stand twice), every write of a
/// watermark comes without a read, and only DCHUBBUB registers appear.
pub fn burst() -> Result<Vec<Line<'static>>, String> {
    let lines: Vec<Line> = dcnfix::part(super::dalmode::MODE, "hub")?.filter_map(dcnfix::rw).collect();
    if lines.is_empty() {
        return Err(String::from("dal-mode.txt's hub part is empty"));
    }
    for (i, l) in lines.iter().enumerate() {
        if !l.name.starts_with("DCHUBBUB_") {
            return Err(alloc::format!("{} is no register of the hub", l.name));
        }
        let rmw = updated(l.name).is_some();
        let paired = if l.write {
            i > 0 && !lines[i - 1].write && lines[i - 1].byte == l.byte
        } else {
            lines.get(i + 1).is_some_and(|n| n.byte == l.byte && (n.write || lines.get(i + 2).is_some_and(|m| m.write && m.byte == l.byte)))
        };
        if rmw != paired {
            return Err(alloc::format!("{}: a read-modify-write of the hub that is not one of Linux's REG_UPDATEs, or one without its read", l.name));
        }
    }
    Ok(lines)
}
