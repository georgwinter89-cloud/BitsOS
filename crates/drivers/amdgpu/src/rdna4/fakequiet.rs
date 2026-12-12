//! Wave 45, item RT: whether the model card is idle, as the boot runner must leave it after the whole chain: no IH
//! entry waiting, the command processor not busy and every queue it runs ended its work, both copy engines' rings
//! empty and running, no CPU write to VRAM waiting for an HDP flush.

use super::fakemodel::Model;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use rdna4_core::ih7;

impl Model {
    /// `Ok`, or every reason the card is not idle.
    pub fn quiet(&self) -> Result<(), String> {
        let mut busy: Vec<String> = Vec::new();
        for i in 0..2 {
            if self.nb.ih_on[i] && self.nb.wptr[i] & ih7::PTR_MASK != self.nb.rptr[i] {
                busy.push(format!("IH ring {i}: entries wait (write pointer {:#x}, read pointer {:#x})", self.nb.wptr[i], self.nb.rptr[i]));
            }
        }
        if self.cp.stat_busy != 0 {
            busy.push(format!("CP_STAT busy for {} more reads", self.cp.stat_busy));
        }
        for q in &self.cp.queues {
            if let Some(why) = q.halted.as_ref().or(q.waits.as_ref()) {
                busy.push(format!("the queue at doorbell {:#x}: {why}", q.at.doorbell_dw));
            }
        }
        for (i, e) in self.sdma.e.iter().enumerate() {
            if let Some(why) = &e.halted {
                busy.push(format!("sdma{i} halted: {why}"));
            }
            if e.on && e.rptr != e.wptr {
                busy.push(format!("sdma{i}: its ring holds work (read {:#x}, write {:#x})", e.rptr, e.wptr));
            }
        }
        if self.unflushed {
            busy.push(String::from("a CPU write to VRAM waits for an HDP flush"));
        }
        if busy.is_empty() { Ok(()) } else { Err(busy.join("; ")) }
    }
}
