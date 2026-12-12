//! Wave 58 (DS): the fake card's face for the display's word to the power controller: the PMFW's side of the
//! display's mailbox (C2PMSG_74 message, 51 argument, 52 answer) and the hub's watermark registers.
//!
//! The mailbox answers as the PMFW answered Linux (`linuxseq/dcn/dal-init.txt`, `dal-mode.txt`): the VBIOS's 0x1
//! left in the answer register, a message only after 0 into the answer register and its argument, the answer
//! after `answer_after` reads of 0, the trace's answer and value for the trace's message and argument; the
//! hard minimums' status 0x7c4 (UCLK's bit 2 still pending, 0x7c0, `pending` times after each Active/IdleUclkFclk);
//! the watermark table read out of VRAM (inside VRAM, outside the picture, page aligned, after an HDP flush) and
//! held to Linux's 112 bytes. A message or argument the trace does not hold is answered Failed and kept in
//! `refused`, so an invented argument fails a test. Like a PMFW that holds to Linux's order: SetUclkPstateAllow 1 is
//! refused (0xFD, a prerequisite) unless the hub's registers hold the burst's values. Knobs: no answer ever
//! (`silent`), every answer one code (`hostile`), a hub write the card does not take (`hub_refuse_at`).
//!
//! Two of these rules are the fake's own, no Linux source's (row `dal-wm-addr`): that the PMFW reads the table
//! from a VRAM MC address at all (Linux handed it GART memory, 0x2d2000) and that it refuses the allow without the
//! watermarks. A real PMFW that takes the address but reads nothing there still answers OK: no test here can see that.
//!
//! The hub's registers start as the firmware left them (dal-mode.txt, part `firmware`: the trace's first reads)
//! and take writes of the burst's registers only; every other display write stays refused (`fakehw`).

use super::dcnfix;
use super::fakemodel::{MC_BASE, Model};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use rdna4_core::dalsmc::{self, msg};

pub struct FakeDal {
    bytes: (u32, u32, u32),
    pub answer: u32,
    pub arg: u32,
    cleared: bool,
    argued: bool,
    /// Reads of the answer register left before the answer of the message in flight, and that answer.
    left: u32,
    due: Option<u32>,
    /// The trace's (message, argument) -> (answer, value).
    pub answers: BTreeMap<(u16, u32), (u32, Option<u32>)>,
    /// The table's address as SetDalDramAddrHigh and Low named it.
    hi: Option<u32>,
    lo: Option<u32>,
    pending_left: u32,
    /// The hub's registers by BAR5 byte, and what the burst puts there: (byte, value, the bits Linux sets).
    pub hub: BTreeMap<u32, u32>,
    burst: Vec<(u32, u32, u32)>,
    pub hub_writes: Vec<(u32, u32)>,
    /// (message, argument, answer) of every message that reached the PMFW.
    pub messages: Vec<(u16, u32, u32)>,
    pub refused: Vec<String>,
    /// Knobs.
    pub answer_after: u32,
    pub pending: u32,
    pub silent: bool,
    pub hostile: Option<u32>,
    /// The burst's write with this index (0 the first) is not taken.
    pub hub_refuse_at: Option<usize>,
}

impl FakeDal {
    pub fn new(regs: &super::regs14::Regs14) -> FakeDal {
        let mut answers = BTreeMap::new();
        let init = super::dalseq::INIT;
        let mode = super::dalmode::MODE;
        for (text, part) in [(init, "init_clocks"), (init, "wm_table"), (mode, "prepare"), (mode, "optimize")] {
            for m in dcnfix::part(text, part).expect("the display fixtures have their parts").filter_map(dcnfix::msg) {
                answers.entry((m.msg, m.arg)).or_insert((m.answer, m.value));
            }
        }
        let hub = dcnfix::part(mode, "firmware").expect("dal-mode.txt has its firmware part").filter_map(dcnfix::rw).map(|l| (l.byte, l.value)).collect();
        let burst = super::dalwm::burst().expect("dal-mode.txt has its burst").into_iter().filter(|l| l.write).map(|l| (l.byte, l.value, super::dalwm::updated(l.name).unwrap_or(u32::MAX))).collect();
        FakeDal {
            bytes: (regs.dal_message, regs.dal_argument, regs.dal_answer),
            answer: 1,
            arg: 0,
            cleared: false,
            argued: false,
            left: 0,
            due: None,
            answers,
            hi: None,
            lo: None,
            pending_left: 0,
            hub,
            burst,
            hub_writes: Vec::new(),
            messages: Vec::new(),
            refused: Vec::new(),
            answer_after: 1,
            pending: 0,
            silent: false,
            hostile: None,
            hub_refuse_at: None,
        }
    }

    /// The hub holds the burst's values in the bits Linux sets.
    pub fn watermarks_in_place(&self) -> bool {
        self.burst.iter().all(|(b, v, mask)| self.hub.get(b).is_some_and(|h| h & mask == v & mask))
    }
}

impl Model {
    /// The display mailbox's and the hub's reads.
    pub(super) fn dal_read(&mut self, byte: u32) -> Option<u32> {
        let d = &mut *self.dal;
        if byte == d.bytes.2 {
            if let Some(code) = d.due {
                if d.left == 0 {
                    (d.answer, d.due) = (code, None);
                } else {
                    d.left -= 1;
                }
            }
            return Some(d.answer);
        }
        if byte == d.bytes.1 {
            return Some(d.arg);
        }
        d.hub.get(&byte).copied()
    }

