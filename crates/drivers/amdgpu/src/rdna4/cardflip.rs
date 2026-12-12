//! Wave 46 (DF): the kernel glue of the RX 9070 XT's flip. The scanout pair (`dcnscan::CardScanout`) over the kept
//! owner's BAR5 (the registers) and its one write-combined mapping of BAR0 (A1's window), with gopfb's live window
//! of the firmware's picture as A0; gopfb's fbdev view of it for the console and bitscomp (`scanflip::Flips`:
//! `begin`/`commit` for the console's frames, `direct_buffer` for FBIO_BITSOS_SCANOUT's two windows); and its
//! Quiesce (Reload, reboot, panic: A0 back if a flip was ordered, so the next boot finds the firmware's picture).
//!
//! Wave 47 (BW): the card's start calls `attach` once the chain ran and the runtime was made (`cardup` through
//! `livecardboot`), then `install` through Linux's console rule (`consoleslot`: gopfb's one flip engine is the
//! driver's whose GPU shows the firmware's picture; the 780M installs its own only where it shows it). gopfb gets
//! the pair behind `flipoff::ENGINE`, which a hang of the card gives up (row `hang-picture`).

use super::cardrt::CardRt;
use super::dcnflip::Dcn401;
use super::dcnflipbus::Listed;
use super::dcnlit::Ctx;
use super::dcnmap::DcnMap;
use super::dcnscan::{self, CardScanout, Picture, VramFb};
use super::runhw::RegIo;
use super::vramheap::SCANOUT_B;
use crate::devs::Device;
use crate::live::KClock;
use crate::scanflip::Flips;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use gopfb::{GopFb, Layout};
use hal::mmio::IoMem;
use ksync::Once;

/// The card's pair as the kernel holds it.
pub type KCard = CardScanout<&'static IoMem, KClock>;

static PAIR: Once<Result<KCard, String>> = Once::new();

/// The pair if `attach` made it (never builds; any context).
pub fn get() -> Option<&'static KCard> {
    PAIR.get().and_then(|r| r.as_ref().ok())
}

/// Why the card does not flip in this boot: the attach's refusal, or that nothing attached yet (wave 47, RD).
pub fn why_off() -> String {
    match PAIR.get() {
        Some(Ok(_)) => String::from("the RX 9070 XT flips"),
        Some(Err(why)) => format!("the RX 9070 XT does not flip in this boot (flip.card_off): {why}"),
        None => String::from("the RX 9070 XT's flip was not attached in this boot"),
    }
}

