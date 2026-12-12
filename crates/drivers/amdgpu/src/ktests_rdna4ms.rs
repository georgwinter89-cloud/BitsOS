//! Mesa's first day on the RX 9070 XT, against the fake card. `gx.rdna4.ms.up` brings the fake card up
//! through the boot's own start (`cardboot::spawn` with `cardup::run` as its last step over the fake's steps,
//! `ktests_rdna4bootrig`: the chain of 20, the runtime, the hang's thread, the job half with its thread, the backend,
//! the proof `cardcheck`, the node at renderD128 with Linux's PCI path 0000:04:00.0, the flip) and leaves it up for
//! the programs host/tests/gx/40-mesa-day-one.sh starts over MCP:
//! libdrm's tests, `eglinfo`, `peglgears`. `gx.rdna4.ms.down` looks afterwards at what they left: every file closed,
//! everything the backend held given back, no job held, the card not hung, the fake card refused nothing, and the
//! node removed. Both are of the scenario's run only (`Run`): the rig stays up between them on purpose.
//!
//! The fake's BAR0 has made-up addresses, so the rig's heap gives each VRAM object pages of RAM a program maps
//! (`CarveIo::object_pages`) and the model keeps that object's VRAM in them; and the model's system memory is
//! made up too, so it reaches each GTT object's pages through the object (`CarveIo::system_object`,
//! `fakeprogpages`): the program's stores, the kernel's wipe and the fake engines' reads and writes reach one copy.

use crate::devs::Key;
use crate::hw::boot::BOUND_NS;
use crate::hw::heap::{CarveIo, MemKind, ObjectPages, Window};
use crate::ktests_rdna4bootrig::{Out, Said, chip, done};
use crate::rdna4::cardboot;
use crate::rdna4::cardcheck::{self, Holds};
use crate::rdna4::fakefiles::model;
use crate::rdna4::jobfake::FakeBars;
use crate::rdna4::ownerio::OwnerIo;
use drm::dma_buf::Exporter;
use drm::gpu::{BoPlace, GpuDevice};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use ksync::SpinLock;
use ktest::kassert;
use mm::device::Aperture;
use mm::dma_pages::{DmaPages, PinOwner};

/// The fake card's key: Linux's 0000:04:00.0, the bus the fake's facts carry.
const KEY: Key = Key::new(0, 4, 0, 0);
/// renderD128, as the card is the boot's first GPU.
const PLACE: usize = 0;

/// A VRAM object's pages as a program maps them and the model reaches them.
struct ProgVram(Arc<DmaPages>);

impl Window for ProgVram {
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        self.0.read(off, out)
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        self.0.write(off, data)
    }
}

impl ObjectPages for ProgVram {
    fn aperture(&self) -> Aperture {
        Aperture::Pages(self.0.clone())
    }
}

/// The heap's windows over the model, and RAM pages for each VRAM object.
pub(crate) struct ProgramMaps {
    pub(crate) io: OwnerIo,
    pub(crate) bars: &'static FakeBars,
}

impl CarveIo for ProgramMaps {
    fn map(&self, range: Range<u64>, kind: MemKind) -> Option<Arc<dyn Window>> {
        self.io.map(range, kind)
    }
    fn barrier(&self) {
        self.io.barrier()
    }
    /// No MMIO aperture: the fake's BAR0 is no device memory the kernel's mapper knows.
    fn mappable(&self) -> bool {
        false
    }
    fn system_object(&self, mem: &Arc<dyn Exporter>) {
        if !matches!(self.bars.lend(|m| m.adopt_sys(mem)), Ok(true)) {
            klog::event!(Error, "gx", "rdna4.ms.not_adopted", bytes = mem.size(); "a GTT object the fake card cannot reach");
        }
    }
    fn object_pages(&self, range: Range<u64>) -> Option<Arc<dyn ObjectPages>> {
        let len = range.end.checked_sub(range.start)?;
        let pages = match DmaPages::alloc(len / crate::bo::PAGE, Default::default()) {
            Ok(p) => p,
            Err(e) => {
                klog::event!(Error, "gx", "rdna4.ms.no_pages", bytes = len, why = format!("{e:?}").as_str());
                return None;
            }
        };
        let p = Arc::new(ProgVram(pages));
        let w: Arc<dyn Window> = p.clone();
        match self.bars.lend(|m| m.adopt_prog(range.start, len, &w)) {
            Ok(true) => Some(p),
            r => {
                klog::event!(Error, "gx", "rdna4.ms.not_adopted", at = klog::Hex(range.start), why = format!("{r:?}").as_str());
                None
            }
        }
    }
}

/// The rig while it is up, and what its backend held right after the boot's start.
struct Up {
    out: &'static Out,
    holds: Holds,
    /// What the fake card refused in the chain (none, as the start passed).
    refused: usize,
}

static UP: SpinLock<Option<Up>> = SpinLock::named("amdgpu.rdna4.ms.up", None);

/// The fake card up through the boot's own start on renderD<128 + place>, its VRAM objects pages programs map.
#[inline(never)]
fn boot_up(key: Key, place: usize, said: &'static Said) -> Result<Up, String> {
    let out = Out::over(key, place, |io, bars| Arc::new(ProgramMaps { io, bars }));
    cardboot::spawn(out.key, place, chip(model(), out)?, BOUND_NS, said)?;
    let a = done(out.key)?;
    let minor = 128 + u32::try_from(place).map_err(|_| "no place")?;
    if !a.starts_with(&format!("boot: PASS: up on renderD{minor}")) {
        return Err(format!("the boot's start: {a}"));
    }
    let g = out.slot.gpu().ok_or("the start left no backend")?;
    let refused = out.bars.get().ok_or("no bars")?.lend(|m| m.refused.len())?;
    Ok(Up { out, holds: cardcheck::holds(&g), refused })
}

