//! Wave 58 (DS): the step `dal`'s one way to the card. Under it the card's `Hw` (the kept owner's BAR5 and the
//! runtime's VRAM on the card, `dallive`; the model in the tests); over it what the step may reach, and nothing
//! else:
//!
//! - the display's mailbox (C2PMSG_74/51/52), each access only as the gate opened for one script says it is Linux's
//!   next (`rdna4_core::dalgate`);
//! - the hub's registers of the watermark burst (`dalwm`), one access after the other in the burst's order, a write
//!   only with the burst's value (a REG_UPDATE: the card's read with the trace's fields), and only while the gate's
//!   next step is the hub;
//! - one write of the watermark table (exactly `dalsmc::wm_table`, at the one address it was made for), and the
//!   HDP flush after it (its register written with 0, the memory size read behind it).
//!
//! Everything else is refused and counted, the first reason kept.

use super::dcnfix::Line;
use super::regs14::Regs14;
use crate::gpucore::psp::{Bound, Cond, Hw};
use alloc::vec::Vec;
use rdna4_core::dalgate::{Gate, Judged, Step};
use rdna4_core::dalsmc;

/// The card for the step `dal`.
pub struct DalHw<'a> {
    hw: &'a mut dyn Hw,
    regs: &'a Regs14,
    gate: Option<Gate>,
    burst: Vec<Line<'static>>,
    at: usize,
    /// The card's read of the register the burst's next line updates.
    read: Option<u32>,
    /// The watermark table's MC address, and whether its one write went.
    table: Option<u64>,
    table_written: bool,
    /// The HDP flush's register and the memory size behind it.
    flush: (u32, u32),
    pub refused: Option<&'static str>,
    pub refusals: u32,
}

impl<'a> DalHw<'a> {
    pub fn new(hw: &'a mut dyn Hw, regs: &'a Regs14, burst: Vec<Line<'static>>, table: Option<u64>, flush: (u32, u32)) -> DalHw<'a> {
        DalHw { hw, regs, gate: None, burst, at: 0, read: None, table, table_written: false, flush, refused: None, refusals: 0 }
    }

    /// Opens the mailbox for `gate`'s script (the one before is done with).
    pub fn open(&mut self, gate: Gate) {
        self.gate = Some(gate);
    }

    pub fn gate(&self) -> Option<&Gate> {
        self.gate.as_ref()
    }

    pub fn gate_mut(&mut self) -> Option<&mut Gate> {
        self.gate.as_mut()
    }

    /// The whole burst went through.
    pub fn burst_done(&self) -> bool {
        !self.burst.is_empty() && self.at == self.burst.len()
    }

    /// The burst's line the hub takes next, while the gate's next step is the hub.
    pub fn hub_next(&self) -> Option<Line<'static>> {
        (self.gate.as_ref().map(Gate::next) == Some(Step::Hub)).then(|| self.burst.get(self.at).copied()).flatten()
    }

    /// The writes of the whole burst.
    pub fn burst_writes(&self) -> usize {
        self.burst.iter().filter(|l| l.write).count()
    }

    /// The value the burst's write `l` takes on this card: the trace's, or for a REG_UPDATE the card's read with the
    /// trace's fields; Err for a REG_UPDATE whose read did not come before it.
    pub fn hub_value(&self, l: &Line) -> Result<u32, &'static str> {
        match (super::dalwm::updated(l.name), self.read) {
            (None, _) => Ok(l.value),
            (Some(mask), Some(r)) => Ok(super::dalwm::update(r, l.value, mask)),
            (Some(_), None) => Err("a REG_UPDATE of the hub without its read"),
        }
    }

    /// Refuses an access the step does not make: counted, the first reason kept, one line.
    pub fn refuse(&mut self, why: &'static str, byte: u32, value: u32) -> bool {
        self.refusals += 1;
        self.refused.get_or_insert(why);
        klog::event!(Error, "gx", "rdna4.dal.refused", byte = klog::Hex(u64::from(byte)), value = klog::Hex(u64::from(value)), why = why; "the display mailbox's guard refused an access");
        false
    }

    fn mailbox(&self, byte: u32) -> Option<rdna4_core::regmap::Reg> {
        self.regs.reg_at(byte).filter(|r| rdna4_core::dalgate::REGS.iter().any(|d| rdna4_core::regmap::same(*d, *r)))
    }

    fn is_hub(&self, byte: u32) -> bool {
        self.burst.iter().any(|l| l.byte == byte)
    }
}

