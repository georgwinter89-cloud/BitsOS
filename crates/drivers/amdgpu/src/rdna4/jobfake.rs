//! Wave 46, items JB and GD: the fake card as the backend and the job half reach it, for the tests. One model behind
//! one lock (`FakeBars`), taken for one access at a time and never across a call of the backend or the job half, as
//! the card's mappings take none: a job's end drops the backend's hold on its VM (`CardVmJob`), which takes the VM's
//! lock and `CardVms`' and then reaches the card through the backend's own `Hw`.
//!
//! - `FakeBars`: the card's kept mappings (VRAM by offset, BAR5 by byte) and its hang flag, behind `cardgpu::Bars`.
//! - `FakeCard`: the job half's card (`jobcard::JobCard`): the model at its MC addresses behind the same rule as the
//!   card's (`jobcard::Bells`), and, since the model has no IH thread, the IH rings read at each look with the
//!   session's reader through that same card (`sdmaih::read_with`), every entry handed to the card's hooks in the
//!   table the test registered them in, as `liveih`'s thread hands them on the card. Reading the rings rings the
//!   IH's two doorbells, which the fake's rule lets through for that alone.

use super::cardgpu::Bars;
use super::fakemodel::Model;
use super::hang::Hang;
use super::host::{Card, Host};
use super::ihhooks::{Cached, Table};
use super::ihring::IhUp;
use super::jobcard::{Bells, JobCard};
use super::nbregs::NbRegs;
use super::runhw::RegIo;
use super::vramio::Vram;
use crate::devs::Key;
use crate::gpucore::psp::Hw;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};
use ksync::{Mutex, SpinLock};
use rdna4_core::ih7;

const IH_DOORBELLS: [u32; 2] = [ih7::DOORBELL_RING0, ih7::DOORBELL_RING1];

/// The model as the card's kept mappings show it. The model leaves with the rig (`take`); the holder is leaked as
/// the card's owner is kept for the boot, since the backend keeps `'static` borrows of it.
pub struct FakeBars {
    m: SpinLock<Option<Model>>,
    bytes: u64,
    pub hang: Hang,
}

impl FakeBars {
    pub fn new(m: Model, vram_bytes: u64) -> FakeBars {
        FakeBars { m: SpinLock::named("amdgpu.rdna4.fake_card", Some(m)), bytes: vram_bytes, hang: Hang::new() }
    }
    fn with<R>(&self, f: impl FnOnce(&mut Model) -> R) -> Option<R> {
        self.m.lock().as_mut().map(f)
    }
    /// The model for one look or change of a test.
    pub fn lend<R>(&self, f: impl FnOnce(&mut Model) -> R) -> Result<R, String> {
        self.with(f).ok_or_else(|| String::from("the model is gone"))
    }
    /// The model out of the holder, which stays empty until `put`.
    pub fn take(&self) -> Option<Model> {
        self.m.lock().take()
    }
    pub fn put(&self, m: Option<Model>) {
        *self.m.lock() = m;
    }
}

impl Vram for FakeBars {
    fn len(&self) -> u64 {
        self.bytes
    }
    fn phys(&self) -> u64 {
        0
    }
    fn read64(&self, off: u64) -> Option<u64> {
        let mut b = [0u8; 8];
        (off.is_multiple_of(8) && self.read(off, &mut b)).then(|| u64::from_le_bytes(b))
    }
    fn write64(&self, off: u64, v: u64) -> bool {
        off.is_multiple_of(8) && self.with(|m| m.mem_write64(off, v)).unwrap_or(false)
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        self.with(|m| m.mem_read(off, out)).unwrap_or(false)
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        self.with(|m| m.mem_write(off, data)).unwrap_or(false)
    }
    fn fill(&self, off: u64, len: u64, value: u64) -> bool {
        let chunk: Vec<u8> = (0..512).flat_map(|_| value.to_le_bytes()).collect();
        (0..len.div_ceil(4096)).all(|i| {
            let n = (len - i * 4096).min(4096) as usize;
            self.write(off + i * 4096, &chunk[..n])
        })
    }
    fn drain(&self) {}
}

impl RegIo for FakeBars {
    fn read32(&self, byte: u32) -> Option<u32> {
        self.with(|m| m.reg_read(byte)).flatten()
    }
    fn write32(&self, byte: u32, value: u32) -> bool {
        self.with(|m| m.reg_write(byte, value)).unwrap_or(false)
    }
}

