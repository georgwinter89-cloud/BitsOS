//! Wave 45 (DR): the display look of the `gpu` tool, the kernel glue of the read-only take-over. Only the card with
//! the picture is looked at (the other card stays untouched), never while a stage call of the card runs: the look
//! holds the card's Claim while it reads, so no stage call can begin in between (one that tries is refused, as
//! during any other call). It writes nothing. BAR5 is the kept owner's, read through `DcnBus` (no write) and one
//! MMHUB read of VRAM's MC base (`MMMC_VM_FB_LOCATION_BASE`, as Linux's `mmhub_v4_1_0_get_fb_location` reads it).
//! The `gpu` tool's look only looks the owner up (`owner::get`, as the thermal look does): it never makes it, since
//! a failed make is kept for the boot and would refuse every later stage call, so before the first stage call of a
//! boot it reads nothing and says so. The boot runner holds the Claim for its whole run and makes the owner it is
//! about to start the card with (`held`, through `owner::of`, as its first stage call would), never through `look`,
//! which would wait for a Claim it holds itself.

use super::dcnbus::HwBus;
use super::dcnlit::{Ctx, Lit};
use super::dcnmap::DcnMap;
use super::{dcnkms, dcntake};
use super::livestage::Claim;
use crate::devs::Device;
use crate::gpucore::disc::Discovery;
use crate::gpucore::psp::Hw;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// VRAM's MC base from MMMC_VM_FB_LOCATION_BASE as Linux decodes it (`mmhub_v4_1_0_get_fb_location`); None when
/// it did not read or answered all ones.
pub fn mc_base(fb_location: Option<u32>) -> Option<u64> {
    const FB_BASE: u32 = 0x00FF_FFFF;
    // FB_BASE counts 16 MiB.
    const UNIT_SHIFT: u32 = 24;
    fb_location.filter(|v| *v != u32::MAX).map(|v| u64::from(v & FB_BASE) << UNIT_SHIFT)
}

/// The look over any `Hw` (the card's glue, the fake card in the ktests, the boot runner of wave 47): the
/// take-over boxed (a stage-sized stack holds only its pointer) and its lines.
pub fn look_on(hw: &mut dyn Hw, disc: &Discovery, vram_bytes: u64, gop: Option<(u64, u64)>) -> (Option<Box<Lit>>, Vec<String>) {
    let Some(map) = DcnMap::from_disc(disc) else { return (None, alloc::vec![String::from("display: the card's table names no display (DMU): nothing read")]) };
    let mc_base = mc_base(super::regs14::Regs14::from(disc).and_then(|r| hw.reg_read(r.fb_base)));
    let ctx = Ctx { vram_bytes, mc_base, gop };
    let lit = Box::new(dcntake::take(&mut HwBus(hw), &map, ctx));
    let mut lines = dcnkms::lines(&lit);
    lines.push(format!(
        "memory: VRAM {} MiB at MC {}, the firmware's picture {}",
        vram_bytes >> 20,
        mc_base.map_or(String::from("unknown (MMMC_VM_FB_LOCATION_BASE not read)"), |b| format!("{b:#x}")),
        gop.map_or(String::from("not known (no GOP framebuffer in BAR0)"), |(o, b)| format!("at VRAM offset {o:#x}, {b} bytes"))
    ));
    (Some(lit), lines)
}

/// The card's registers for the look: reads only (a write is refused here as in the attach's glue). Wave 46: over
/// any `RegIo` (the owner's BAR5, a fake in the backend's tests).
pub struct LookHw<'a>(pub &'a dyn super::runhw::RegIo);

impl Hw for LookHw<'_> {
    fn reg_read(&mut self, byte: u32) -> Option<u32> {
        self.0.read32(byte)
    }
    fn reg_write(&mut self, byte: u32, value: u32) -> bool {
        klog::event!(Error, "gx", "rdna4.dcn_write_refused", byte = klog::Hex(u64::from(byte)), value = klog::Hex(u64::from(value)); "a register write reached the display look: refused");
        false
    }
    fn mem_read(&mut self, _at: u64, _buf: &mut [u8]) -> bool {
        false
    }
    fn mem_write(&mut self, _at: u64, _data: &[u8]) -> bool {
        false
    }
    fn now_us(&mut self) -> u64 {
        time::now_ns() / 1000
    }
    fn delay_us(&mut self, _us: u64) {}
}

/// The look's line when no stage call of this boot made the card's kept mappings.
pub const NO_OWNER: &str = "display: the card has no kept mappings in this boot (no stage call made them): nothing read";

/// The look's lines for MCP `gpu`.
pub fn look(dev: &'static Device) -> Vec<String> {
    if !dev.display {
        return alloc::vec![String::from("display: the second card stays untouched (only the card with the picture is looked at)")];
    }
    let Some(_claim) = Claim::take(dev.key) else { return alloc::vec![String::from("display: a stage call of this card is running; nothing read")] };
    read(dev, false)
}

/// The look for a caller that holds the card's stage calls itself (the boot runner, `livecardboot`; thread context:
/// the owner's first make may sleep for the kernel's vmap lock).
pub fn held(dev: &'static Device) -> Vec<String> {
    read(dev, true)
}

fn read(dev: &'static Device, make: bool) -> Vec<String> {
    let Some(card) = super::live::card_now(dev) else { return alloc::vec![String::from("display: the card is not attached: nothing read")] };
    let Ok(att) = card.state.as_ref() else { return alloc::vec![String::from("display: the card's attach stopped: nothing read")] };
    let Some(bar0) = card.facts.bar0 else { return alloc::vec![String::from("display: BAR0 missing: nothing read")] };
    let gop = crate::gpu::gop().and_then(|g| g.phys.checked_sub(bar0.phys).filter(|o| o.saturating_add(g.bytes) <= bar0.bytes).map(|o| (o, g.bytes)));
    let owner = if make { super::owner::of(dev) } else { super::owner::get(dev.key).ok_or_else(|| String::from(NO_OWNER)) };
    match owner {
        Ok(o) => look_on(&mut LookHw(o.bar5()), &att.discovery, att.vram_bytes, gop).1,
        Err(e) if !make => alloc::vec![e],
        Err(e) => alloc::vec![format!("display: the card's BARs could not be mapped ({e}): nothing read")],
    }
}
