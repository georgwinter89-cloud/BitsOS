//! Wave 45, item RT: the card's start at boot on the real card (`cardboot::Chip`): the measurement's card glue
//! (`messlive::Live`: every stage and look through `livestage::run_one`, the card's stage calls held for the run),
//! the kernel's clock, the stick's folder, and the IH thread's start as `liveih` recorded it. Wave 47 (BW): the
//! boot calls `start` for the card whose firmware picture is the console (`hw::boot::start`), and the last step
//! (`cardup::Steps`) runs on the card's kept owner: the runtime (`cardrt::make` over `ownerio::inputs`), the hang's
//! thread, `cardnode::start`, `cardflip::attach` and gopfb's flip engine (`consoleslot`).

use super::cardboot::{self, Chip, Fail};
use super::cardup::{self, Rt, Steps};
use super::ihhooks::Table;
use super::messcheck::Facts;
use super::messlive::Live;
use super::messung::{Card, Took};
use super::regs14::Regs14;
use super::session::Session;
use super::stage::Stage;
use super::thermal::Look;
use crate::devs::{Device, Family, Key};
use crate::hw::boot::{BOUND_NS, STICK_DIR, Screen};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub struct LiveChip {
    dev: &'static Device,
    /// The card's stage calls, held from the claim to the release.
    live: Option<Live>,
}

const NOT_HELD: &str = "the card's stage calls are not held by the start";

impl LiveChip {
    pub fn new(dev: &'static Device) -> LiveChip {
        LiveChip { dev, live: None }
    }
}

impl Card for LiveChip {
    fn facts(&mut self) -> Facts {
        match self.live.as_mut() {
            Some(l) => l.facts(),
            None => Facts { key: self.dev.key, vendor: 0, device: 0, revision: 0, display: false, driver: None, attach: Err(String::from(NOT_HELD)), link: String::from("-"), files: Vec::new(), rev_id: None },
        }
    }
    fn stage(&mut self, st: Stage) -> Result<Took, String> {
        self.live.as_mut().ok_or_else(|| String::from(NOT_HELD))?.stage(st)
    }
    fn snapshot(&mut self) -> String {
        self.live.as_mut().map_or_else(|| String::from(NOT_HELD), |l| l.snapshot())
    }
    fn regs(&mut self) -> Option<(Regs14, u64)> {
        self.live.as_mut()?.regs()
    }
    fn session(&mut self, f: &mut dyn FnMut(&Session)) {
        f(&self.dev.stages.0.lock())
    }
    fn thermal(&mut self) -> Look {
        super::liveih::thermal_look_run(self.dev)
    }
}

impl Chip for LiveChip {
    fn now_ns(&mut self) -> u64 {
        time::now_ns()
    }
    fn sleep_ns(&mut self, ns: u64) {
        sched::sleep_ns(ns);
    }
    fn stick_ready(&mut self) -> bool {
        vfs::root_ns().lookup(STICK_DIR).is_ok()
    }
    fn claim(&mut self) -> bool {
        self.live = Live::new(self.dev).ok();
        self.live.is_some()
    }
    fn release(&mut self) {
        self.live = None;
    }
    fn reader(&mut self) -> Result<(), String> {
        super::liveih::reader(self.dev.key).unwrap_or_else(|| Err(String::from("its start was never asked")))
    }
    fn look(&mut self) -> Vec<String> {
        super::livedcn::held(self.dev)
    }
    fn up(&mut self, deadline: u64, lines: &mut Vec<String>) -> Result<u32, (Fail, String)> {
        cardup::run(&mut LiveSteps(self.dev), &mut || crate::hw::boot::in_time(time::now_ns(), deadline), lines)
    }
}

/// The last step on the card that shows the picture, over its kept owner (made by the chain's first stage).
struct LiveSteps(&'static Device);

impl LiveSteps {
    fn owner(&self) -> Result<&'static super::owner::Owner, String> {
        super::owner::get(self.0.key).ok_or_else(|| String::from("the card has no kept mappings in this boot"))
    }
}

impl Steps for LiveSteps {
    /// Under the session's lock, taken inside the owner's runtime slot (the slot's lock outside the session's, as
    /// the owner's own make).
    fn runtime(&mut self) -> Result<Rt, String> {
        let dev = self.0;
        let o = self.owner()?;
        let super::cardnode::Attached { bar0, n, .. } = super::cardnode::attached(dev)?;
        let tcc = drm::profile_9070xt::RADEON_9070XT.dev_info.num_tcc_blocks;
        o.runtime(|| {
            let mut s = dev.stages.0.lock();
            let f = s.flush_regs(&n).ok_or("the card's table does not name the HDP flush")?;
            super::cardrt::make(&mut s, &n, super::ownerio::inputs(o, bar0, &f, tcc))
        })
        .map_err(String::clone)?;
        let (arc, kept) = o.runtime_if_made().zip(o.runtime_made()).ok_or("the card's runtime was not kept")?;
        Ok(Rt { arc, kept })
    }
    fn hooks(&self) -> (Key, &'static Table) {
        (self.0.key, &super::ihhooks::HOOKS)
    }
    fn watch(&mut self) -> Result<(), String> {
        super::cardhang::watch(&self.owner()?.hang, self.0.index, &super::cardhang::LIVE)
    }
    fn node(&mut self, rt: &Rt) -> Result<(u32, Vec<String>), String> {
        super::cardnode::start(self.0, rt)
    }
    fn flip(&mut self, rt: &Rt) -> Result<String, String> {
        let pair = super::cardflip::attach(self.0, rt.kept)?;
        crate::consoleslot::take(self.0, super::cardflip::install)?;
        Ok(format!("the flip stands on OTG{} with {} pipes; gopfb's flip engine is the card's", pair.otg(), pair.pipes().len()))
    }
    fn dal(&mut self, rt: &Rt) -> Result<String, String> {
        super::dallive::up(self.0, rt.kept)
    }
    fn idle(&mut self) -> Result<String, String> {
        super::cardidle::up(self.0)
    }
    fn power(&mut self) -> Result<String, String> {
        super::livepm::start(self.0)
    }
}

/// The card's start at boot, on a thread of its own (`hw::boot::start` calls it for the RX 9070 XT that shows the
/// picture).
pub fn start(dev: &'static Device, screen: &'static dyn Screen) -> Result<(), String> {
    if dev.family != Family::Rdna4 {
        return Err(String::from("no RX 9070 XT"));
    }
    cardboot::spawn(dev.key, dev.index, LiveChip::new(dev), BOUND_NS, screen)
}
