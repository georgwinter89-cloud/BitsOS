//! Wave 45, the joins of MM, VM, FR and RT: what the card's kept owner holds once the chain passed, for the life of
//! the boot. The VRAM heap the chain's stages used becomes the runtime's (`cardmem::CardMem` over it, its windows
//! slices of the owner's one BAR0 mapping, `ownerio`), the client VMs take their tables from its table heap
//! (`vmhub::CardVms`), and the IH hooks the job half's fences and faults come through are registered for the card
//! (`jobih`, `ihhooks::HOOKS`).
//!
//! Made after the chain, never at a stage call: until the chain's last stage the heap is the stages' (they take and
//! give ranges of it), and from here on no stage takes from it again (a later stage that needs VRAM finds no
//! manager in the session and stops with its plain line, `messtage`'s "zuerst den Speicher der Karte einrichten").
//! The boot makes it: `hw::boot::start` -> `livecardboot::start` -> `cardboot::spawn` -> `cardup::run`, whose
//! `livecardboot::LiveSteps::runtime` calls `make` once the chain stood (through `Owner::runtime` with
//! `ownerio::inputs`); wave 46's backend (GD) and job half (JB) use it. The path's rules and lock order are in
//! plan/CONTRACTS.md section 4 ("The RX 9070 XT's desktop path").

use super::attach::BarFact;
use super::cardcarve::{self, HdpFlush};
use super::cardmem::{self, CardInputs, CardMem, TABLE_RESERVE};
use super::ihhooks::{IvHook, Table};
use super::jobih::{FaultHook, FenceHook};
use super::nbregs::NbRegs;
use super::stage::Session;
use super::vmhub::CardVms;
use super::{ringih, sdmaih};
use crate::devs::Key;
use crate::hw::heap::CarveIo;
use alloc::string::String;
use alloc::sync::Arc;
use ksync::Mutex;

/// The card's runtime.
pub struct CardRt {
    pub mem: CardMem,
    pub vms: Mutex<CardVms>,
    pub fences: Arc<FenceHook>,
    pub faults: Arc<FaultHook>,
    /// The gfx kernel queue's work area's MC address (`gart12::WORK_AREA`): every program's VM holds a page of its
    /// own there (`cardvm`).
    pub work_area: Option<u64>,
}

/// What `make` takes besides the session: BAR0, the CPU's way to it and the HDP flush (the owner's, `ownerio`, on
/// the card), DEV_INFO's texture channel caches.
pub struct RtInputs {
    pub bar0: BarFact,
    pub raw: Arc<dyn CarveIo>,
    pub hdp: Arc<dyn HdpFlush>,
    pub tcc: u32,
    pub gtt_total: u64,
}

/// The runtime out of a session whose chain passed: the session keeps no heap afterwards. `n` names the card's
/// registers (the HDP flush). The fence sources are registered at the session's reader as well, so the IH
/// thread's reader takes them and hands them on.
pub fn make(s: &mut Session, n: &NbRegs, i: RtInputs) -> Result<CardRt, String> {
    if s.sdma.up.is_none() || s.mes.up.is_none() || s.nb.ih.is_none() {
        return Err(String::from("the chain did not pass to its last stage (sdma) in this boot"));
    }
    let (mc_base, l) = match (s.layout.as_ref(), s.nb.gart.as_ref()) {
        (Some(v), Some(g)) => (v.mc_base, g.l),
        _ => return Err(String::from("no layout or GART in this boot")),
    };
    let f = s.flush_regs(n).ok_or("the card's table does not name the HDP flush")?;
    let work_area = s.nb.gart.as_ref().and_then(|g| g.work_area()).map(|w| w.0);
    let heap = s.bump.take().ok_or("the VRAM heap was taken already")?;
    let inputs = CardInputs { heap: cardcarve::shared(heap), bar0: i.bar0, mc_base, raw: i.raw, hdp: i.hdp, table_reserve: TABLE_RESERVE, gtt_total: i.gtt_total, tcc: i.tcc };
    let Some(mem) = CardMem::new(inputs) else {
        return Err(String::from("BAR0 does not show all of VRAM: no memory for the desktop (rdna4.vram.bar_small)"));
    };
    let vms = Mutex::named("amdgpu.rdna4.vms", CardVms::new(mem.heaps.clone(), l, f));
    if let Some(ih) = s.nb.ih.as_mut() {
        ringih::register(ih);
        sdmaih::register(ih);
    }
    Ok(CardRt { mem, vms, fences: Arc::new(FenceHook::default()), faults: Arc::new(FaultHook::default()), work_area })
}

/// The runtime's hooks into `t` for card `key` (the kernel's `ihhooks::HOOKS`).
pub fn register(rt: &CardRt, key: Key, t: &Table) {
    for (c, src) in FenceHook::SOURCES {
        t.register(key, c, src, rt.fences.clone() as Arc<dyn IvHook>);
    }
    for (c, src) in FaultHook::SOURCES {
        t.register(key, c, src, rt.faults.clone() as Arc<dyn IvHook>);
    }
}

/// GTT's size for `RtInputs` (half of RAM, as for the 780M).
pub fn gtt_total() -> u64 {
    cardmem::gtt_size()
}