/// Takes the display over for flips, once per boot (a failure is kept, as the owner's is): thread context, no
/// lock held, after the chain passed and `rt` was made.
pub fn attach(dev: &'static Device, rt: &CardRt) -> Result<&'static KCard, String> {
    PAIR.get_or_init(|| {
        let r = build(dev, rt);
        match &r {
            Ok(s) => klog::event!(Info, "dcn", "flip.card_ready", card = dev.index, otg = s.otg(), pipes = s.pipes().len(),
                period_ns = s.timing().period_ns(), refresh_mhz = s.timing().refresh_mhz();
                "the RX 9070 XT flips between the firmware's picture and scanout B"),
            Err(why) => klog::event!(Warn, "dcn", "flip.card_off", card = dev.index, why = why.as_str(); "the RX 9070 XT does not flip"),
        }
        r
    })
    .as_ref()
    .map_err(String::clone)
}

fn build(dev: &'static Device, rt: &CardRt) -> Result<KCard, String> {
    let super::cardnode::Attached { att, bar0, .. } = super::cardnode::attached(dev)?;
    let owner = super::owner::get(dev.key).ok_or("the card has no kept mappings in this boot")?;
    let (fb, a0_window) = gopfb::live().ok_or("no live GOP framebuffer window")?;
    if gopfb::Layout::from_bootinfo(&fb) != Ok(Layout::Bgrx) {
        return Err(String::from("the GOP's pixels are not B, G, R, x (the flip's ARGB8888)"));
    }
    let off = fb.phys.checked_sub(bar0.phys).ok_or("the GOP framebuffer is not in BAR0")?;
    let map = DcnMap::from_disc(&att.discovery).ok_or("the card's table names no display")?;
    // VRAM's MC base as Linux reads it (`mmhub_v4_1_0_get_fb_location`) and the take-over's look reads it.
    let fb_base = super::regs14::Regs14::from(&att.discovery).ok_or("the card's table does not place MMHUB")?.fb_base;
    let mc_base = super::livedcn::mc_base(RegIo::read32(owner.bar5(), fb_base)).ok_or("MMMC_VM_FB_LOCATION_BASE did not read")?;
    let picture = Picture { mc: mc_base + off, width: fb.width, height: fb.height, stride: fb.stride };
    let ctx = Ctx { vram_bytes: att.vram_bytes, mc_base: Some(mc_base), gop: Some((off, picture.bytes())) };
    let bar5 = owner.bar5();
    let lit = Box::new(super::dcntake::take(&mut |b: u32| RegIo::read32(bar5, b), &map, ctx));
    let b = rt.mem.heap.lock().named(SCANOUT_B).map(|(_, o)| o.range.clone()).ok_or("the heap holds no scanout B")?;
    let plan = dcnscan::plan(&lit, &map, picture, mc_base + b.start..mc_base + b.end)?;
    let geometry = |t: Arc<dyn gopfb::FbTarget>, via| GopFb::new(t, fb.width, fb.height, fb.stride, Layout::Bgrx, via).map_err(|e| format!("{via}: {e:?}"));
    let a0 = geometry(a0_window, "dcn401.a0")?;
    let a1 = geometry(Arc::new(VramFb { vram: owner.vram(), start: b.start, len: b.end - b.start }), "dcn401.a1")?;
    let s = plan.scanout(bar5, KClock, [a0, a1])?;
    devmodel::register_quiesce(Arc::new(CardQuiesce));
    Ok(s)
}

/// gopfb's view of the pair (`gopfb::fbdev::flip`), behind the hang's door (`flipoff::ENGINE`).
pub(super) type Provider = Flips<Listed<&'static IoMem>, KClock, Dcn401>;
pub(super) static PROVIDER: Provider = Flips::new(get);

/// Makes the pair gopfb's flip engine (`consoleslot::take` asks first whether the card shows the console). Err while
/// another one is installed: a plain line for the start's stop, not a bool it could drop.
pub fn install() -> Result<(), &'static str> {
    if gopfb::fbdev::flip::install(&super::flipoff::ENGINE) {
        Ok(())
    } else {
        Err("the RX 9070 XT's flip is not gopfb's flip engine: another one holds its one slot")
    }
}

/// Who holds gopfb's one flip slot (wave 47, RD: the round's view of the slot).
pub fn holder() -> &'static str {
    holder_of(gopfb::fbdev::flip::get(), &super::flipoff::ENGINE)
}

/// Who holds `slot`, where `card` is the engine the card installs (`install`: the pair behind the hang's door).
pub fn holder_of(slot: Option<&dyn gopfb::fbdev::flip::ScanoutFlip>, card: &dyn gopfb::fbdev::flip::ScanoutFlip) -> &'static str {
    match slot {
        None => "no flip engine holds gopfb's slot",
        Some(f) if core::ptr::addr_eq(f, card) => "the RX 9070 XT's flip holds gopfb's slot",
        Some(_) => "another flip engine (the 780M's) holds gopfb's slot",
    }
}

struct CardQuiesce;

impl devmodel::Quiesce for CardQuiesce {
    fn name(&self) -> &str {
        "amdgpu.rdna4.flip"
    }
    fn quiesce(&self) {
        // A Quiesce logs nothing (interrupts off, other CPUs parked) and RAM does not outlive the restart that
        // follows, so a failed restore is recorded by the card itself: the next boot's take-over reads the surface
        // and refuses one that is not on A0.
        if let Some(s) = get() {
            let _ = s.restore();
        }
    }
}
