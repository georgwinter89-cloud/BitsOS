//! Wave 47 (MS) on the host: what programs asked of the card's uAPI held against Linux's trace of kwin's session on
//! the RX 9070 XT (tests/data/drm-load.txt, made by host/gaming-pc/gx-trace-drm.py from
//! plan/hw/gaming-pc-gpu-2026-11-18/trace-load.txt.zst) and radeonsi's own calls on the fake card
//! (tests/data/drm-mesa.txt, the same tool over the drmtrace files of host/tests/gx/40-mesa-day-one.sh, which holds
//! the file to its run; tests/drm_trace.rs holds drm-load.txt to the generator). The trace holds no ioctl arguments, only Linux's view after its rewrite of each object, and
//! it is kwin's session, not radeonsi's programs: so both are compared by kind, never by order or count.
//!
//! - Every kind of GEM object kwin made, asked of the booted fake card's backend, lands where Linux put it with
//!   Linux's preferred and allowed domains and flags (amdgpu_gem.c:455 and :180, amdgpu_object.c:679-684).
//! - Every kind radeonsi asked for is one of kwin's after Linux's rewrite, or a declared row below with its reason;
//!   every GEM_VA flag set and every CS shape (engine, IB count) radeonsi used is kwin's or declared.

use crate::ktests_hw::{KMem, gem};
use crate::ktests_rdna4gd::{file, rig};
use drm::gpu::BoPlace;
use drm::uapi::*;
use std::collections::BTreeSet;
use std::string::String;
use std::vec::Vec;
use std::{format, vec};

const LOAD: &str = include_str!("../../tests/data/drm-load.txt");
const MESA: &str = include_str!("../../tests/data/drm-mesa.txt");
/// What Linux adds to every GEM_CREATE (amdgpu_gem.c:455, :180).
const LINUX_ADDS: u64 = (AMDGPU_GEM_CREATE_VRAM_CLEARED | AMDGPU_GEM_CREATE_VRAM_WIPE_ON_RELEASE) as u64;

/// Kinds radeonsi uses that kwin's session does not show, each with why that is no difference to Linux.
/// (`create DOMAINS FLAGS`, `map FLAGS`, `cs IP RING IBS` as drm-mesa.txt writes them.)
const NOT_IN_KWINS: &[(&str, &str)] = &[(
    "create 2 4",
    "a write-combined GTT object (CPU_GTT_USWC): radeonsi's upload buffers; kwin's GTT objects all carry EXPLICIT_SYNC \
     instead. Linux's rewrite is the one rule (allowed GTT, the flags with 0x208) and `radeonsis_objects_land_as_linuxs_rule_puts_them` \
     holds BitsOS to it",
)];

fn hex(s: &str) -> u64 {
    u64::from_str_radix(s, 16).unwrap_or_else(|_| panic!("not hex: {s}"))
}

/// One GEM object kind of the load trace: (TTM place, preferred, allowed, flags).
fn load_creates() -> Vec<(u64, u32, u32, u64)> {
    LOAD.lines()
        .filter_map(|l| l.strip_prefix("create "))
        .map(|l| {
            let w: Vec<&str> = l.split(' ').collect();
            (hex(w[0]), hex(w[1]) as u32, hex(w[2]) as u32, hex(w[3]))
        })
        .collect()
}

fn load_set(kind: &str, words: usize) -> BTreeSet<String> {
    LOAD.lines().filter_map(|l| l.strip_prefix(kind)).map(|l| l.split(' ').take(words).collect::<Vec<_>>().join(" ")).collect()
}

/// Linux's rewrite of a GEM_CREATE (domains, flags): (place, preferred, allowed, flags), the place the first of
/// the preferred domains in `amdgpu_bo_placement_from_domain`'s order with room (the fake card has room).
fn linux_rewrite(domains: u32, flags: u64) -> (u64, u32, u32, u64) {
    let (vram, gtt) = (AMDGPU_GEM_DOMAIN_VRAM, AMDGPU_GEM_DOMAIN_GTT);
    let allowed = if domains == vram && flags & AMDGPU_GEM_CREATE_DISCARDABLE as u64 == 0 { vram | gtt } else { domains };
    let place = if domains & vram != 0 { 2 } else if domains & gtt != 0 { 1 } else { 0 };
    (place, domains, allowed, flags | LINUX_ADDS)
}

