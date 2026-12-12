//! Wave 46, IN: the joins of DF's flip with GD's node and gopfb's seam, and the chain with DU's stage, in the kernel
//! and on the host (`tests/rdna4w46.rs`). What the tests check cannot be seen on the screen:
//!
//! - `scanout`: scanout B of the booted chain's heap, as DF's pair names it for FBIO_BITSOS_SCANOUT (the window's
//!   physical address and stride, `dcnscan::VramFb`), exported as gopfb exports it (one window of whole pages,
//!   `page_range`) and imported into a program's file on GD's node, maps as VRAM at scanout B's own offset;
//!   so does the firmware's picture (A0); a range one page past scanout B and one in the GART table are refused;
//! - `flip`: the console's frame (`begin`, `commit`, `wait`) and bitscomp's (`direct_begin`, `direct_flip`) through
//!   DF's pair as gopfb's `ScanoutFlip` (`scanflip::Flips`, the trait object the console and FBIO_BITSOS_SCANOUT
//!   reach) land on the fake display, the vblank's sequence moves with the frames (read from the OTG's counter:
//!   the flip takes no interrupt), and the lock is never left set;
//! - `chain`: RT's start (`cardboot::run` over `messung::RUN`) runs the chain of 20 with DU's `dmub` between `pmfw`
//!   and `gcboot` and the two rungs, each stage equal to Linux's trace, the DMUB's memory in the VRAM record, and
//!   no register of DF's flip lists is one of the DMUB's.

use crate::ktests_hw::{BASE, KERNEL, KMem, gem, va};
use crate::ktests_rdna4gd::{M, P, Rig, file, rig};
use crate::rdna4::jobfake::FakeBars;
use crate::rdna4::cardvm::CardGpuVm;
use crate::rdna4::dcnflipmap::FlipMap;
use crate::rdna4::dcnscan::VramFb;
use crate::rdna4::dmubregs::DmubRegs;
use crate::rdna4::fakeflip::{EngineClock, FlipEngine};
use crate::rdna4::fakeflippair::{self as fp, Pair};
use crate::rdna4::fakemodel::MC_BASE;
use crate::rdna4::stages::Stage;
use crate::rdna4::vramheap::SCANOUT_B;
use crate::rdna4::vramio::Vram;
use crate::scanflip::Flips;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use drm::device;
use drm::dma_buf::{DmaBuf, Exporter};
use drm::gpu::GpuVm;
use drm::node::OpenDrm;
use drm::uapi::*;
use gopfb::FbTarget;
use gopfb::fbdev::flip::{DirectBuffer, ScanoutFlip};
use ksync::Once;
use ktest::kassert;
use mm::device::Aperture;

const RWX: u32 = AMDGPU_VM_PAGE_READABLE | AMDGPU_VM_PAGE_WRITEABLE | AMDGPU_VM_PAGE_EXECUTABLE;
const V: u64 = 1 << 34;

/// The owner's one mapping of BAR0 as DF's A1 window reads it: VRAM by offset, BAR0's bus address as its base.
struct AtBar0 {
    bars: &'static FakeBars,
    phys: u64,
}

impl Vram for AtBar0 {
    fn len(&self) -> u64 {
        Vram::len(self.bars)
    }
    fn phys(&self) -> u64 {
        self.phys
    }
    fn read64(&self, off: u64) -> Option<u64> {
        self.bars.read64(off)
    }
    fn write64(&self, off: u64, v: u64) -> bool {
        self.bars.write64(off, v)
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        Vram::read(self.bars, off, out)
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        Vram::write(self.bars, off, data)
    }
    fn fill(&self, off: u64, len: u64, value: u64) -> bool {
        self.bars.fill(off, len, value)
    }
    fn drain(&self) {}
}

/// gopfb's export of an engine window (`fbdev::scanout`'s `ScanoutWindow`), its pages where gopfb's are; the fake
/// BAR0 is no device memory the kernel's mapper knows, so no CPU aperture (the GPU's import reads the pages alone).
struct Window {
    phys: u64,
    len: u64,
}