/// `FakeBars` as the backend holds the card's mappings.
pub struct BarsOf(pub &'static FakeBars);

impl Bars for BarsOf {
    fn vram(&self) -> &dyn Vram {
        self.0
    }
    fn regs(&self) -> &dyn RegIo {
        self.0
    }
    fn hang(&self) -> &Hang {
        &self.0.hang
    }
}

/// The model at MC addresses for one access, its lock taken and dropped inside it.
struct AtMc<'a> {
    bars: &'a FakeBars,
    base: u64,
}

impl AtMc<'_> {
    fn off(&self, mc: u64, len: usize) -> Option<u64> {
        let o = mc.checked_sub(self.base)?;
        (o.checked_add(len as u64)? <= self.bars.bytes).then_some(o)
    }
}

impl Hw for AtMc<'_> {
    fn reg_read(&mut self, byte: u32) -> Option<u32> {
        self.bars.with(|m| m.reg_read(byte)).flatten()
    }
    fn reg_write(&mut self, byte: u32, value: u32) -> bool {
        self.bars.with(|m| m.reg_write(byte, value)).unwrap_or(false)
    }
    fn mem_read(&mut self, mc: u64, buf: &mut [u8]) -> bool {
        self.off(mc, buf.len()).is_some_and(|o| self.bars.with(|m| m.mem_read(o, buf)).unwrap_or(false))
    }
    fn mem_write(&mut self, mc: u64, data: &[u8]) -> bool {
        self.off(mc, data.len()).is_some_and(|o| self.bars.with(|m| m.mem_write(o, data)).unwrap_or(false))
    }
    fn store_barrier(&mut self) {
        self.bars.with(|m| m.store_barrier());
    }
    fn now_us(&mut self) -> u64 {
        self.bars.with(|m| m.now_us()).unwrap_or(0)
    }
    fn delay_us(&mut self, us: u64) {
        self.bars.with(|m| m.delay_us(us));
    }
    fn doorbell_write64(&mut self, index_dw: u32, value: u64) -> bool {
        self.bars.with(|m| m.doorbell_write64(index_dw, value)).unwrap_or(false)
    }
    fn doorbell_write32(&mut self, index_dw: u32, value: u32) -> bool {
        self.bars.with(|m| m.doorbell_write32(index_dw, value)).unwrap_or(false)
    }
}

impl Host for AtMc<'_> {
    fn sys_read(&mut self, at: u64, buf: &mut [u8]) -> bool {
        self.bars.with(|m| m.sys_read(at, buf)).unwrap_or(false)
    }
    fn sys_write(&mut self, at: u64, data: &[u8]) -> bool {
        self.bars.with(|m| m.sys_write(at, data)).unwrap_or(false)
    }
}

/// The fake card as the job half reaches it, behind JB's rule (`Bells`).
pub struct FakeCard<'t> {
    bars: &'t FakeBars,
    mc_base: u64,
    ih: Mutex<(IhUp, Cached)>,
    n: NbRegs,
    table: &'t Table,
    refused: AtomicU32,
}

impl<'t> FakeCard<'t> {
    /// The model at VRAM's MC base, the IH taken out of the chain's session, the card's registers, and the table of
    /// card `key`'s hooks.
    pub fn new(bars: &'t FakeBars, mc_base: u64, ih: IhUp, n: NbRegs, table: &'t Table, key: Key) -> FakeCard<'t> {
        FakeCard { bars, mc_base, ih: Mutex::named("amdgpu.rdna4.fake_ih", (ih, Cached::new(key))), n, table, refused: AtomicU32::new(0) }
    }

    /// The model for one look or change of a test; a model that is gone reads as nothing.
    pub fn model<R: Default>(&self, f: impl FnOnce(&mut Model) -> R) -> R {
        self.bars.with(f).unwrap_or_default()
    }
}

impl JobCard for FakeCard<'_> {
    fn with(&self, f: &mut dyn FnMut(&mut dyn Card)) -> bool {
        let mut hw = AtMc { bars: self.bars, base: self.mc_base };
        f(&mut Bells { hw: &mut hw, refused: &self.refused, extra32: &IH_DOORBELLS });
        true
    }
    fn pump_on(&self, card: &mut dyn Card) {
        let mut ih = self.ih.lock();
        let (up, cached) = &mut *ih;
        cached.refresh(self.table);
        let hooks = &cached.hooks;
        super::sdmaih::read_with(up, card, &self.n, &mut |iv, f| {
            hooks.take(iv, f);
        });
    }
    fn refused(&self) -> u32 {
        self.refused.load(Ordering::Relaxed)
    }
}