/// Each line of radeonsi's file that is neither kwin's kind nor declared (empty: all as Linux).
fn differences(mesa: &str) -> Vec<String> {
    let creates: BTreeSet<(u64, u32, u32, u64)> = load_creates().into_iter().collect();
    let (maps, cs) = (load_set("map ", 1), load_set("cs ", 2));
    let declared: BTreeSet<&str> = NOT_IN_KWINS.iter().map(|(k, _)| *k).collect();
    let mut out = Vec::new();
    for l in mesa.lines().filter(|l| !l.starts_with('#')) {
        let w: Vec<&str> = l.split(' ').collect();
        let ours = match w.as_slice() {
            ["create", d, f, errno] => {
                if *errno != "0" {
                    out.push(format!("{l}: the card refused what Linux took"));
                    continue;
                }
                creates.contains(&linux_rewrite(hex(d) as u32, hex(f)))
            }
            ["map", f] => maps.contains(*f),
            ["cs", ip, _ring, ibs] => {
                let engine = match *ip {
                    "0" => "gfx",
                    "1" => "comp",
                    _ => "other",
                };
                cs.contains(&format!("{engine} {ibs}"))
            }
            _ => {
                out.push(format!("{l}: no line of gx-trace-drm.py"));
                continue;
            }
        };
        let key = w[..w.len() - usize::from(w[0] == "create")].join(" ");
        if !ours && !declared.contains(key.as_str()) {
            out.push(format!("{l}: not in kwin's session and not declared"));
        }
    }
    out
}

#[test]
fn every_kind_of_kwins_gem_objects_lands_as_linux_put_it() {
    let r = rig(0xE1).unwrap();
    let (dev, f) = file(&r).unwrap();
    let m = KMem::new();
    let kinds = load_creates();
    assert!(kinds.len() >= 5, "{kinds:?}");
    for (place, preferred, allowed, flags) in kinds {
        // The program asked for what Linux shows less what Linux adds; asking for both changes nothing.
        let h = gem(&f, &m, 16 * 4096, preferred, (flags & !LINUX_ADDS) as u32).unwrap();
        let bo = f.drm_file().bo(h).unwrap();
        let got = match bo.place() {
            Some(BoPlace::Vram) => 2,
            Some(BoPlace::Gtt) => 1,
            _ => 0,
        };
        // Linux's event comes before it drops CPU_ACCESS_REQUIRED, a hint only (amdgpu_object.c:741-744).
        let want_flags = flags & !(AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED as u64);
        assert_eq!((got, bo.preferred_domains(), bo.allowed_domains(), bo.flags()), (place, preferred, allowed, want_flags), "the kind {place:x} {preferred:x} {allowed:x} {flags:x}");
        assert_eq!(linux_rewrite(preferred, flags & !LINUX_ADDS), (place, preferred, allowed, flags), "the test's own rule for {flags:x}");
    }
    drop(f);
    drm::device::unregister(&dev);
}

#[test]
fn every_kind_radeonsi_used_is_kwins_or_declared() {
    let d = differences(MESA);
    assert!(d.is_empty(), "radeonsi's calls Linux's trace does not show:\n{}", d.join("\n"));
    assert!(MESA.lines().any(|l| l.starts_with("create ")) && MESA.lines().any(|l| l.starts_with("cs ")), "drm-mesa.txt has no objects or no CS");
    for (k, why) in NOT_IN_KWINS {
        assert!(MESA.lines().any(|l| l.starts_with(k)) && !why.is_empty(), "the declared row {k} is in no line of drm-mesa.txt");
    }
}

