//! Wave 58 (DI): the kernel glue of DC's idle optimisation on the card that shows the picture (`dcnidle` says what
//! and why). The boot's last step attaches it after the flip (`cardup`, step `idle`), once:
//!
//! 1. the inputs, each from its owner: the stage `dmub`'s state and the step `dal`'s mailbox answers once it replayed
//!    Linux's commit (the session, read once; `idleseam::of`: on the firmware's mode it did not), the card's revision, the flip pair's lit HUBPs, picture and frame (`cardflip`); a missing one is
//!    one plain line (`rdna4.dmub.idle_stopped`) and nothing is sent;
//! 2. the sends of Linux's commit (`dcnidle::arm`): each lit HUBP's MALL configuration, the stream mask;
//! 3. the Reload hook (registered after the flip's, so it runs first: hooks run newest first) and the thread
//!    `amdgpu-rdna4-idle`, which waits for each ordered flip to land through the hang's door, ENTERs when nothing
//!    touches the display, and runs the ISM's deadlines.
//!
//! The flip's calls leave idle first (`idleflip`); the hang leaves it after the flip's calls left and before the
//! picture is given back (`flipoff::give_up`). The thread ends on a lost card, a shut door or a stop.

use super::cardflip::{KCard, PROVIDER, Provider};
use super::dcnidle::{self, Core, Inputs};
use super::idleflip::IdleFlip;
use super::idleio::{Bus, Places};
use super::idleshared::{Idle, Report};
use super::vramio::Vram;
use crate::devs::Device;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use gopfb::fbdev::flip::{FlipError, ScanoutFlip};
use hal::mmio::IoMem;
use ksync::Once;
use rdna4_core::dmubcmd::RB_CMD_SIZE;

pub type KIdle = Idle<&'static IoMem, &'static dyn Vram>;
type KBus = Bus<&'static IoMem, &'static dyn Vram>;

/// The longest the thread sleeps with nothing armed (it looks at the hang and the door then); BitsOS's own, row
/// `idle-trigger`. A call inside wakes it at its end, so this bounds only a missed wake.
const LOOK_NS: u64 = 1_000_000_000;
/// The shortest sleep, so a deadline that just passed is not a busy loop (BitsOS's own, row `idle-trigger`).
const MIN_NS: u64 = 100_000;

/// The path, the places and the plan's allow (the Reload's spare bus pins the same entries).
static IDLE: Once<Result<(KIdle, Places, [u8; RB_CMD_SIZE]), String>> = Once::new();
static STARTED: AtomicBool = AtomicBool::new(false);

/// The idle path if the attach made it (any context).
pub fn get() -> Option<&'static KIdle> {
    IDLE.get().and_then(|r| r.as_ref().ok()).map(|(i, _, _)| i)
}

/// The flip engine gopfb gets behind the hang's door.
pub(super) type Engine = IdleFlip<Provider, &'static IoMem, &'static dyn Vram>;
pub(super) static FLIP: Engine = IdleFlip::new(&PROVIDER, get, time::now_ns);

/// The journal's look, None without a path.
pub fn report() -> Option<Report> {
    get()?.report()
}

/// The boot's step, once (thread context, no driver lock held, after `cardflip::attach`): the path, its Reload hook
/// and its thread. Ok: the step's line; Err: why the path is off (the caller says it once).
pub fn up(dev: &'static Device) -> Result<String, String> {
    let (idle, places, allow) = IDLE.get_or_init(|| build(dev)).as_ref().map_err(String::clone)?;
    if STARTED.swap(true, Ordering::AcqRel) {
        return Err(String::from("the idle path was started once already in this boot"));
    }
    let pair = super::cardflip::get().ok_or("the card does not flip in this boot")?;
    let owner = super::owner::get(dev.key).ok_or("the card has no kept mappings in this boot")?;
    devmodel::register_quiesce(Arc::new(IdleQuiesce { idle, bar5: owner.bar5(), vram: owner.vram(), places: *places, allow: *allow }));
    sched::spawn("amdgpu-rdna4-idle", sched::Class::Normal, move || run(idle, pair, owner)).map_err(|e| format!("the idle thread: {e:?}"))?;
    Ok(String::from("the display's idle optimisation runs: CAB_FOR_SS at a static desktop as Linux sends it"))
}

