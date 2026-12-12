//! Wave 46 (DF): the RX 9070 XT's flip reaches the display only through this guard, never through the take-over's
//! `DcnBus` (which has no write and keeps none). Under it lies the card's register bus (`runhw::RegIo`: the kept
//! owner's BAR5 on the card, the fake engine in the tests); over it the flip's lists (`dcnflipmap::Lists`): a write
//! goes out only to a register of kwin's flip on the pipes the firmware lit, a read only from the flip's own, and
//! everything else is refused and counted. It is the scanout's register owner (`flip::Rw`) for `dcnflip::Dcn401`.

use super::dcnflipmap::Lists;
use super::runhw::RegIo;
use crate::attach::Regs;
use crate::dcn::DcnError;
use crate::flip::Rw;
use core::ops::Deref;
use core::sync::atomic::{AtomicU32, Ordering};

/// The card's registers behind the flip's lists.
pub struct Listed<B> {
    bus: B,
    lists: Lists,
    refused: AtomicU32,
}

impl<B: Deref<Target: RegIo>> Listed<B> {
    pub fn new(bus: B, lists: Lists) -> Listed<B> {
        Listed { bus, lists, refused: AtomicU32::new(0) }
    }

    /// Accesses refused since the start (no log: the Quiesce restore runs through here too).
    pub fn refused(&self) -> u32 {
        self.refused.load(Ordering::Relaxed)
    }

    pub fn lists(&self) -> &Lists {
        &self.lists
    }

    fn refuse(&self) {
        self.refused.fetch_add(1, Ordering::Relaxed);
    }
}

impl<B: Deref<Target: RegIo>> Regs for Listed<B> {
    fn read(&self, byte: u32) -> Option<u32> {
        if self.lists.reads.binary_search(&byte).is_err() {
            self.refuse();
            return None;
        }
        self.bus.read32(byte)
    }
}

impl<B: Deref<Target: RegIo>> Rw for Listed<B> {
    /// Reads nothing back, whatever `check` says: Linux's flip reads back none of its writes (flip.txt), and the
    /// in-use address is what proves a flip landed. The sequence passes `check` 0.
    fn write(&self, byte: u32, value: u32, _check: u32) -> Result<(), DcnError> {
        if self.lists.writes.binary_search(&byte).is_err() {
            self.refuse();
            return Err(DcnError::OutOfRange);
        }
        if self.bus.write32(byte, value) { Ok(()) } else { Err(DcnError::NotAttached) }
    }
}