/// Each of radeonsi's GEM_CREATE requests, asked of the booted fake card's backend, lands as Linux's rewrite puts it
/// (the declared kinds too).
#[test]
fn radeonsis_objects_land_as_linuxs_rule_puts_them() {
    let r = rig(0xE2).unwrap();
    let (dev, f) = file(&r).unwrap();
    let m = KMem::new();
    let mut n = 0;
    for l in MESA.lines().filter_map(|l| l.strip_prefix("create ")) {
        let w: Vec<&str> = l.split(' ').collect();
        let (domains, flags) = (hex(w[0]) as u32, hex(w[1]));
        let h = gem(&f, &m, 16 * 4096, domains, flags as u32).unwrap();
        let bo = f.drm_file().bo(h).unwrap();
        let place = match bo.place() {
            Some(BoPlace::Vram) => 2,
            Some(BoPlace::Gtt) => 1,
            _ => 0,
        };
        let (want_place, preferred, allowed, want_flags) = linux_rewrite(domains, flags);
        let ours = (place, bo.preferred_domains(), bo.allowed_domains(), bo.flags());
        assert_eq!(ours, (want_place, preferred, allowed, want_flags & !(AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED as u64)), "create {l}");
        n += 1;
    }
    assert!(n >= 5, "{n} kinds");
    drop(f);
    drm::device::unregister(&dev);
}

#[test]
fn a_kind_neither_linux_nor_declared_is_found() {
    let seeded = ["create 4 40000 0", "map 2", "cs 1 0 5", "create 2 288 22"];
    for s in seeded {
        let d = differences(&format!("# seeded\n{s}\n"));
        assert!(d.len() == 1 && d[0].starts_with(s), "{s}: {d:?}");
    }
    assert!(differences(&vec!["create 2 80 0", "map e", "cs 0 0 1", "cs 1 0 2"].join("\n")).is_empty(), "kwin's own kinds");
    assert!(differences("bad line").first().is_some_and(|l| l.contains("no line")), "a damaged line");
}

/// A window over heap bytes, as a VRAM object's own pages are in the scenario's rig.
struct HeapWindow(ksync::SpinLock<Vec<u8>>);

impl crate::hw::heap::Window for HeapWindow {
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        let g = self.0.lock();
        let (o, n) = (off as usize, out.len());
        g.get(o..o + n).map(|s| out.copy_from_slice(s)).is_some()
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        let mut g = self.0.lock();
        let (o, n) = (off as usize, data.len());
        g.get_mut(o..o + n).map(|s| s.copy_from_slice(data)).is_some()
    }
}

/// The model's VRAM over a program's object (`fakeprogpages::ProgPages`): what the model held there moves into the
/// object, the model's stores and loads reach it, a second object over part of the range replaces the first, and
/// once the object went the model's own (empty) pages answer again.
#[test]
fn the_models_vram_is_a_programs_object_while_it_lives() {
    use crate::gpucore::psp::Hw;
    use crate::hw::heap::Window;
    use std::sync::Arc;
    let mut m = crate::rdna4::fakefiles::model();
    let at = 0x4000_0000u64;
    assert!(m.mem_write(at + 0x10, b"before"));
    let w: Arc<dyn Window> = Arc::new(HeapWindow(ksync::SpinLock::new(vec![0u8; 2 * 4096])));
    assert!(m.adopt_prog(at, 2 * 4096, &w));
    let mut b = [0u8; 6];
    assert!(w.read(0x10, &mut b) && &b == b"before", "the model's bytes moved into the object");
    assert!(m.mem_write(at + 4096, b"by the card") && w.read(4096, &mut [0u8; 11]));
    let mut c = [0u8; 11];
    assert!(w.read(4096, &mut c) && &c == b"by the card");
    assert!(w.write(0x20, b"by the CPU"));
    let mut d = [0u8; 10];
    assert!(m.mem_read(at + 0x20, &mut d) && &d == b"by the CPU", "the model reads the program's store");
    let w2: Arc<dyn Window> = Arc::new(HeapWindow(ksync::SpinLock::new(vec![0u8; 4096])));
    assert!(m.adopt_prog(at + 4096, 4096, &w2));
    assert!(m.mem_read(at + 4096, &mut c) && c == [0; 11], "the newer object's page");
    drop((w, w2));
    assert!(m.mem_read(at + 0x20, &mut d) && d == [0; 10], "the object went: its bytes went with it");
}