impl Exporter for Window {
    fn name(&self) -> &'static str {
        "bitsos-scanout"
    }
    fn size(&self) -> u64 {
        self.len
    }
    fn aperture(&self) -> Option<Aperture> {
        None
    }
    fn page_phys(&self, page: u64) -> Option<u64> {
        (page < self.len / P).then(|| self.phys + page * P)
    }
    fn read(&self, _off: u64, _out: &mut [u8]) -> bool {
        false
    }
    fn write(&self, _off: u64, _data: &[u8]) -> bool {
        false
    }
}

/// The window gopfb hands a program for `b`, imported into `f` and mapped at `at`: Err(errno) when the VM refuses.
fn import(f: &OpenDrm, m: &KMem, fds: &Arc<vfs::fd::FdTable>, b: DirectBuffer, at: u64) -> Result<Result<(), String>, String> {
    let (base, len, offset) = gopfb::fbdev::scanout::page_range(b).ok_or("no page range")?;
    kassert!(offset == 0, "the window's first byte is not a page's: {offset:#x}");
    let buf = DmaBuf::export(Arc::new(Window { phys: base, len }), None).map_err(|e| format!("export: errno {e}"))?;
    let fd = buf.install(Some(fds), true).map_err(|e| format!("install: errno {e}"))?;
    m.put(&drm_prime_handle { handle: 0, flags: 0, fd });
    f.ioctl_with(DRM_IOCTL_PRIME_FD_TO_HANDLE, BASE, m, KERNEL, Some(fds.clone())).map_err(|e| format!("PRIME: errno {e}"))?;
    let h = m.take::<drm_prime_handle>().ok_or("decode")?.handle;
    Ok(va(f, m, h, AMDGPU_VA_OP_MAP, RWX, at, 0, len))
}

/// Where `at` walks to in the file's VM: (VRAM offset or bus address, system).
fn walk(f: &OpenDrm, at: u64) -> Result<(u64, bool), String> {
    let v: Arc<dyn GpuVm> = f.drm_file().vm.backend_vm().ok_or("no VM")?;
    let vm = v.as_any().and_then(|a| a.downcast_ref::<CardGpuVm>()).ok_or("not the card's VM")?;
    let t = vm.walk(at).ok_or("the VM is gone")?.0.map_err(|e| format!("{at:#x}: {e:?}"))?;
    Ok((t.addr, t.system))
}

/// Nothing at `at`: the walk ends at an invalid entry.
fn hole(f: &OpenDrm, at: u64) -> bool {
    walk(f, at).is_err_and(|e| e.contains("Invalid"))
}

