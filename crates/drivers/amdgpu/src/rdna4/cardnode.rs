//! Wave 46 (GD): the RX 9070 XT's render node: its slot (one per card, kept for the boot like the owner), its
//! registration with Linux's sysfs identity (vendor, device, revision, subsystem and the PCI path below /sys, built
//! by the 780M's `hw::live::pci_identity_of`) and its removal, and `start`, the call wave 47's boot wiring (BW,
//! `cardup` through `livecardboot`) makes after `cardrt::make` and `cardrt::register`: the job half (JB's, IN's join),
//! the backend over the kept owner, its proof (`cardcheck`), the node. `start` gathers what the card gives (the
//! owner's mappings, the attach, the PCI view, the session's facts and rings); `bring` is the rest, which the fake
//! card's boot ktest runs over its rig as well.
//!
//! The 780M's node is `hw::live::NodeSlot` (typed to its backend); a Reload after the card ran needs a power-off
//! first (DECISIONS 20.11.), so a node, once up, stays for the boot unless `stop` takes it down with no file open.

use super::attach;
use super::cardgpu::{Bars, CardGpu, CardPm, Inputs};
use super::cardup::Rt;
use super::nbregs::NbRegs;
use super::Card;
use super::jobhalf::JobHalf;
use super::hang::Hang;
use super::owner::{self, Owner, Slot};
use super::runhw::RegIo;
use super::vramio::Vram;
use crate::devs::{Device, Key};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use drm::device::Driver;
use ksync::Mutex;
use rdna4_core::metrics14::Metrics;

/// One card's node: empty until `register`, empty again after `stop`.
pub struct CardNode {
    up: Mutex<Option<(Arc<drm::Device>, Arc<CardGpu>)>>,
}

impl Default for CardNode {
    fn default() -> CardNode {
        CardNode { up: Mutex::named("amdgpu.rdna4.node", None) }
    }
}

impl CardNode {
    /// Registers the checked backend at `renderD<128 + wish>` (the card's place, as `hw::live::Slots::bind` asks).
    pub fn register(&self, gpu: Arc<CardGpu>, wish: Option<u32>) -> Result<u32, String> {
        let mut up = self.up.lock();
        if let Some((d, _)) = up.as_ref() {
            // A second node would lose the first: nothing could count its files or remove it any more.
            return Err(format!("already up on renderD{}", d.render_minor()));
        }
        let dev = drm::add_device_at(gpu.clone() as Arc<dyn Driver>, wish).map_err(|e| format!("errno {e}"))?;
        let m = dev.render_minor();
        klog::event!(Info, "gx", "rdna4.node_up", minor = m; "the RX 9070 XT answers on the render node");
        *up = Some((dev, gpu));
        Ok(m)
    }

    /// The node and the job half out, once no file is open (`Err(why)` while one is: the rings would go under it).
    /// The look and the removal are one step under the lock; a file opened after it answers ENODEV.
    pub fn stop(&self) -> Result<Option<String>, String> {
        let mut up = self.up.lock();
        let Some((d, g)) = up.as_ref() else { return Ok(None) };
        let (n, m) = (g.open_files(), d.render_minor());
        if n > 0 {
            return Err(format!("backend: {n} open files on renderD{m}: close them first; nothing was stopped"));
        }
        drm::remove_device(d);
        let jobs = g.stop_jobs().is_some();
        *up = None;
        klog::event!(Info, "gx", "rdna4.node_down", minor = m, jobs = jobs);
        Ok(Some(format!("backend: renderD{m} removed (no file was open)")))
    }

    pub fn gpu(&self) -> Option<Arc<CardGpu>> {
        self.up.lock().as_ref().map(|(_, g)| g.clone())
    }

    pub fn minor(&self) -> Option<u32> {
        self.up.lock().as_ref().map(|(d, _)| d.render_minor())
    }
}

static NODES: Slot<CardNode> = Slot::new("amdgpu.rdna4.nodes");

/// The card's node slot, kept for the boot.
pub fn of(key: Key) -> Result<&'static CardNode, String> {
    NODES.get_or_make(key, || Ok(CardNode::default()))
}

/// The card's node slot if one was made (never makes one; the round's views and checks, wave 47 RD).
pub fn get(key: Key) -> Option<&'static CardNode> {
    NODES.get(key)
}