/// A program's GTT object as the model's system memory (`fakeprogpages::SysPages`): the fake engines' reads and
/// writes reach the object's own pages, and an object over the model's own system pages is refused.
#[test]
fn the_models_system_pages_are_a_programs_gtt_object() {
    use drm::dma_buf::Exporter;
    use std::sync::Arc;
    let pool = Arc::new(crate::hw::bo::GttPool { used: core::sync::atomic::AtomicU64::new(0), total: 1 << 30 });
    let owner = mm::dma_pages::PinOwner::new(50);
    let bo: Arc<dyn Exporter> = crate::hw::bo::SysBo::new(&pool, BoPlace::Gtt, 2, false, &owner).unwrap();
    let mut m = crate::rdna4::fakefiles::model();
    assert!(m.adopt_sys(&bo));
    let phys = bo.page_phys(1).unwrap();
    assert!(bo.write(4096 + 8, b"an IB"));
    let mut b = [0u8; 5];
    m.nb.sys_peek(phys + 8, &mut b);
    assert_eq!(&b, b"an IB", "the engine reads what the program wrote");
    m.nb.sys_poke(phys + 64, b"a fence");
    let mut f = [0u8; 7];
    assert!(bo.read(4096 + 64, &mut f) && &f == b"a fence", "the program reads what the engine wrote");
    assert_eq!(m.nb.prog_refused.load(core::sync::atomic::Ordering::Relaxed), 0);
    m.nb.sys_given.push(phys..phys + 4096);
    assert!(!m.adopt_sys(&bo), "an object over the model's own pages");
}

/// The model's VRAM over an object that refuses (a window smaller than the route): a refused read gives zeros, every
/// refused byte counts in `prog_refused`, and an object that cannot take the model's bytes is not adopted at all.
#[test]
fn a_refusing_object_reads_zeros_and_counts_and_is_never_half_adopted() {
    use crate::gpucore::psp::Hw;
    use crate::hw::heap::Window;
    use core::sync::atomic::Ordering;
    use std::sync::Arc;
    let mut m = crate::rdna4::fakefiles::model();
    let at = 0x4000_0000u64;
    let small: Arc<dyn Window> = Arc::new(HeapWindow(ksync::SpinLock::new(vec![0u8; 4096])));
    assert!(m.adopt_prog(at, 2 * 4096, &small));
    let mut b = [0xAAu8; 16];
    assert!(m.mem_read(at + 4096, &mut b) && b == [0; 16], "a refused read reads zeros");
    assert_eq!(m.nb.prog_refused.load(Ordering::Relaxed), 16);
    assert!(m.mem_write(at + 4096 + 32, b"lost"));
    assert_eq!(m.nb.prog_refused.load(Ordering::Relaxed), 20);
    // The model holds a page the object has no room for: refused, and the model's bytes stay where they were.
    let mut m = crate::rdna4::fakefiles::model();
    assert!(m.mem_write(at + 0x10, b"first") && m.mem_write(at + 4096 + 0x10, b"second"));
    assert!(!m.adopt_prog(at, 2 * 4096, &small));
    let mut c = [0u8; 6];
    assert!(m.mem_read(at + 4096 + 0x10, &mut c) && &c == b"second", "the model's page stayed");
    assert!(small.write(0x10, b"other") && m.mem_read(at + 0x10, &mut c[..5]) && &c[..5] == b"first", "no route was set");
    assert_eq!(m.nb.prog_refused.load(Ordering::Relaxed), 0);
}