#[inline(never)]
pub(crate) fn scanout() -> ktest::TestResult {
    let r = rig(0xD3)?;
    let (dev, f) = file(&r)?;
    let fds = Arc::new(vfs::fd::FdTable::new());
    let res = scanout_checks(&r, &f, &fds);
    fds.close_all();
    drop(f);
    device::unregister(&dev);
    res?;
    let h = r.gpu.io().rt.mem.heaps.bytes();
    kassert!(h.user_used == 0 && r.gpu.vms_alive() == 0, "left: {h:?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.scanout", Safe, scanout);

fn scanout_checks(r: &Rig, f: &OpenDrm, fds: &Arc<vfs::fd::FdTable>) -> ktest::TestResult {
    let m = KMem::new();
    let bar0 = r.c.fake.facts.bar0.ok_or("no BAR0")?;
    let rt = &r.gpu.io().rt;
    let b = rt.mem.heap.lock().named(SCANOUT_B).map(|(_, o)| o.range.clone()).ok_or("the heap holds no scanout B")?;
    // DF's A1 as `cardflip` builds it (a slice of the owner's BAR0 mapping), named as `Scanout::direct_buffer` names it.
    let a1 = VramFb { vram: Arc::new(AtBar0 { bars: r.bars, phys: bar0.phys }), start: b.start, len: b.end - b.start };
    let (_, phys) = a1.window().ok_or("A1 has no window")?;
    let d1 = DirectBuffer { phys, len: a1.len() as u64, stride: fp::STRIDE * 4 };
    kassert!(d1.phys == bar0.phys + b.start && d1.len == b.end - b.start, "A1 {d1:x?}, scanout B {b:x?}");
    import(f, &m, fds, d1, V)??;
    kassert!(walk(f, V)? == (b.start, false) && walk(f, V + (d1.len - P))? == (b.end - P, false), "scanout B in the program's VM");
    // A0: the firmware's picture at the GOP's offset 0.
    let d0 = DirectBuffer { phys: bar0.phys, len: crate::rdna4::fakefiles::PICTURE, stride: fp::STRIDE * 4 };
    import(f, &m, fds, d0, V + 64 * M)??;
    kassert!(walk(f, V + 64 * M + 5 * P)? == (5 * P, false), "the picture in the program's VM");
    // One page past scanout B, and the GART table: the card's own, refused by the VM (`cardvm::vram_owned`). GEM_VA
    // answers as Linux's does (`amdgpu_gem_va_update_vm`'s error is logged, not returned): the program's VM reaches
    // nothing of either.
    let past = DirectBuffer { phys: bar0.phys + b.start + P, len: b.end - b.start, stride: d1.stride };
    import(f, &m, fds, past, V + 128 * M)??;
    kassert!(hole(f, V + 128 * M) && hole(f, V + 128 * M + (past.len - P)), "a window past scanout B {b:x?} maps");
    let gart = rt.mem.heap.lock().taken.iter().find(|(w, _)| *w == "GART table").map(|x| x.1.clone()).ok_or("no GART table")?;
    let table = DirectBuffer { phys: bar0.phys + gart.start, len: P, stride: d1.stride };
    import(f, &m, fds, table, V + 192 * M)??;
    kassert!(hole(f, V + 192 * M), "the GART table maps");
    // A program's own object beside it, still as VRAM.
    let h = gem(f, &m, 4 * P, AMDGPU_GEM_DOMAIN_VRAM, 0)?;
    va(f, &m, h, AMDGPU_VA_OP_MAP, RWX, V + 256 * M, 0, 4 * P)?;
    kassert!(!walk(f, V + 256 * M)?.1, "a VRAM object");
    Ok(())
}

/// DF's pair on the fake display, kept for the boot as `cardflip` keeps the card's.
type FakePair = crate::rdna4::dcnscan::CardScanout<Arc<FlipEngine>, EngineClock>;
static PAIR: Once<Result<Pair, String>> = Once::new();

fn pair() -> Option<&'static FakePair> {
    PAIR.get().and_then(|r| r.as_ref().ok()).map(|p| &p.s)
}

/// gopfb's view of it, as `cardflip::PROVIDER` is of the card's.
static FLIPS: Flips<crate::rdna4::dcnflipbus::Listed<Arc<FlipEngine>>, EngineClock, crate::rdna4::dcnflip::Dcn401> = Flips::new(pair);

