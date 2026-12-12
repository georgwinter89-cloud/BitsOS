//! Wave 50: the IH reader's way to GC with GFXOFF allowed. `Held` wraps the reader's own `IhIo` (the IH thread's
//! `liveih::LiveIo`, a test's model) and takes the card's GFXOFF hold for a fault that reaches GC (`ihfault`):
//! DisallowGfxOff first when the Allow went out, through the reader's card for the thermal taker (`thermal_hw`,
//! the same gate's way to the SMU), under the session lock the pass holds. Everything else passes through.

use super::gfxoff::GfxOff;
use super::ihring::IhIo;
use super::regs14::Regs14;
use crate::gpucore::psp::Hw;
use alloc::vec::Vec;
use rdna4_core::hub41;
use rdna4_core::ih7::Ring;

pub struct Held<'a> {
    pub io: &'a mut dyn IhIo,
    /// The session's GFXOFF (`None` before the late stage: nothing can have allowed it).
    pub gfx: Option<&'a GfxOff>,
    pub regs: &'a Regs14,
    /// Holds taken and not given back (one per fault).
    holds: u32,
}

impl<'a> Held<'a> {
    pub fn new(io: &'a mut dyn IhIo, gfx: Option<&'a GfxOff>, regs: &'a Regs14) -> Held<'a> {
        Held { io, gfx, regs, holds: 0 }
    }
}

impl IhIo for Held<'_> {
    fn mem32(&mut self, off: u64) -> Option<u32> {
        self.io.mem32(off)
    }
    fn set_mem32(&mut self, off: u64, v: u32) -> bool {
        self.io.set_mem32(off, v)
    }
    fn wptr_reg(&mut self, ring: Ring) -> Option<u32> {
        self.io.wptr_reg(ring)
    }
    fn cntl(&mut self, ring: Ring) -> Option<u32> {
        self.io.cntl(ring)
    }
    fn set_cntl(&mut self, ring: Ring, v: u32) -> bool {
        self.io.set_cntl(ring, v)
    }
    fn doorbell(&mut self, ring: Ring, rptr: u32) -> bool {
        self.io.doorbell(ring, rptr)
    }
    fn fault_status(&mut self, hub: hub41::Kind) -> Option<u32> {
        self.io.fault_status(hub)
    }
    fn fault_clear(&mut self, hub: hub41::Kind) -> bool {
        self.io.fault_clear(hub)
    }
    fn cp_look(&mut self) -> Option<Vec<Option<u32>>> {
        self.io.cp_look()
    }
    /// The hold is taken even when the Disallow fails (`hold_locked`), so it is always given back. A reader with
    /// no way to the SMU takes none: the block is awake only if GFXOFF was not allowed.
    fn gc_hold(&mut self) -> bool {
        let (Some(g), regs) = (self.gfx, self.regs) else { return true };
        let Some(hw) = self.io.thermal_hw() else { return !g.asleep() };
        let awake = g.hold_locked(hw, regs);
        self.holds += 1;
        awake
    }
    fn gc_release(&mut self) {
        if let Some(g) = self.gfx.filter(|_| self.holds > 0) {
            self.holds -= 1;
            let now = self.io.now_us();
            g.release(now);
        }
    }
    fn now_us(&mut self) -> u64 {
        self.io.now_us()
    }
    fn thermal_hw(&mut self) -> Option<&mut dyn Hw> {
        self.io.thermal_hw()
    }
}