impl Hw for DalHw<'_> {
    fn reg_read(&mut self, byte: u32) -> Option<u32> {
        if let Some(reg) = self.mailbox(byte) {
            if !self.gate.as_ref().is_some_and(|g| g.may_read(reg)) {
                self.refuse("a read of the display's mailbox Linux does not make here", byte, 0);
                return None;
            }
            let v = self.hw.reg_read(byte)?;
            if let Some(g) = self.gate.as_mut() {
                g.saw_read(reg, v);
            }
            return Some(v);
        }
        if self.is_hub(byte) {
            return match self.hub_next() {
                Some(l) if !l.write && l.byte == byte => {
                    let v = self.hw.reg_read(byte)?;
                    (self.read, self.at) = (Some(v), self.at + 1);
                    Some(v)
                }
                _ => {
                    self.refuse("a read of the hub out of the burst's order", byte, 0);
                    None
                }
            };
        }
        if byte == self.flush.1 && self.table_written {
            return self.hw.reg_read(byte);
        }
        self.refuse("a register the step dal does not read", byte, 0);
        None
    }

    fn reg_write(&mut self, byte: u32, value: u32) -> bool {
        if let Some(reg) = self.mailbox(byte) {
            let Some(g) = self.gate.as_ref() else { return self.refuse("the display's mailbox has no gate open", byte, value) };
            if let Judged::Refused(why) = g.judge(reg, value) {
                return self.refuse(why, byte, value);
            }
            if !self.hw.reg_write(byte, value) {
                return false;
            }
            if let Some(g) = self.gate.as_mut() {
                g.wrote(reg, value);
            }
            return true;
        }
        if self.is_hub(byte) {
            let Some(l) = self.hub_next().filter(|l| l.write && l.byte == byte) else { return self.refuse("a write of the hub out of the burst's order, or outside the gate's hub step", byte, value) };
            let want = self.hub_value(&l);
            self.read = None;
            let want = match want {
                Ok(v) => v,
                Err(why) => return self.refuse(why, byte, value),
            };
            if value != want {
                return self.refuse("not the burst's value for the hub's register (the trace's)", byte, value);
            }
            if !self.hw.reg_write(byte, value) {
                return false;
            }
            self.at += 1;
            return true;
        }
        if byte == self.flush.0 && value == 0 && self.table_written {
            return self.hw.reg_write(byte, value);
        }
        self.refuse("a register the step dal does not write", byte, value)
    }

    fn mem_read(&mut self, _at: u64, _buf: &mut [u8]) -> bool {
        false
    }

    fn mem_write(&mut self, at: u64, data: &[u8]) -> bool {
        if self.table != Some(at) || self.table_written || data != dalsmc::wm_table().as_slice() {
            return self.refuse("memory other than the one watermark table", 0, 0);
        }
        if !self.hw.mem_write(at, data) {
            return false;
        }
        self.table_written = true;
        true
    }

    fn store_barrier(&mut self) {
        self.hw.store_barrier()
    }
    fn now_us(&mut self) -> u64 {
        self.hw.now_us()
    }
    fn delay_us(&mut self, us: u64) {
        self.hw.delay_us(us)
    }
    fn wait_begin(&mut self, byte: u32, cond: Cond, bound: Bound) {
        self.hw.wait_begin(byte, cond, bound)
    }
    fn wait_end(&mut self) {
        self.hw.wait_end()
    }
}