/// The fake card up on renderD128 for the scenario's programs.
#[inline(never)]
fn up() -> ktest::TestResult {
    static SAID: Said = Said::new("ktest.rdna4.ms.said");
    kassert!(UP.lock().is_none(), "the fake card is up already in this boot");
    let u = boot_up(KEY, PLACE, &SAID)?;
    *UP.lock() = Some(u);
    Ok(())
}
ktest::ktest!("gx.rdna4.ms.up", Run("gx/40-mesa-day-one"), up);

/// What the programs left: nothing open, everything back, no job held, the card not hung, nothing refused. Every
/// look is made and all that is wrong is said at once (the scenario asks this after a failed step too).
fn left(u: &Up) -> Result<Vec<String>, String> {
    let g = u.out.slot.gpu().ok_or("no backend")?;
    let bars = u.out.bars.get().ok_or("no bars")?;
    let mut wrong = Vec::new();
    let refused: Vec<String> = bars.lend(|m| m.refused.iter().skip(u.refused).cloned().collect())?;
    if !refused.is_empty() {
        wrong.push(format!("the fake card refused: {refused:?}"));
    }
    let dropped = bars.lend(|m| m.nb.prog_refused.load(core::sync::atomic::Ordering::Relaxed))?;
    if dropped != 0 {
        wrong.push(format!("{dropped} bytes of programs' objects the fake card could not read or write through them"));
    }
    if bars.hang.is_lost() {
        wrong.push(String::from("the fake card hung"));
    }
    if g.open_files() != 0 {
        wrong.push(format!("{} files still open", g.open_files()));
    }
    let now = cardcheck::holds(&g);
    if now != u.holds || g.vms_alive() != 0 {
        wrong.push(format!("not everything came back: {:?} after the start, {now:?} now, {} VMs alive", u.holds, g.vms_alive()));
    }
    Ok(wrong)
}

/// The node removed and the job half's thread ended, with no job held. The rest stays for the boot: the hooks
/// registered under the card's key reach its runtime, and the hang's thread keeps waiting.
fn end(u: &Up) -> ktest::TestResult {
    let half = u.out.half.get().ok_or("no job half")?;
    let state = half.describe().join("; ");
    kassert!(u.out.slot.stop()?.is_some(), "no node to remove");
    let held = half.stop();
    kassert!(held.is_empty(), "{} jobs held: {state}", held.len());
    Ok(())
}

#[inline(never)]
fn down() -> ktest::TestResult {
    let Some(u) = UP.lock().take() else { return Err(String::from("the fake card was not up in this boot")) };
    let state = u.out.half.get().map(|h| h.describe().join("; ")).unwrap_or_default();
    let wrong = left(&u)?;
    if wrong.is_empty() {
        end(&u)?;
    }
    klog::event!(Info, "gx", "rdna4.ms.down", jobs = state.as_str(), wrong = wrong.len());
    kassert!(wrong.is_empty(), "{}; jobs: {state}", wrong.join("; "));
    Ok(())
}
ktest::ktest!("gx.rdna4.ms.down", Run("gx/40-mesa-day-one"), down);

/// The join of wave 47 in the gate's own run: the boot's start with the Mesa rig's windows gives a VRAM object the
/// pages a program maps, the kernel's view of the object reaches what is written there, and the object given back
/// leaves the backend as the start left it. Without the rig's windows in the boot's runtime the object has no
/// aperture at all (the fake's BAR0 is no memory a program maps).
#[inline(never)]
fn boot_maps() -> ktest::TestResult {
    static SAID: Said = Said::new("ktest.rdna4.ms.boot");
    // renderD143: clear of the other boot tests' places (`ktests_rdna4boot`, `ktests_rdna4join47`).
    let u = boot_up(Key::new(0, 0xEC, 0, 0), 15, &SAID)?;
    let res = boot_maps_checks(&u);
    let ended = end(&u);
    res?;
    ended
}
ktest::ktest!("gx.rdna4.ms.boot_maps", Safe, boot_maps);

#[inline(never)]
fn boot_maps_checks(u: &Up) -> ktest::TestResult {
    let g = u.out.slot.gpu().ok_or("no backend")?;
    let mem = g.bo_memory(BoPlace::Vram, 1, 1, false, &PinOwner::new(50)).map_err(|e| format!("a VRAM object: errno {e}"))?;
    let Some(Aperture::Pages(p)) = mem.aperture() else { return Err(String::from("the boot's VRAM object has no pages a program maps")) };
    kassert!(p.write(0x40, &[0x5a, 0xa5, 0x3c, 0xc3]), "the program's store did not land");
    let mut back = [0u8; 4];
    kassert!(mem.read(0x40, &mut back) && back == [0x5a, 0xa5, 0x3c, 0xc3], "the kernel's view of the object: {back:x?}");
    drop((p, mem));
    let wrong = left(u)?;
    kassert!(wrong.is_empty(), "{}", wrong.join("; "));
    Ok(())
}