/// The owner's mappings and hang flag for the backend.
struct Kept(&'static Owner);

impl Bars for Kept {
    fn vram(&self) -> &dyn Vram {
        self.0.vram()
    }
    fn regs(&self) -> &dyn RegIo {
        self.0.bar5()
    }
    fn hang(&self) -> &Hang {
        &self.0.hang
    }
}

/// The metrics table through the thermal taker (`liveih::metrics`).
struct LivePm(&'static Device);

impl CardPm for LivePm {
    fn metrics(&self) -> Result<Metrics, String> {
        super::liveih::metrics(self.0)
    }
    fn awake(&self, f: &mut dyn FnMut()) -> Result<(), String> {
        let _hold = super::livepm::hold_for(self.0)?;
        f();
        Ok(())
    }
}

/// What the last step's steps read of the attached card (`livecardboot`'s runtime, `start`).
pub struct Attached<'a> {
    pub card: &'a Card,
    pub att: &'a attach::Attached,
    pub bar0: attach::BarFact,
    pub n: NbRegs,
}

/// The card as its read-only attach left it, with its BAR0 and its table's registers.
pub fn attached(dev: &Device) -> Result<Attached<'_>, String> {
    let card = super::live::card_now(dev).ok_or("the card is not attached")?;
    let att = card.state.as_ref().map_err(|e| format!("the card's attach stopped: {e:?}"))?;
    let bar0 = card.facts.bar0.ok_or("BAR0 missing")?;
    let n = NbRegs::of(&att.discovery).ok_or("the card's table does not name its registers")?;
    Ok(Attached { card, att, bar0, n })
}

/// Wave 47's call (BW): the job half and the backend over the card's kept owner and `rt` (the runtime the step
/// made), proven, on its node. `Ok((minor, lines))`. Thread context, no driver lock held; the runtime's hooks must
/// be registered (`cardrt::register` into `ihhooks::HOOKS`). Under the session's lock, once: what INFO answers
/// (`cardinfo::facts` reads MES's and SDMA's pieces), then the rings out of the session (`jobstart::take`, which
/// empties them); without it the job half's rungs and thread (`jobstart::on_card`), then the backend with the job
/// half behind `CardJobs`, its proof, the node.
pub fn start(dev: &'static Device, rt: &Rt) -> Result<(u32, alloc::vec::Vec<String>), String> {
    let o = owner::get(dev.key).ok_or("the card has no kept mappings in this boot")?;
    let Attached { card, att, bar0, n } = attached(dev)?;
    let pci = dev.pci.as_ref().ok_or("the card has no PCI function")?;
    let identity = crate::hw::live::pci_identity_of(pci).ok_or("the card is not in the PCI view")?;
    let gop = crate::gpu::gop().and_then(|g| g.phys.checked_sub(bar0.phys).filter(|o| o.saturating_add(g.bytes) <= bar0.bytes).map(|o| (o, g.bytes)));
    let hdp = super::sdmaregs::SdmaRegs::from(&att.discovery).and_then(|x| x.hdp_flush_dwords()).ok_or("NBIF's HDP flush registers have no place in BAR5")?;
    let (facts, mc_base, flush, parts) = {
        let mut s = dev.stages.0.lock();
        let facts = super::cardinfo::facts(&s, att, &card.facts)?;
        let mc_base = s.layout.as_ref().ok_or("no layout in this boot")?.mc_base;
        let flush = s.flush_regs(&n).ok_or("the card's table does not name the HDP flush")?;
        let parts = super::jobstart::take(&mut s)?;
        (facts, mc_base, flush, parts)
    };
    let (jobs, rungs) = super::jobstart::on_card(dev, o, rt.kept, parts, flush, n, hdp)?;
    let i = Inputs { rt: rt.arc.clone(), bars: Arc::new(Kept(o)), pm: Arc::new(LivePm(dev)), facts, mc_base, flush, pci: identity, disc: att.discovery.clone(), vram_bytes: att.vram_bytes, gop };
    bring(i, jobs, rungs, of(dev.key)?, u32::try_from(dev.index).ok())
}

/// The backend over `jobs` (started with its thread, `rungs` its lines), its proof and the node in `slot` at
/// `renderD<128 + wish>`: the minor and every line (the rungs', the proof's), each also in the log. A proof that
/// fails ends the job half again (nothing of a program ran on it) and leaves no node.
pub fn bring(i: Inputs, jobs: Arc<JobHalf<'static>>, rungs: alloc::vec::Vec<String>, slot: &CardNode, wish: Option<u32>) -> Result<(u32, alloc::vec::Vec<String>), String> {
    for l in &rungs {
        klog::event!(Info, "gx", "rdna4.jobs_rung", line = l.as_str());
    }
    let gpu = CardGpu::new(i);
    gpu.start_jobs(jobs.clone())?;
    // Nothing of a program ran on the job half yet: it ends again with the backend's hold on it.
    let end_jobs = || {
        drop(gpu.stop_jobs());
        jobs.stop().len()
    };
    let proof = match super::cardcheck::run(&gpu) {
        Ok(l) => l,
        Err(e) => {
            klog::event!(Warn, "gx", "rdna4.backend_refused", held = end_jobs(), why = e.as_str());
            return Err(e);
        }
    };
    for l in &proof {
        klog::event!(Info, "gx", "rdna4.backend_check", line = l.as_str());
    }
    let m = match slot.register(gpu.clone(), wish) {
        Ok(m) => m,
        Err(e) => {
            klog::event!(Warn, "gx", "rdna4.node_refused", held = end_jobs(), why = e.as_str());
            return Err(e);
        }
    };
    Ok((m, rungs.into_iter().chain(proof).collect()))
}