fn build(dev: &'static Device) -> Result<(KIdle, Places, [u8; RB_CMD_SIZE]), String> {
    let pair = super::cardflip::get().ok_or("the card does not flip in this boot")?;
    let super::cardnode::Attached { att, .. } = super::cardnode::attached(dev)?;
    let owner = super::owner::get(dev.key).ok_or("the card has no kept mappings in this boot")?;
    let lit = super::idleio::lit_of(pair.pipes().iter().map(|p| usize::from(p.hubp)));
    let (w, h) = pair.size();
    let (inputs, places, pstate) = {
        let s = dev.stages.0.lock();
        let d = &s.dmub;
        let i = Inputs {
            dmub_passed: d.passed,
            dmub_unsupported: d.unsupported,
            dmub_ready: d.ready.is_some(),
            told: super::idleseam::of(&s.dal),
            rev_id: att.rev_id,
            width: w,
            height: h,
            lit,
            frame_ns: pair.timing().period_ns(),
        };
        (i, Places::of(&att.discovery, d, lit), s.dal.pstate)
    };
    let plan = dcnidle::plan(&inputs)?;
    let places = places.ok_or("the card's table does not place the DMUB's inbox or the HUBPs' MALL configuration")?;
    let mut bus: KBus = Bus::new(owner.bar5(), owner.vram(), places, plan.allow, time::delay_us);
    let reads = dcnidle::arm(&mut bus, &plan)?;
    klog::event!(Info, "gx", "rdna4.dcn.idle_armed", lit = klog::Hex(u64::from(lit)), smu_version = klog::Hex(u64::from(plan.smu_version)), uclk_pstate = pstate.name(), ways = plan.ways, mall_bytes = plan.mall_bytes, max_cab = plan.max_cab, gpint_reads = reads;
        "the DMUB knows the lit pipes; idle is allowed after Linux's hysteresis at a static desktop");
    Ok((Idle::new(Core::new(plan), bus), places, plan.allow))
}

fn run(idle: &'static KIdle, pair: &'static KCard, o: &'static super::owner::Owner) {
    loop {
        if o.hang.is_lost() {
            return;
        }
        let seen = pair.state().ordered;
        // A flip given up late counts as landed (the pair's own rule); a shut door is the hang's.
        if seen > 0 && super::flipoff::ENGINE.wait(seen) == Err(FlipError::Off) {
            return;
        }
        let Some(next) = idle.tick(time::now_ns(), || pair.state().ordered == seen) else { return };
        let now = time::now_ns();
        idle.sleep(next.map_or(LOOK_NS, |t| t.saturating_sub(now)).clamp(MIN_NS, LOOK_NS));
    }
}

/// The hang: idle left before the picture is given back (`flipoff::give_up`, after the flip's calls left).
pub fn leave_for_hang() -> Result<(), String> {
    match get() {
        Some(i) => i.leave(time::now_ns(), "the card hung"),
        None => Ok(()),
    }
}

struct IdleQuiesce {
    idle: &'static KIdle,
    bar5: &'static IoMem,
    vram: &'static dyn Vram,
    places: Places,
    allow: [u8; RB_CMD_SIZE],
}

impl devmodel::Quiesce for IdleQuiesce {
    fn name(&self) -> &str {
        "amdgpu.rdna4.idle"
    }
    fn quiesce(&self) {
        let mut spare: KBus = Bus::new(self.bar5, self.vram, self.places, self.allow, time::delay_us);
        self.idle.quiesce(&mut spare);
    }
}
