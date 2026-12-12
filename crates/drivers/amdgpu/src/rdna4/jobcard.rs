//! Wave 46, item JB: the card as the job half reaches it, outside every stage. Nothing of a stage's guard stands
//! in front, so it has its own rule, the narrowest the jobs need (`Bells` over the runtime's `runhw::RunHw`):
//!
//! - registers: only the HDP flush, `RunHw`'s rule (a VM's table change ends in one, `vm12::commit`);
//! - VRAM: read anywhere, written only inside a live object of the heap (`RunHw`; the rungs' window is one);
//! - doorbells: only the six job rings' (the five kernel queues of `mes12::KERNEL_QUEUES`, SDMA0's
//!   `sdma7::doorbell_dw(0)`), each a 64-bit write inside the owner's kernel doorbells (`owner::rings_within`);
//! - system memory: only pages the card was handed for the boot (`liveih::sys_read`/`sys_write`, MES's and SDMA's
//!   pieces with the rings and their write-back slots among them).
//!
//! A refused access is counted (`refused`), never silent. SPI flash, a reset, the SMU and BAR or bridge writes are
//! out of reach by construction: no such register is in the rule. The fake card (`jobfake`) goes through the same
//! `Bells`.

use super::gart12::FlushRegs;
use super::host::{Card, Host};
use super::owner::{self, Owner};
use super::runhw::RunHw;
use crate::devs::Device;
use crate::gpucore::psp::Hw;
use core::sync::atomic::{AtomicU32, Ordering};
use rdna4_core::{mes12, sdma7};

/// The card for the job half's thread.
pub trait JobCard: Send + Sync {
    /// `f` with the card; false when it could not be had.
    fn with(&self, f: &mut dyn FnMut(&mut dyn Card)) -> bool;
    /// Hands the IH's new entries to the hooks where no IH thread does (the fake card), through `card` (what
    /// `with` gave); on the card the IH thread does it (`liveih`), so nothing.
    fn pump_on(&self, _card: &mut dyn Card) {}
    /// Accesses outside the rule so far.
    fn refused(&self) -> u32;
}

/// A card the caller keeps (the tests look at the fake's model while the job half runs on it).
impl<T: JobCard + ?Sized> JobCard for &T {
    fn with(&self, f: &mut dyn FnMut(&mut dyn Card)) -> bool {
        (**self).with(f)
    }
    fn pump_on(&self, card: &mut dyn Card) {
        (**self).pump_on(card)
    }
    fn refused(&self) -> u32 {
        (**self).refused()
    }
}

/// The doorbell dwords the job half rings.
pub fn doorbells() -> [u32; 6] {
    let k = mes12::KERNEL_QUEUES;
    [k[0].doorbell, k[1].doorbell, k[2].doorbell, k[3].doorbell, k[4].doorbell, sdma7::doorbell_dw(0)]
}

/// The doorbell rule over a card.
pub struct Bells<'a, H: ?Sized> {
    pub hw: &'a mut H,
    pub refused: &'a AtomicU32,
    /// 32-bit doorbells besides: none on the card; the IH's two on the fake, which reads its IH rings itself.
    pub extra32: &'static [u32],
}