#[inline(never)]
pub(crate) fn flip() -> ktest::TestResult {
    let p = PAIR.get_or_init(|| fp::pair(|_, _| {})).as_ref().map_err(String::clone)?;
    let s: &dyn ScanoutFlip = &FLIPS;
    kassert!(s.ready() && s.active() && s.shown() == Some(0) && p.shows(MC_BASE), "at the start: {:x?}", p.shown());
    let before = s.vblank().ok_or("no vblank")?;
    // The console's frame: the hidden buffer drawn, committed, waited for.
    let src = alloc::vec![0x00ff_0000u32; (fp::W * fp::H) as usize];
    let d = s.begin(&src, fp::W).map_err(|e| format!("begin: {e:?}"))?;
    d.present(&src, fp::W, (0, 0, fp::W, fp::H)).map_err(|e| format!("present: {e:?}"))?;
    let seq = s.commit().map_err(|e| format!("commit: {e:?}"))?;
    s.wait(seq).map_err(|e| format!("wait: {e:?}"))?;
    kassert!(s.shown() == Some(1) && p.shows(p.a1), "after the console's frame: {:x?}", p.shown());
    let after = s.vblank().ok_or("no vblank")?;
    kassert!(after.last.sequence > before.last.sequence && after.period_ns == before.period_ns && after.period_ns > 0, "the vblank: {before:?} -> {after:?}");
    // bitscomp's: the windows FBIO_BITSOS_SCANOUT hands out, the hidden one drawn and flipped.
    let w = [s.direct_buffer(0).ok_or("no window 0")?, s.direct_buffer(1).ok_or("no window 1")?];
    kassert!(w[1].phys == crate::ktests_rdna4heap::BAR0.phys + fp::scanout_b()?.start && w[0].stride == fp::STRIDE * 4 && w[1].stride == w[0].stride, "{w:x?}");
    let fr = s.direct_begin().map_err(|e| format!("direct_begin: {e:?}"))?;
    kassert!(fr.window == 0, "the hidden window: {}", fr.window);
    let seq = s.direct_flip(fr.window).map_err(|e| format!("direct_flip: {e:?}"))?;
    s.wait(seq).map_err(|e| format!("wait: {e:?}"))?;
    kassert!(s.shown() == Some(0) && p.shows(MC_BASE), "after bitscomp's frame: {:x?}", p.shown());
    kassert!(p.s.regs().refused() == 0 && p.e.refused().is_empty() && !p.e.locked(), "refused {} / {:x?}, lock held {}", p.s.regs().refused(), p.e.refused(), p.e.locked());
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.flip", Safe, flip);

#[inline(never)]
pub(crate) fn chain() -> ktest::TestResult {
    let fake = crate::rdna4::messfake::Fake::new(crate::ktests_devs::card_facts(crate::devs::Key::new(0, 4, 0, 0)), crate::rdna4::fakefiles::model()).ok_or("the measured card did not attach")?;
    let mut c = alloc::boxed::Box::new(crate::rdna4::cardbootfake::FakeChip::new(alloc::boxed::Box::new(fake)));
    c.key = crate::devs::Key::new(0, 0xD4, 0, 0);
    let r = crate::rdna4::cardboot::run(&mut *c, crate::hw::boot::BOUND_NS);
    kassert!(r.outcome == crate::rdna4::cardboot::Outcome::Up(crate::rdna4::cardbootfake::KEPT), "the start stopped: {:?}\n{}", r.outcome, r.lines.join("\n"));
    let chain = Stage::CHAIN;
    let at = |st: Stage| chain.iter().position(|x| *x == st);
    kassert!(chain.len() == 20 && at(Stage::Dmub) == at(Stage::Pmfw).map(|i| i + 1) && at(Stage::GcBoot) == at(Stage::Dmub).map(|i| i + 1), "the chain: {chain:?}");
    kassert!(r.ran == crate::rdna4::messung::RUN && r.ran.len() == 23, "ran {:?}", r.ran);
    for st in crate::rdna4::messung::RUN {
        kassert!(r.lines.iter().any(|l| *l == format!("{}: PASS, equal to Linux", st.name())), "{} is not equal to Linux:\n{}", st.name(), r.lines.join("\n"));
    }
    let bump = c.fake.s.bump.as_ref().ok_or("no VRAM record")?;
    let kept = bump.taken.iter().find(|(w, _)| *w == crate::rdna4::dmubstage::BO).map(|x| x.1.clone());
    let d = &c.fake.s.dmub;
    kassert!(kept.is_some() && kept == d.bo && d.passed && d.tried && d.ready.is_some_and(|x| x.0 == 0x83), "the DMUB's memory {kept:x?} against the stage's {:x?}, ready {:?}", d.bo, d.ready);
    // No register DF's flip writes or reads is one of the DMUB's (its lock, the one Linux took, stays unused).
    let disc = &c.fake.att.discovery;
    let map = FlipMap::new(&crate::rdna4::dcnmap::DcnMap::from_disc(disc).ok_or("no display")?).ok_or("the flip's registers")?;
    let dmub = DmubRegs::from(disc).ok_or("the DMUB's registers")?.bytes();
    let lists = map.lists(0, [true; 4]);
    let shared: Vec<u32> = lists.writes.iter().chain(&lists.reads).copied().filter(|b| dmub.contains(b)).collect();
    kassert!(dmub.len() >= 44 && shared.is_empty(), "the flip's lists meet the DMUB's registers at {shared:x?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.w46.chain", Safe, chain);