/// Where a program's IB stopped the fake command processor: the halt names the IB, its VMID and the dword.
#[test]
fn a_halt_in_a_programs_ib_names_the_ib_and_the_dword() {
    use super::rdna4cp::n_of;
    use super::rdna4cpeng::{kq, submit};
    use super::rdna4jobs::{plan, ready};
    use super::rdna4sdma::sr;
    use crate::gpucore::psp::Hw;
    use crate::rdna4::jobrungs::{PASID, VMID};
    use amdgpu_fmt::jobframe::{self, Ib, Job, RingNow};
    use amdgpu_fmt::{gfx12, pm4};
    let (rig, mut s, mut m) = ready();
    let p = plan(&rig, &mut s, &mut m);
    let ce = pm4::packet3(gfx12::CE_OPCODES[0], 0);
    let ib = [pm4::packet3(pm4::op::NOP, 0), 0, ce, 0];
    let bytes: Vec<u8> = ib.iter().flat_map(|w| w.to_le_bytes()).collect();
    assert!(m.mem_write(p.vram.start, &bytes));
    let (n, hdp) = (n_of(&rig), sr(&rig).hdp_flush_dwords().unwrap());
    let q = kq(&s, 0);
    let f = crate::rdna4::jobfuncs::cp(&n, hdp, &q.kq).unwrap();
    let up = s.mes.up.as_ref().unwrap();
    let ibs = [Ib { addr: p.va, len_dw: ib.len() as u32 }];
    let job = Job { vmid: VMID, vm: true, ibs: &ibs, ctx: 9, explicit_sync: false, flush: Some(p.pd), pasid: Some(PASID), cleaner: false, mem_sync: false, secure: false, user_fence: None };
    let now = RingNow { wptr: s.rings.wptr[0], sync_seq: s.rings.seq[0], current_ctx: 0, fence_addr: up.place.slot_mc(q.slots.fence), cond_exe_addr: up.place.slot_mc(q.slots.cond_exe) };
    let fr = jobframe::schedule(&f, &now, &job).unwrap();
    assert!(submit(&s, &mut m, 0, now.wptr, &fr.words).0);
    let want = format!(" in the IB at {:#x} of VMID {VMID}, dword 0x2 of 0x4 (depth 1): Unsupported", p.va);
    assert!(m.refused.iter().any(|r| r.contains(&want)), "{want}\n{:?}", m.refused);
    assert!(m.cp.queues.iter().any(|q| q.halted.as_ref().is_some_and(|h| h.contains(&want))), "{:?}", m.refused);
}

/// A rig's raw windows as the scenario's (`ktests_rdna4ms::ProgramMaps`), with pages a host can hold: each VRAM
/// object's VRAM lives in heap bytes the model reaches, and what a program would map is a marked aperture. It counts
/// how often the heap asked it, and records the heaps' used bytes when such pages went.
struct HostMaps {
    io: crate::rdna4::ownerio::OwnerIo,
    bars: &'static crate::rdna4::jobfake::FakeBars,
}

/// A VRAM object's pages on the host: the bytes the model reaches, and a made-up aperture beside them.
struct HostPages {
    _mem: std::sync::Arc<dyn crate::hw::heap::Window>,
    aperture: (u64, u64),
}

/// Where the marked apertures start (no address of the fake card's).
const MARK: u64 = 0x7e00_0000_0000;

static HEAPS: ksync::SpinLock<Option<std::sync::Weak<crate::hw::heap::Heaps>>> = ksync::SpinLock::named("gx.test.ms.heaps", None);
static GONE_AT: ksync::SpinLock<Vec<u64>> = ksync::SpinLock::named("gx.test.ms.gone", Vec::new());
static ASKED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

