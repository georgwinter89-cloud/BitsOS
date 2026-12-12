//! Wave 58 (DS): the step `dal` on the card that shows the picture (`cardup::Steps::dal` through `livecardboot`):
//! the take-over's reads of the display now (`dcntake::take` over the kept owner's BAR5, reads only), the watermark
//! table as a kernel object of the runtime's VRAM heap (kept for the boot: the PMFW holds its address), the
//! registers through the kept owner's BAR5 and the table through `RunHw` (inside that object only, then its HDP
//! flush), all behind `dalsend::DalHw`; what it told goes into the session (`Session::dal`).
//!
//! It runs without the session's lock (a message may wait 2 s for its answer): no other sender uses the display's
//! mailbox, and the hub's registers are no stage's; the lock is taken for the flush registers before and for the
//! state after. A card its owner called lost is asked nothing.

use super::cardrt::CardRt;
use super::dalrun;
use super::dcnlit::Ctx;
use super::dcnmap::DcnMap;
use super::regs14::Regs14;
use super::runhw::{RegIo, RunHw};
use crate::devs::Device;
use crate::gpucore::psp::Hw;
use alloc::string::String;
use hal::mmio::IoMem;

/// BAR5 for the mailbox and the hub (behind `DalHw`), `RunHw` for the table and its flush.
struct LiveIo<'a> {
    bar5: &'a IoMem,
    run: RunHw<'a>,
}

impl Hw for LiveIo<'_> {
    fn reg_read(&mut self, byte: u32) -> Option<u32> {
        if byte == self.run.memsize { self.run.reg_read(byte) } else { RegIo::read32(self.bar5, byte) }
    }
    fn reg_write(&mut self, byte: u32, value: u32) -> bool {
        if byte == self.run.hdp { self.run.reg_write(byte, value) } else { RegIo::write32(self.bar5, byte, value) }
    }
    fn mem_read(&mut self, _at: u64, _buf: &mut [u8]) -> bool {
        false
    }
    fn mem_write(&mut self, at: u64, data: &[u8]) -> bool {
        self.run.mem_write(at, data)
    }
    fn store_barrier(&mut self) {
        self.run.store_barrier()
    }
    fn now_us(&mut self) -> u64 {
        time::now_ns() / 1000
    }
    fn delay_us(&mut self, us: u64) {
        time::delay_us(us)
    }
}

/// The step, once per boot: one line saying what it told.
pub fn up(dev: &'static Device, rt: &CardRt) -> Result<String, String> {
    let o = super::owner::get(dev.key).ok_or("the card has no kept mappings in this boot")?;
    if o.hang.is_lost() {
        return Err(String::from("the card is lost: the PMFW is asked nothing"));
    }
    let super::cardnode::Attached { att, n, .. } = super::cardnode::attached(dev)?;
    let regs = Regs14::from(&att.discovery).ok_or("the card's table does not name the display's mailbox")?;
    let map = DcnMap::from_disc(&att.discovery).ok_or("the card's table names no display")?;
    let (mc_base, flush, ran) = {
        let s = dev.stages.0.lock();
        let mc = s.layout.as_ref().ok_or("no layout in this boot")?.mc_base;
        (mc, s.flush_regs(&n).ok_or("the card's table does not name the HDP flush")?, s.dal.ran)
    };
    if ran {
        return Err(String::from("the step ran already in this boot"));
    }
    if super::cardflip::get().is_none() {
        klog::event!(Warn, "gx", "rdna4.dal.no_flip", why = super::cardflip::why_off().as_str(); "the display's word goes out on the firmware's mode without the flip");
    }
    let bar5 = o.bar5();
    let ctx = Ctx { vram_bytes: att.vram_bytes, mc_base: Some(mc_base), gop: None };
    let range = dalrun::table_object(&rt.mem.heap)?;
    let mut io = LiveIo { bar5, run: RunHw::new(o.vram(), bar5, mc_base, &flush, &rt.mem.heap) };
    let trace = dalrun::Trace::linux()?;
    let st = dalrun::on_card(&mut io, &regs, &map, ctx, &trace, mc_base + range.start, (flush.hdp, flush.memsize));
    let line = st.describe();
    dev.stages.0.lock().dal = st;
    Ok(line)
}