    /// The display mailbox's and the hub's writes; None for any other register.
    pub(super) fn dal_write(&mut self, byte: u32, value: u32) -> Option<bool> {
        let (m, a, r) = self.dal.bytes;
        if byte == r {
            if value != 0 {
                return Some(self.dal_refuse(format!("the display mailbox's answer register written with {value:#x}")));
            }
            let d = &mut *self.dal;
            (d.answer, d.cleared, d.argued) = (0, true, false);
            return Some(true);
        }
        if byte == a {
            if !self.dal.cleared {
                return Some(self.dal_refuse(String::from("the display mailbox's argument before 0 into its answer register")));
            }
            (self.dal.arg, self.dal.argued) = (value, true);
            return Some(true);
        }
        if byte == m {
            if !(self.dal.cleared && self.dal.argued) {
                return Some(self.dal_refuse(format!("message {value:#x} before 0 into the answer register and its argument")));
            }
            let arg = self.dal.arg;
            let code = self.dal_take(value);
            let d = &mut *self.dal;
            d.messages.push((value as u16, arg, code));
            (d.cleared, d.argued) = (false, false);
            if !d.silent {
                (d.due, d.left) = (Some(d.hostile.unwrap_or(code)), d.answer_after);
            }
            return Some(true);
        }
        if self.dal.burst.iter().any(|(b, _, _)| *b == byte) {
            if self.dal.hub_refuse_at == Some(self.dal.hub_writes.len()) {
                return Some(self.dal_refuse(format!("the hub's write {} not taken", self.dal.hub_writes.len())));
            }
            self.dal.hub.insert(byte, value);
            self.dal.hub_writes.push((byte, value));
            return Some(true);
        }
        None
    }

    fn dal_refuse(&mut self, why: String) -> bool {
        self.dal.refused.push(why.clone());
        self.refuse(why)
    }

    /// The PMFW takes message `value` with the argument in the register: its answer code, the value set.
    fn dal_take(&mut self, value: u32) -> u32 {
        const OK: u32 = 1;
        const FAILED: u32 = 0xFF;
        let (m, arg) = (value as u16, self.dal.arg);
        match m {
            msg::SET_DAL_DRAM_ADDR_HIGH => {
                self.dal.hi = Some(arg);
                return OK;
            }
            msg::SET_DAL_DRAM_ADDR_LOW => {
                self.dal.lo = Some(arg);
                return OK;
            }
            msg::TRANSFER_TABLE_DRAM2SMU => return self.dal_table(arg),
            msg::RETURN_HARD_MIN_STATUS => {
                let v = if self.dal.pending_left > 0 {
                    self.dal.pending_left -= 1;
                    0x7c0
                } else {
                    0x7c4
                };
                self.dal.arg = v;
                return OK;
            }
            msg::SET_UCLK_PSTATE_ALLOW if arg == 1 && !self.dal.watermarks_in_place() => {
                self.dal_refuse(String::from("SetUclkPstateAllow 1 with the hub's watermarks not the burst's"));
                return 0xFD;
            }
            msg::ACTIVE_UCLK_FCLK | msg::IDLE_UCLK_FCLK => self.dal.pending_left = self.dal.pending,
            _ => {}
        }
        match self.dal.answers.get(&(m, arg)).copied() {
            Some((code, value)) => {
                if let Some(v) = value {
                    self.dal.arg = v;
                }
                code
            }
            None => {
                self.dal_refuse(format!("display mailbox message {m:#x} with argument {arg:#x}: not in the trace"));
                FAILED
            }
        }
    }

    /// TransferTableDram2Smu: the table at the address named, Linux's bytes, seen by the card (HDP flushed).
    fn dal_table(&mut self, arg: u32) -> u32 {
        let mc = match (self.dal.hi, self.dal.lo) {
            (Some(h), Some(l)) => u64::from(h) << 32 | u64::from(l),
            _ => {
                self.dal_refuse(String::from("TransferTableDram2Smu before the table's address"));
                return 0xFF;
            }
        };
        let off = mc.wrapping_sub(MC_BASE);
        let why = if arg != dalsmc::TABLE_WATERMARKS {
            Some("a table other than the watermarks'")
        } else if !self.in_vram(mc, dalsmc::WM_TABLE_BYTES as u64) || !mc.is_multiple_of(4096) {
            Some("the watermark table outside VRAM or not page aligned")
        } else if off < self.picture.end && off + dalsmc::WM_TABLE_BYTES as u64 > self.picture.start {
            Some("the watermark table inside the firmware's picture")
        } else if self.unflushed {
            Some("the watermark table not flushed through HDP")
        } else {
            None
        };
        if let Some(why) = why {
            self.dal_refuse(String::from(why));
            return 0xFF;
        }
        let mut t = [0u8; dalsmc::WM_TABLE_BYTES];
        self.peek(off, &mut t);
        if t != dalsmc::wm_table() {
            self.dal_refuse(String::from("the watermark table is not Linux's"));
            return 0xFF;
        }
        1
    }
}