impl crate::hw::heap::CarveIo for HostMaps {
    fn map(&self, range: core::ops::Range<u64>, kind: crate::hw::heap::MemKind) -> Option<std::sync::Arc<dyn crate::hw::heap::Window>> {
        crate::hw::heap::CarveIo::map(&self.io, range, kind)
    }
    fn barrier(&self) {
        crate::hw::heap::CarveIo::barrier(&self.io)
    }
    fn mappable(&self) -> bool {
        false
    }
    fn object_pages(&self, range: core::ops::Range<u64>) -> Option<std::sync::Arc<dyn crate::hw::heap::ObjectPages>> {
        use std::sync::Arc;
        ASKED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let len = range.end - range.start;
        let mem: Arc<dyn crate::hw::heap::Window> = Arc::new(HeapWindow(ksync::SpinLock::new(vec![0u8; len as usize])));
        let adopted = self.bars.lend(|m| m.adopt_prog(range.start, len, &mem)).ok()?;
        adopted.then(|| Arc::new(HostPages { _mem: mem, aperture: (MARK + range.start, len) }) as _)
    }
}

impl crate::hw::heap::ObjectPages for HostPages {
    fn aperture(&self) -> mm::device::Aperture {
        mm::device::Aperture::Mmio { phys: self.aperture.0, len: self.aperture.1, cache: hal::paging::CacheType::WriteCombining }
    }
}

impl Drop for HostPages {
    fn drop(&mut self) {
        let heaps = HEAPS.lock().clone().and_then(|w| w.upgrade());
        if let Some(h) = heaps {
            let used = h.bytes().user_used;
            GONE_AT.lock().push(used);
        }
    }
}

/// A VRAM object on a rig whose raw windows give objects pages of their own, under the card's checked windows: the
/// object's aperture is those pages' (`VramBo::aperture`), the kernel's view of the object reaches the bytes they
/// hold, the pages go before the object's range goes back to the heap, and the checked windows never ask the rig
/// for pages outside VRAM or over more than one object.
#[test]
fn a_vram_objects_own_pages_are_what_a_program_maps_and_go_before_its_range() {
    use crate::ktests_rdna4gd::rig_over;
    use core::sync::atomic::Ordering;
    use mm::device::Aperture;
    use std::sync::Arc;
    let r = rig_over(0xE3, |io, bars| Arc::new(HostMaps { io, bars })).unwrap();
    let heaps = r.gpu.io().rt.mem.heaps.clone();
    *HEAPS.lock() = Some(Arc::downgrade(&heaps));
    let (dev, f) = file(&r).unwrap();
    let m = KMem::new();
    let asked = ASKED.load(Ordering::Relaxed);
    let h = gem(&f, &m, 4 * 4096, AMDGPU_GEM_DOMAIN_VRAM, AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED).unwrap();
    assert_eq!(ASKED.load(Ordering::Relaxed), asked + 1);
    let bo = f.drm_file().bo(h).unwrap();
    let Some(Aperture::Mmio { phys, len, .. }) = bo.memory().aperture() else { panic!("the object's aperture is not its pages'") };
    assert!(phys >= MARK && len == 4 * 4096, "{phys:#x} {len:#x}");
    // The wipe and the kernel's view went to the object's pages: what the model reads there is what the object holds.
    assert!(bo.write(0x10, b"kernel"));
    let mut b = [0u8; 6];
    let at = phys - MARK;
    assert!(r.bars.lend(|m| crate::gpucore::psp::Hw::mem_read(m, at + 0x10, &mut b)).unwrap() && &b == b"kernel");
    let alive = heaps.bytes().user_used;
    GONE_AT.lock().clear();
    drop(bo);
    drop(f);
    let gone = GONE_AT.lock().clone();
    assert_eq!(gone, [alive], "the pages went while the object's range was still the heap's user's");
    assert!(heaps.bytes().user_used < alive, "the range went back after");
    // The checked windows: past VRAM, and over an object and the page behind it.
    let (end, obj) = {
        let h = r.gpu.io().rt.mem.heap.lock();
        (h.vram_bytes(), h.objects().ranges().next().unwrap())
    };
    let asked = ASKED.load(Ordering::Relaxed);
    assert!(heaps.io.object_pages(end..end + 4096).is_none() && heaps.io.object_pages(obj.start..obj.end + 4096).is_none());
    assert_eq!(ASKED.load(Ordering::Relaxed), asked, "a refused range reached the rig");
    *HEAPS.lock() = None;
    drm::device::unregister(&dev);
}