impl<H: Hw + ?Sized> Hw for Bells<'_, H> {
    fn reg_read(&mut self, byte: u32) -> Option<u32> {
        self.hw.reg_read(byte)
    }
    fn reg_write(&mut self, byte: u32, value: u32) -> bool {
        self.hw.reg_write(byte, value)
    }
    fn mem_read(&mut self, mc: u64, buf: &mut [u8]) -> bool {
        self.hw.mem_read(mc, buf)
    }
    fn mem_write(&mut self, mc: u64, data: &[u8]) -> bool {
        self.hw.mem_write(mc, data)
    }
    fn mem_write64(&mut self, mc: u64, value: u64) -> bool {
        self.hw.mem_write64(mc, value)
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
    fn doorbell_write64(&mut self, index_dw: u32, value: u64) -> bool {
        if !doorbells().contains(&index_dw) {
            self.refused.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        self.hw.doorbell_write64(index_dw, value)
    }
    fn doorbell_write32(&mut self, index_dw: u32, value: u32) -> bool {
        if !self.extra32.contains(&index_dw) {
            self.refused.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        self.hw.doorbell_write32(index_dw, value)
    }
}

impl<H: Host + ?Sized> Host for Bells<'_, H> {
    fn sys_read(&mut self, at: u64, buf: &mut [u8]) -> bool {
        self.hw.sys_read(at, buf)
    }
    fn sys_write(&mut self, at: u64, data: &[u8]) -> bool {
        self.hw.sys_write(at, data)
    }
}

/// The card's kept mappings with the system pages the boot handed it.
struct Mapped<'a> {
    run: RunHw<'a>,
    owner: &'static Owner,
    dev: &'static Device,
}

impl Hw for Mapped<'_> {
    fn reg_read(&mut self, byte: u32) -> Option<u32> {
        self.run.reg_read(byte)
    }
    fn reg_write(&mut self, byte: u32, value: u32) -> bool {
        self.run.reg_write(byte, value)
    }
    fn mem_read(&mut self, mc: u64, buf: &mut [u8]) -> bool {
        self.run.mem_read(mc, buf)
    }
    fn mem_write(&mut self, mc: u64, data: &[u8]) -> bool {
        self.run.mem_write(mc, data)
    }
    fn mem_write64(&mut self, mc: u64, value: u64) -> bool {
        self.run.mem_write64(mc, value)
    }
    fn store_barrier(&mut self) {
        self.run.store_barrier()
    }
    fn now_us(&mut self) -> u64 {
        self.run.now_us()
    }
    /// The job thread waits only between its rounds, never inside a card call: a short busy wait is all a caller
    /// asks for here (the rungs' polls).
    fn delay_us(&mut self, us: u64) {
        time::delay_us(us);
    }
    /// Linux's `WDOORBELL64` (amdgpu_doorbell_mgr.c:103-112) inside the kernel doorbells the owner mapped.
    fn doorbell_write64(&mut self, index_dw: u32, value: u64) -> bool {
        let io = self.owner.doorbells();
        owner::rings_within(io.size(), index_dw, 8) && io.write64(index_dw as usize * 4, value).is_ok()
    }
}

impl Host for Mapped<'_> {
    fn sys_read(&mut self, at: u64, buf: &mut [u8]) -> bool {
        super::liveih::sys_read(self.dev, at, buf)
    }
    fn sys_write(&mut self, at: u64, data: &[u8]) -> bool {
        super::liveih::sys_write(self.dev, at, data)
    }
}

/// The card that shows the picture, for its job half.
pub struct LiveCard {
    pub dev: &'static Device,
    pub owner: &'static Owner,
    pub mc_base: u64,
    pub flush: FlushRegs,
    pub heap: super::cardcarve::SharedHeap,
    refused: AtomicU32,
}

impl LiveCard {
    pub fn new(dev: &'static Device, owner: &'static Owner, mc_base: u64, flush: FlushRegs, heap: super::cardcarve::SharedHeap) -> LiveCard {
        LiveCard { dev, owner, mc_base, flush, heap, refused: AtomicU32::new(0) }
    }
}

impl JobCard for LiveCard {
    fn with(&self, f: &mut dyn FnMut(&mut dyn Card)) -> bool {
        let run = RunHw::new(self.owner.vram(), self.owner.bar5(), self.mc_base, &self.flush, &self.heap);
        let mut m = Mapped { run, owner: self.owner, dev: self.dev };
        f(&mut Bells { hw: &mut m, refused: &self.refused, extra32: &[] });
        let r = m.run.refused + m.run.refused_mem;
        if r > 0 {
            self.refused.fetch_add(r, Ordering::Relaxed);
        }
        true
    }
    fn refused(&self) -> u32 {
        self.refused.load(Ordering::Relaxed)
    }
}
