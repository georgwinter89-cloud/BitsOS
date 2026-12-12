//! Wave 58 (DI): the idle path on the fake card as the host tests and the ktests build it: the flip's rig
//! (`fakeflippair`) with the fake DMUB's ring (`fakedmubring`) beside it, the flip engine watching its CAB, and the
//! path armed as the boot's step arms it (`dcnidle::plan` and `arm` over `idleio::Bus`). The inputs are the firmware's
//! picture (`fakeflippair::PICTURE`, 2560 x 1440), the fake PMFW's answers as the step `dal` gets them (`TOLD`) and the
//! measured card's revision 1; the DMUB's places are the measured table's, inbox1 at the start of its own small
//! window (the stage's layout puts it in the DMUB's memory: `Places::of`, held by `rdna4idlecmd`).

use super::dcnidle::{self, Core, Inputs, Plan};
use super::dmubfw::RB_SIZE;
use super::fakedmubring::{FakeRing, Knobs};
use super::fakeflip::RamVram;
use super::fakeflippair::{self as fp, Pair};
use super::idleio::{Bus, Places};
use super::idleseam::Told;
use super::idleshared::Idle;
use alloc::string::String;
use alloc::sync::Arc;

/// The fake PMFW's answers on DC's mailbox as the step `dal` gets them on the fake card: the trace's 16 channels
/// (load line 2298) and its version (`fakemodel::SMU_VERSION`).
pub const TOLD: Told = Told { smu_version: super::fakemodel::SMU_VERSION, umc_channels: 16 };

pub type RigIdle = Idle<Arc<FakeRing>, Arc<RamVram>>;

pub struct Rig {
    pub ring: Arc<FakeRing>,
    pub inbox: Arc<RamVram>,
    pub idle: RigIdle,
    pub plan: Plan,
}

/// The lit HUBPs of the pair (the stream mask).
pub fn lit(p: &Pair) -> u16 {
    super::idleio::lit_of(p.hubps.iter().copied())
}

/// What the boot's step would know on the fake card.
pub fn inputs(p: &Pair) -> Inputs {
    Inputs {
        dmub_passed: true,
        dmub_unsupported: false,
        dmub_ready: true,
        told: Ok(TOLD),
        rev_id: Some(1),
        width: fp::PICTURE.width,
        height: fp::PICTURE.height,
        lit: lit(p),
        frame_ns: p.s.timing().period_ns(),
    }
}

/// The places on the measured table, inbox1 at offset 0 of its own window.
pub fn places(lit: u16) -> Result<Places, String> {
    Places::at(&fp::disc()?, lit, 0).ok_or_else(|| String::from("the measured table places no DMUB register or HUBP MALL configuration"))
}

/// The ring beside `p` with `knobs`, before anything was sent (the tests arm it, or let a stop happen first).
pub fn ring(p: &Pair, knobs: Knobs) -> Result<(Arc<FakeRing>, Arc<RamVram>, Places), String> {
    let at = places(lit(p))?;
    let inbox = Arc::new(RamVram::new(RB_SIZE as usize, 0));
    let ring = FakeRing::new(at, inbox.clone(), [0; 4], knobs);
    p.e.watch_cab(ring.cab());
    Ok((ring, inbox, at))
}

/// The path armed on `p` with `inputs` (the step's order: plan, MALL configuration, stream mask).
pub fn rig_with(p: &Pair, i: &Inputs, knobs: Knobs) -> Result<Rig, String> {
    let plan = dcnidle::plan(i)?;
    let (ring, inbox, at) = ring(p, Knobs { ways: u8::try_from(plan.ways).ok(), ..knobs })?;
    let mut bus = Bus::new(ring.clone(), inbox.clone(), at, plan.allow, |_| {});
    dcnidle::arm(&mut bus, &plan)?;
    Ok(Rig { ring, inbox, idle: Idle::new(Core::new(plan), bus), plan })
}

pub fn rig(p: &Pair) -> Result<Rig, String> {
    rig_with(p, &inputs(p), Knobs::trace())
}
