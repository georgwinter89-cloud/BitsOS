//! Wave 45 (DR): the display take-over's one way to the card, a bus that can only read. There is no write method
//! here at all, on purpose: the item writes no display register (plan/spec/gpu-rdna4.md section 6, "The display
//! take-over"), and a trait without a write is the first proof of it (the source check and the fake's empty write
//! log are the others, `tests/rdna4dcn.rs`). The flip's writes (wave 46, DF) come through a trait of their own.

use super::dcnmap::DcnMap;
use crate::gpucore::psp::Hw;
use dcn401_regs::{Field, Reg};

/// A read of one BAR5 byte offset; `None`: the read failed.
pub trait DcnBus {
    fn read(&mut self, byte: u32) -> Option<u32>;
}

/// The card's registers through the driver's `Hw` (a `Guard` forwards reads unchanged).
pub struct HwBus<'a>(pub &'a mut dyn Hw);

impl DcnBus for HwBus<'_> {
    fn read(&mut self, byte: u32) -> Option<u32> {
        self.0.reg_read(byte)
    }
}

/// Host tests read through a closure.
impl<F: FnMut(u32) -> Option<u32>> DcnBus for F {
    fn read(&mut self, byte: u32) -> Option<u32> {
        self(byte)
    }
}

/// What a value is when it could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    /// The register has no place (no base in the table, past BAR5, or refused by `dcnmap::refused`).
    NoPlace,
    /// The read failed.
    Failed,
    /// It read all ones: a card that does not answer, or a block that does not decode.
    AllOnes,
    /// Its power domain is gated: not read.
    Gated,
    /// Not read because what it depends on is off (a HUBP without its clock, a pipe fused off).
    Skipped,
    /// Read, but the values contradict each other or name a reserved setting (a blank that ends after its start).
    Odd,
    /// Not read: an earlier read answered all ones, and the take-over reads nothing after that.
    Stopped,
}

/// A register's value as read, or why there is none.
pub type Val = Result<u32, Unread>;

/// Reads registers through the map and counts them (the look reports how many it made). After the first read
/// that answers all ones it reads nothing more: a block that does not decode may be one whose next read stalls, and
/// a stalled read hangs the PC (no recovery, DECISIONS 20.11.).
pub struct Reader<'a, B: DcnBus> {
    pub bus: &'a mut B,
    pub map: &'a DcnMap,
    pub reads: u32,
    pub all_ones: u32,
}

impl<'a, B: DcnBus> Reader<'a, B> {
    pub fn new(bus: &'a mut B, map: &'a DcnMap) -> Reader<'a, B> {
        Reader { bus, map, reads: 0, all_ones: 0 }
    }

    pub fn get(&mut self, r: Reg) -> Val {
        if self.all_ones > 0 {
            return Err(Unread::Stopped);
        }
        let byte = self.map.byte(r).ok_or(Unread::NoPlace)?;
        self.reads += 1;
        match self.bus.read(byte) {
            None => Err(Unread::Failed),
            Some(u32::MAX) => {
                self.all_ones += 1;
                Err(Unread::AllOnes)
            }
            Some(v) => Ok(v),
        }
    }
}

/// A field of a read value.
pub fn field(v: Val, f: Field) -> Result<u32, Unread> {
    v.map(|raw| f.get(raw))
}
