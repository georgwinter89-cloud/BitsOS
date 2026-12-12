//! Host tests only: [`MemBus`] with test-fw.mjs's FakeDev hooks: `on_read`
//! answers a register read (kit FakeDev `onRead`), `on_poll` decides whether a
//! poll passes (`onPoll`; an error stands for a lost connection; a failed poll's
//! value for the error is the stored one, so the hook is asked once per access), and every
//! untraced memory write is kept (test-fw.mjs `d.writes`), so a test can check
//! the bytes of each H2C and FWDL piece.

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::bus::{Bus, BusError, BusResult, Width};
use crate::membus::MemBus;

type ReadHook<'a> = Box<dyn FnMut(u32) -> Option<u32> + 'a>;
type PollHook<'a> = Box<dyn FnMut(u32, u32) -> Result<bool, BusError> + 'a>;

pub struct HookBus<'a> {
    pub mem: MemBus,
    on_read: ReadHook<'a>,
    on_poll: PollHook<'a>,
    /// every `mem_write_bytes`: address and bytes
    pub writes: Vec<(u32, Vec<u8>)>,
}

impl<'a> HookBus<'a> {
    pub fn new(mem: MemBus) -> HookBus<'a> {
        HookBus {
            mem,
            on_read: Box::new(|_| None),
            on_poll: Box::new(|_, _| Ok(true)),
            writes: Vec::new(),
        }
    }
    /// `f(addr)`: the value a read of `addr` returns instead of the stored one
    pub fn on_read(&mut self, f: impl FnMut(u32) -> Option<u32> + 'a) {
        self.on_read = Box::new(f);
    }
    /// `f(addr, mask)`: whether the poll passes; an error ends it with that error
    pub fn on_poll(&mut self, f: impl FnMut(u32, u32) -> Result<bool, BusError> + 'a) {
        self.on_poll = Box::new(f);
    }
    fn answer(&mut self, w: Width, addr: u32, stored: u32) -> u32 {
        (self.on_read)(addr).map_or(stored, |v| v & w.mask())
    }
}

impl Bus for HookBus<'_> {
    fn read(&mut self, w: Width, addr: u32) -> BusResult<u32> {
        let v = self.mem.read(w, addr)?;
        Ok(self.answer(w, addr, v))
    }
    // as FakeDev: the old value is what a read would answer (the hook asked once)
    fn rmw(&mut self, w: Width, addr: u32, clear: u32, set: u32) -> BusResult<()> {
        let old = self.mem.peek(addr, w);
        self.mem.rmw(w, addr, clear, set)?;
        let old = self.answer(w, addr, old);
        self.mem.poke(addr, w, (old & !clear) | set);
        Ok(())
    }
    fn poll(&mut self, w: Width, addr: u32, mask: u32, want: u32, ms: u16) -> BusResult<()> {
        self.mem.poll(w, addr, mask, want, ms)?;
        if (self.on_poll)(addr, mask)? {
            return Ok(());
        }
        self.mem.poll_failures += 1;
        let last = self.mem.peek(addr, w);
        Err(BusError::PollTimeout {
            addr,
            width: w,
            mask,
            want,
            last,
        })
    }
    fn mem_write_bytes(&mut self, addr: u32, data: &[u8]) -> BusResult<()> {
        self.writes.push((addr, data.to_vec()));
        self.mem.mem_write_bytes(addr, data)
    }
    crate::forward_bus!(mem: write, delay_us, cfg_read, cfg_write, dma_alloc, dma_free, mem_write, mem_read32, mem_read_bytes, now_ms, note);
}
