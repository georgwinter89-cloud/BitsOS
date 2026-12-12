//! Wave 45 (MM) in the kernel and on the host: the RX 9070 XT's VRAM heap (`rdna4::vramheap`) with the chain's
//! reservations, the 780M's slab heaps over it through BAR0 (`rdna4::cardcarve`), GEM objects with radeonsi's
//! day-one flags (`rdna4::cardbo`) and INFO's numbers (`rdna4::cardmem`), on a 16 GiB fake BAR0 that keeps only
//! written pages (`rdna4::fakebar`). Nothing touches a device: all Safe.

use crate::attach::Gop;
use crate::hw::heap::{CarveIo, MemKind};
use crate::rdna4::attach::BarFact;
use crate::rdna4::cardbo::{self, Want};
use crate::rdna4::cardcarve::{self, CardCarve, MapStop};
use crate::rdna4::cardmem::{CardInputs, CardMem, TABLE_RESERVE, VM_RESERVED_VRAM, dcc_alignment};
use crate::rdna4::fakebar::{CountingHdp, FakeBar};
use crate::rdna4::fakefiles::PICTURE;
use crate::rdna4::fakemodel::STAGE_STACK;
use crate::rdna4::vram::{self, Bump, Kept, Layout, RangeStop};
use crate::rdna4::vramheap::{SCANOUT_B, Use, VramHeap};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use core::sync::atomic::Ordering;
use drm::dma_buf::Exporter;
use drm::gem::AMDGPU_GEM_CREATE_GFX12_DCC;
use drm::gpu::BoPlace;
use drm::uapi::*;
use ktest::kassert;
use mm::device::Aperture;
use mm::dma_pages::PinOwner;

pub(crate) const P: u64 = 4096;
pub(crate) const M: u64 = 1 << 20;
/// The card's memory and its windows, as the measurement read them (16304 MiB, BAR0 16 GiB at 0xA0_0000_0000).
pub(crate) const VRAM: u64 = 16304 << 20;
pub(crate) const MC: u64 = 0x80_0000_0000;
pub(crate) const BAR0: BarFact = BarFact { phys: 0xA0_0000_0000, bytes: 16 << 30, is64: true, prefetch: true };
/// The firmware's two regions as the secure OS named them on the card (19.11.): 50 MiB at the top, 4 MiB at
/// 0x3dac00000 (Linux's init.txt 766-770).
pub(crate) const FW: [Range<u64>; 2] = [VRAM - 50 * M..VRAM, 0x3_dac0_0000..0x3_dac0_0000 + 4 * M];
pub(crate) const GTT: u64 = 64 * M;

pub(crate) fn layout() -> Result<Layout, String> {
    vram::place(VRAM, MC, BAR0, Some(Gop { phys: BAR0.phys, bytes: PICTURE })).map_err(|e| format!("{e:?}"))
}

/// The heap as `gmc` leaves it (the scanout's second buffer, the GART table, the default page), and with the
/// firmware's regions once the ring stage named them.
pub(crate) fn after_gmc(l: &Layout, fw: bool) -> Result<VramHeap, String> {
    let mut h = Bump::new(l);
    h.scanout_b(l).ok_or("no scanout B")?;
    h.take("GART table", M, P).map_err(|e| format!("{e:?}"))?;
    h.take("default page", P, P).map_err(|e| format!("{e:?}"))?;
    if fw {
        h.keep_firmware(&FW).map_err(|e| format!("{e:?}"))?;
    }
    Ok(h)
}

/// All of VRAM once a firmware region ends at its top (Linux then frees the VBIOS's region), else half.
fn ceiling(h: &VramHeap) -> u64 {
    if h.kept().iter().any(|(k, r)| *k == Kept::Firmware && r.end == VRAM) { h.vram_bytes() } else { h.vram_bytes() / 2 }
}

/// No two of kept, taken and objects meet, everything lies in VRAM and below the ceiling (but the firmware's own
/// regions), what the window gave stays in it, and the free count is what nobody holds below the ceiling.
pub(crate) fn whole(h: &VramHeap, what: &str) -> ktest::TestResult {
    let mut all: Vec<(Range<u64>, &str)> = h.kept().iter().map(|(k, r)| (r.clone(), if *k == Kept::Firmware { "firmware" } else { "kept" })).collect();
    all.extend(h.taken.iter().map(|(w, r)| (r.clone(), *w)));
    all.extend(h.objects().iter().map(|(_, o)| (o.range.clone(), o.what)));
    all.sort_by_key(|(r, _)| r.start);
    for w in all.windows(2) {
        kassert!(w[0].0.end <= w[1].0.start, "{what}: {:x?} ({}) meets {:x?} ({})", w[0].0, w[0].1, w[1].0, w[1].1);
    }
    let c = ceiling(h);
    for (r, n) in &all {
        kassert!(r.start < r.end && r.end <= VRAM && (*n == "firmware" || r.end <= c), "{what}: {r:x?} ({n}) outside 0..{c:#x}");
        kassert!(r.start % P == 0 && r.end % P == 0, "{what}: {r:x?} ({n}) not whole pages");
    }
    let window = h.kept().iter().find(|(k, _)| *k == Kept::PspWindow).map(|x| x.1.clone()).ok_or("no window")?;
    kassert!(h.given.iter().all(|g| g.start >= window.start && g.end <= window.end), "{what}: given outside the window");
    let busy: u64 = all.iter().map(|(r, _)| r.end.min(c).saturating_sub(r.start.min(c))).sum();
    kassert!(h.free_bytes() == c - busy, "{what}: free {:#x}, ceiling {c:#x} less busy {busy:#x}", h.free_bytes());
    Ok(())
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[(self.next() % of.len() as u64) as usize]
    }
}

/// Random creates, frees, the chain's takes and gives back, before and after the firmware's regions are known:
/// after every step the heap is whole, every object at its alignment, and nothing above half of VRAM before.
pub(crate) fn check_model() -> ktest::TestResult {
    let l = layout()?;
    let mut h = after_gmc(&l, false)?;
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut live: Vec<(u32, u64)> = Vec::new();
    let mut takes: Vec<Range<u64>> = Vec::new();
    let (mut made, mut refused) = (0, 0);
    for step in 0..2400 {
        if step == 1200 {
            kassert!(h.objects().ranges().chain(h.taken.iter().map(|t| t.1.clone())).all(|r| r.end <= VRAM / 2), "step {step}: above half before the firmware's regions");
            h.keep_firmware(&FW).map_err(|e| format!("step {step}: {e:?}"))?;
        }
        match rng.next() % 8 {
            0..=3 => {
                let bytes = rng.pick(&[P, 3 * P, 64 << 10, M + P, 2 * M, 7360 * P, 33 * M]);
                let align = rng.pick(&[P, 64 << 10, 256 << 10, 2 * M]);
                let use_ = rng.pick(&[Use::Kernel, Use::Slab]);
                match h.create("model", bytes, align, use_) {
                    Ok((handle, r)) => {
                        kassert!(r.start % align == 0 && r.end - r.start == bytes, "step {step}: {r:x?} for {bytes:#x} at {align:#x}");
                        live.push((handle, align));
                        made += 1;
                    }
                    Err(RangeStop::NoRoom { .. }) => refused += 1,
                    Err(e) => return Err(format!("step {step}: {e:?}")),
                }
            }
            4 | 5 if !live.is_empty() => {
                let i = (rng.next() % live.len() as u64) as usize;
                let (handle, _) = live.swap_remove(i);
                kassert!(h.release(handle) && !h.release(handle), "step {step}: release {handle}");
            }
            6 => {
                if let Ok(r) = h.take("rung", rng.pick(&[P, 2 * P, M]), P) {
                    takes.push(r);
                }
            }
            7 if !takes.is_empty() => {
                let r = takes.swap_remove((rng.next() % takes.len() as u64) as usize);
                kassert!(h.give_back(&r), "step {step}: give back {r:x?}");
            }
            _ => {}
        }
        whole(&h, &format!("step {step}"))?;
        for (handle, align) in &live {
            let o = h.object(*handle).ok_or("a live object is gone")?;
            kassert!(o.range.start % align == 0, "step {step}: {:x?} lost its alignment {align:#x}", o.range);
        }
    }
    kassert!(made > 800 && refused < made, "{made} made, {refused} refused");
    Ok(())
}

/// Filled up with objects of 64 MiB, 2 MiB and 4 KiB: nothing is left free, and the picture, the
/// window and the firmware's regions are whole; before the regions are known nothing lies above half of VRAM.
pub(crate) fn check_reservations() -> ktest::TestResult {
    let l = layout()?;
    let mut h = after_gmc(&l, false)?;
    let kept_before: Vec<(Kept, Range<u64>)> = h.kept().to_vec();
    let fill = |h: &mut VramHeap, what: &str| -> ktest::TestResult {
        fill(h, Use::Slab);
        kassert!(h.free_bytes() == 0, "{what}: {:#x} still free", h.free_bytes());
        whole(h, what)
    };
    fill(&mut h, "firmware unknown")?;
    kassert!(h.objects().ranges().all(|r| r.end <= VRAM / 2), "an object above half of VRAM");
    kassert!(h.kept() == &kept_before[..], "the kept ranges changed");
    h.keep_firmware(&FW).map_err(|e| format!("{e:?}"))?;
    fill(&mut h, "firmware known")?;
    kassert!(h.kept().len() == 4 && h.kept()[..2] == kept_before[..], "kept {:x?}", h.kept());
    // Everything back: only the chain's ranges and the scanout's second buffer stay.
    let handles: Vec<u32> = h.objects().iter().filter(|(_, o)| o.what == "fill").map(|(x, _)| x).collect();
    for x in handles {
        h.release(x);
    }
    kassert!(h.objects().len() == 1 && h.named(SCANOUT_B).is_some(), "left {}", h.objects().len());
    whole(&h, "emptied")
}

/// Where objects go, against Linux: every object top-down. At ttm init Linux holds the VBIOS's 516 MiB at the top,
/// and its GART table, a kernel object with a CPU address (CPU_ACCESS_REQUIRED | VRAM_CONTIGUOUS,
/// amdgpu_object.c:258-260), lands right below it: MC 0x83_DAB00000 (the trace's line 30 at 96.02358). Once the
/// secure OS named its two regions Linux frees the VBIOS's (amdgpu_psp.c:1103-1117), so an object lands right below
/// the 50 MiB at the top. The scanout's second buffer once, outside the picture and the window, right below the
/// ceiling of the chain.
pub(crate) fn check_direction() -> ktest::TestResult {
    let l = layout()?;
    let mut linux = Bump::new(&l);
    linux.keep_firmware(&[VRAM - 516 * M..VRAM]).map_err(|e| format!("{e:?}"))?;
    let (_, gart) = linux.create("GART table", M, P, Use::Kernel).map_err(|e| format!("{e:?}"))?;
    kassert!(MC + gart.start == 0x83_dab0_0000, "Linux's GART table lies at 0x83dab00000, here at {:#x}", MC + gart.start);
    // BitsOS's own rule from here (the buddy's choice is not in the trace): the next object right below.
    let (_, next) = linux.create("next", P, P, Use::Kernel).map_err(|e| format!("{e:?}"))?;
    kassert!(next.end == gart.start, "the next object at {next:x?}, the GART table at {gart:x?}");
    let mut h = after_gmc(&l, true)?;
    let (_, top) = h.create("no cpu", M, P, Use::Kernel).map_err(|e| format!("{e:?}"))?;
    kassert!(top.end == FW[0].start && top.start >= FW[1].end, "top-down under the 50 MiB at the top: {top:x?}");
    let b = h.named(SCANOUT_B).ok_or("no scanout B")?.1.range.clone();
    let window = l.window.clone();
    let picture = l.fb.clone().ok_or("no picture")?;
    kassert!(b.end == VRAM / 2 && b.end - b.start == 16 * M && b.start % (2 * M) == 0, "scanout B at {b:x?}");
    kassert!(b.start >= window.end && b.start >= picture.end, "scanout B {b:x?} meets the window {window:x?} or the picture");
    kassert!(h.scanout_b(&l) == Some(b.clone()) && h.objects().iter().filter(|(_, o)| o.what == SCANOUT_B).count() == 1, "a second scanout B");
    // The 780M's rule (A1 = A0 + 32 MiB) would lie in the window here: that is why it is a heap object.
    kassert!(window.contains(&(picture.start + crate::attach::BACK_OFFSET)), "the window {window:x?} no longer covers A0 + 32 MiB");
    // A card without a firmware picture has no flip, and no second buffer.
    let bare = Layout { fb: None, ..l };
    kassert!(Bump::new(&bare).scanout_b(&bare).is_none(), "a second buffer without a picture");
    Ok(())
}

pub(crate) struct Mem {
    pub mem: CardMem,
    pub bar: Arc<FakeBar>,
    pub hdp: Arc<CountingHdp>,
}

/// The card's memory after the chain on the fake BAR0.
pub(crate) fn card(h: VramHeap) -> Result<Mem, String> {
    card_with(h, TABLE_RESERVE)
}

pub(crate) fn card_with(h: VramHeap, table_reserve: u64) -> Result<Mem, String> {
    let bar = Arc::new(FakeBar::new());
    let hdp = Arc::new(CountingHdp::default());
    let raw: Arc<dyn CarveIo> = bar.clone();
    let mem = CardMem::new(CardInputs { heap: cardcarve::shared(h), bar0: BAR0, mc_base: MC, raw, hdp: hdp.clone(), table_reserve, gtt_total: GTT, tcc: 0x20 }).ok_or("no carve-out")?;
    Ok(Mem { mem, bar, hdp })
}

/// Fills the heap with objects of 64 MiB, 2 MiB and 4 KiB until nothing is free below the ceiling.
pub(crate) fn fill(h: &mut VramHeap, use_: Use) {
    for bytes in [64 * M, 2 * M, P] {
        while h.create("fill", bytes, bytes, use_).is_ok() {}
    }
}

pub(crate) fn vram(m: &CardMem, pages: u64, flags: u32) -> Result<Arc<dyn Exporter>, String> {
    cardbo::create(m, &Want { place: BoPlace::Vram, pages, align_pages: 1, flags: u64::from(flags) }, &PinOwner::new(50)).map_err(|e| format!("errno {e}"))
}

/// INFO's numbers are what the heap handed out, and Linux's formulas over them (amdgpu_kms.c:825-885).
pub(crate) fn check_info() -> ktest::TestResult {
    let l = layout()?;
    let h = after_gmc(&l, true)?;
    let kept: u64 = h.kept().iter().map(|(_, r)| r.end - r.start).sum::<u64>() + h.taken.iter().map(|(_, r)| r.end - r.start).sum::<u64>() + 16 * M;
    let c = card(h)?;
    let m0 = c.mem.memory();
    kassert!(m0.vram_total == VRAM && m0.vram_visible == VRAM && m0.vram_usage == kept && m0.vram_pinned == kept + TABLE_RESERVE, "{m0:x?}, kept {kept:#x}");
    kassert!(m0.visible_pinned == m0.vram_pinned && m0.vis_vram_usage == m0.vram_usage && m0.gtt_total == GTT && m0.gtt_usage == 0, "{m0:x?}");
    let info = drm::info::memory_info(&m0);
    let usable = VRAM - m0.vram_pinned - VM_RESERVED_VRAM;
    kassert!(info.vram.total_heap_size == VRAM && info.vram.usable_heap_size == usable && info.vram.heap_usage == kept && info.vram.max_allocation == usable * 3 / 4, "{:?}", info.vram);
    kassert!(info.cpu_accessible_vram.total_heap_size == VRAM && info.cpu_accessible_vram.usable_heap_size == usable, "{:?}", info.cpu_accessible_vram);
    kassert!(drm::info::vram_gtt(&m0).vram_size == usable, "VRAM_GTT");
    // The same against fixed figures, not the heap's record: the picture with its distance (14.1 MiB to 16, plus 2),
    // the window (64), the firmware's two regions (54), the GART table (1), the default page and the scanout's
    // second buffer (16); pinned adds the table reserve; Linux's formulas (amdgpu_kms.c:828-875) over them.
    const USED: u64 = (18 + 64 + 54 + 1 + 16) * M + P;
    kassert!(m0.vram_usage == USED && m0.vram_pinned == USED + 16 * M && m0.gart_pinned == 0, "{m0:x?}");
    kassert!(info.vram.usable_heap_size == (16304 - 153 - 16 - 8) * M - P && info.gtt.usable_heap_size == GTT, "{:?}", info);
    // Each object raises the usage by its size, and takes it back.
    let a = vram(&c.mem, 16, 0)?;
    kassert!(c.mem.memory().vram_usage == kept + 16 * P, "{:#x}", c.mem.memory().vram_usage);
    let b = vram(&c.mem, 7360, AMDGPU_GEM_CREATE_NO_CPU_ACCESS)?;
    let m1 = c.mem.memory();
    kassert!(m1.vram_usage == kept + 16 * P + 7360 * P && m1.vram_pinned == m0.vram_pinned, "{m1:x?}");
    drop(a);
    drop(b);
    kassert!(c.mem.memory().vram_usage == kept, "not given back: {:x?}", c.mem.memory());
    // A refused object changes nothing: larger than VRAM, and over what a program may have (8 MiB for the tables).
    let before = c.mem.memory();
    kassert!(vram(&c.mem, 2 * VRAM / P, 0).is_err(), "an object larger than VRAM");
    let over = (VRAM - VM_RESERVED_VRAM - before.vram_usage) / P + 1;
    kassert!(vram(&c.mem, over, 0).is_err(), "an object into the VM's reserve");
    kassert!(c.mem.memory() == before, "a refused object changed {:x?}", c.mem.memory());
    // GTT follows its pool.
    let g = cardbo::create(&c.mem, &Want { place: BoPlace::Gtt, pages: 256, align_pages: 1, flags: 0 }, &PinOwner::new(50)).map_err(|e| format!("errno {e}"))?;
    let mg = c.mem.memory();
    kassert!(mg.gtt_usage == 256 * P && drm::info::memory_info(&mg).gtt.heap_usage == 256 * P, "{mg:x?}");
    kassert!(cardbo::create(&c.mem, &Want { place: BoPlace::Gtt, pages: GTT / P, align_pages: 1, flags: 0 }, &PinOwner::new(50)).is_err(), "more than GTT");
    drop(g);
    kassert!(c.mem.memory().gtt_usage == 0, "GTT not given back");
    kassert!(dcc_alignment(0x20) == 256 << 10 && dcc_alignment(24) == 32 * 24 * 1024, "DCC alignment");
    Ok(())
}

/// The combinations kwin's Mesa asked for in the trace (place, flags, pages): each made and freed, VRAM ones mapped
/// write-combined at BAR0, the DCC one at 256 KiB, every one reading zero at first.
pub(crate) fn check_flags() -> ktest::TestResult {
    const CLEARED_WIPE: u32 = AMDGPU_GEM_CREATE_VRAM_CLEARED | AMDGPU_GEM_CREATE_VRAM_WIPE_ON_RELEASE;
    let cases: [(BoPlace, u64, u64); 12] = [
        (BoPlace::Gtt, u64::from(CLEARED_WIPE | AMDGPU_GEM_CREATE_EXPLICIT_SYNC), 1),
        (BoPlace::Vram, u64::from(AMDGPU_GEM_CREATE_CPU_GTT_USWC | AMDGPU_GEM_CREATE_VRAM_CONTIGUOUS), 1),
        (BoPlace::Gtt, u64::from(AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED | AMDGPU_GEM_CREATE_VRAM_CONTIGUOUS), 703),
        (BoPlace::Vram, u64::from(AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED | AMDGPU_GEM_CREATE_VRAM_CONTIGUOUS), 332),
        (BoPlace::Vram, u64::from(AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED | AMDGPU_GEM_CREATE_CPU_GTT_USWC | CLEARED_WIPE | AMDGPU_GEM_CREATE_EXPLICIT_SYNC), 20),
        (BoPlace::Vram, u64::from(AMDGPU_GEM_CREATE_NO_CPU_ACCESS | AMDGPU_GEM_CREATE_CPU_GTT_USWC | CLEARED_WIPE) | AMDGPU_GEM_CREATE_GFX12_DCC, 7360),
        (BoPlace::Vram, u64::from(AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED | AMDGPU_GEM_CREATE_VRAM_CONTIGUOUS), 256),
        (BoPlace::System, u64::from(AMDGPU_GEM_CREATE_VRAM_WIPE_ON_RELEASE), 8192),
        (BoPlace::Vram, u64::from(AMDGPU_GEM_CREATE_NO_CPU_ACCESS | AMDGPU_GEM_CREATE_VRAM_CONTIGUOUS), 1024),
        (BoPlace::Vram, u64::from(AMDGPU_GEM_CREATE_NO_CPU_ACCESS | AMDGPU_GEM_CREATE_CPU_GTT_USWC | CLEARED_WIPE | AMDGPU_GEM_CREATE_DISCARDABLE), 2688),
        (BoPlace::Gtt, u64::from(AMDGPU_GEM_CREATE_CPU_GTT_USWC | CLEARED_WIPE), 512),
        (BoPlace::Vram, u64::from(AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED | AMDGPU_GEM_CREATE_CPU_GTT_USWC | AMDGPU_GEM_CREATE_VRAM_CLEARED | AMDGPU_GEM_CREATE_VRAM_CONTIGUOUS), 3600),
    ];
    let l = layout()?;
    let c = card(after_gmc(&l, true)?)?;
    let start = c.mem.memory();
    // Dirty VRAM first: a freed object's data must not reach the next.
    let dirty = vram(&c.mem, 8192, 0)?;
    for i in 0..8192 {
        kassert!(dirty.write(i * P, &[0x5a; 64]), "dirty write");
    }
    drop(dirty);
    let mut held = Vec::new();
    for (i, (place, flags, pages)) in cases.iter().enumerate() {
        let want = Want { place: *place, pages: *pages, align_pages: 1, flags: *flags };
        let bo = cardbo::create(&c.mem, &want, &PinOwner::new(50)).map_err(|e| format!("case {i}: errno {e}"))?;
        kassert!(bo.size() == pages * P, "case {i}: size {:#x}", bo.size());
        if *place != BoPlace::Vram {
            let uswc = flags & u64::from(AMDGPU_GEM_CREATE_CPU_GTT_USWC) != 0;
            kassert!(want.gtt_wc() == uswc, "case {i}: GTT write-combined {} for flags {flags:#x}", want.gtt_wc());
            // The pages' type itself only the kernel's pages show (the host's stand-in has none).
            #[cfg(not(test))]
            kassert!(matches!(bo.aperture(), Some(Aperture::Pages(p)) if (p.cache() == mm::dma::DmaCache::WriteCombining) == uswc), "case {i}: GTT pages of the wrong type");
        }
        let mut b = [0xffu8; 64];
        for at in [0, (pages - 1) * P] {
            kassert!(bo.read(at, &mut b) && b == [0; 64], "case {i}: not zero at {at:#x}: {b:x?}");
        }
        if *place == BoPlace::Vram {
            let phys = bo.page_phys(0).ok_or("no frame")?;
            let off = phys - BAR0.phys;
            kassert!(phys >= BAR0.phys && off + bo.size() <= VRAM, "case {i}: {phys:#x} outside BAR0");
            kassert!(matches!(bo.aperture(), Some(Aperture::Mmio { phys: p, cache: hal::paging::CacheType::WriteCombining, .. }) if p == phys), "case {i}: not mapped write-combined at BAR0");
            if flags & AMDGPU_GEM_CREATE_GFX12_DCC != 0 {
                kassert!(off % (256 << 10) == 0, "case {i}: DCC object at {off:#x}");
            }
        }
        held.push(bo);
    }
    let m = c.mem.memory();
    kassert!(m.vram_usage > start.vram_usage && m.gtt_usage == (1 + 703 + 512) * P, "{m:x?}");
    // The alignments a program asks for, up to 2 MiB, on small objects too.
    for align_pages in [1u32, 16, 64, 512] {
        let bo = cardbo::create(&c.mem, &Want { place: BoPlace::Vram, pages: 3, align_pages, flags: 0 }, &PinOwner::new(50)).map_err(|e| format!("align {align_pages}: errno {e}"))?;
        let off = bo.page_phys(0).ok_or("no frame")? - BAR0.phys;
        kassert!(off % (u64::from(align_pages) * P) == 0, "{align_pages} pages of alignment: at {off:#x}");
        held.push(bo);
    }
    // DCC's alignment on its own: small objects pack inside a slab, a small DCC object behind them still starts on
    // 256 KiB.
    let off = |b: &Arc<dyn Exporter>| b.page_phys(0).map_or(0, |p| p - BAR0.phys);
    let p1 = vram(&c.mem, 1, 0)?;
    let p2 = vram(&c.mem, 1, 0)?;
    let dcc = cardbo::create(&c.mem, &Want { place: BoPlace::Vram, pages: 3, align_pages: 1, flags: AMDGPU_GEM_CREATE_GFX12_DCC }, &PinOwner::new(50)).map_err(|e| format!("DCC: errno {e}"))?;
    kassert!(off(&p2) % (256 << 10) != 0 && off(&dcc) % (256 << 10) == 0, "one page at {:#x}, then {:#x}, the DCC object at {:#x}", off(&p1), off(&p2), off(&dcc));
    held.extend([p1, p2, dcc]);
    held.clear();
    let end = c.mem.memory();
    kassert!(end.vram_usage == start.vram_usage && end.gtt_usage == 0, "not given back: {end:x?}");
    kassert!(c.bar.seen.maps.lock().iter().all(|(_, k)| *k == MemKind::User), "a GEM slab not write-combined");
    Ok(())
}

/// The CPU clear: a freed object's place, made again, reads zero through the window and on the card, the store
/// drained and the HDP flushed once behind it.
pub(crate) fn check_clear() -> ktest::TestResult {
    let l = layout()?;
    let c = card(after_gmc(&l, true)?)?;
    let a = vram(&c.mem, 4, 0)?;
    let phys = a.page_phys(0).ok_or("no frame")?;
    kassert!(a.write(100, &[0xa5; 300]), "write");
    let mut seen = [0u8; 4];
    c.bar.peek(phys - BAR0.phys + 100, &mut seen);
    kassert!(seen == [0xa5; 4], "the card does not see the store: {seen:x?}");
    drop(a);
    let flushes = c.hdp.0.load(Ordering::Acquire);
    let b = vram(&c.mem, 4, 0)?;
    kassert!(b.page_phys(0) == Some(phys), "the place was not reused");
    kassert!(c.hdp.0.load(Ordering::Acquire) == flushes + 1, "{} HDP flushes for one create", c.hdp.0.load(Ordering::Acquire) - flushes);
    kassert!(!c.bar.seen.dirty.load(Ordering::Acquire), "a store not drained");
    let mut back = [0xffu8; 400];
    kassert!(b.read(0, &mut back) && back.iter().all(|x| *x == 0), "not cleared through the window");
    c.bar.peek(phys - BAR0.phys, &mut back);
    kassert!(back.iter().all(|x| *x == 0), "not cleared on the card");
    Ok(())
}

/// Windows over VRAM: only whole objects, never a kept or taken range (a range a stage gave back is free and may
/// become a slab), slabs never meet the chain's ranges or each other, no page gets two windows; the stack stays
/// in the stage budget.
pub(crate) fn check_slabs() -> ktest::TestResult {
    let top = crate::rdna4::depth::stack_at();
    let l = layout()?;
    let mut h = after_gmc(&l, true)?;
    let rung = h.take("rung", 2 * M, 2 * M).map_err(|e| format!("{e:?}"))?;
    let c = card(h)?;
    let check = |r: Range<u64>| CardCarve { heap: c.mem.heap.clone(), bar0: BAR0, raw: c.bar.clone(), hdp: c.hdp.clone() }.check(&r);
    let table = c.mem.heap.lock().taken.iter().find(|(w, _)| *w == "GART table").map(|x| x.1.clone()).ok_or("no table")?;
    kassert!(check(l.window.clone()) == Err(MapStop::Over("a kept range")), "the window");
    kassert!(check(table.clone()) == Err(MapStop::Over("GART table")), "the GART table");
    kassert!(check(rung.clone()) == Err(MapStop::Over("rung")), "a taken range");
    kassert!(check(FW[1].clone()) == Err(MapStop::Over("a kept range")), "the firmware's region");
    kassert!(check(VRAM / 4..VRAM / 4 + 2 * M) == Err(MapStop::NoObject) && check(VRAM - P..VRAM + P) == Err(MapStop::Outside), "free or outside");
    let b = c.mem.heap.lock().named(SCANOUT_B).ok_or("no scanout B")?.1.range.clone();
    kassert!(check(b.clone()).is_ok(), "the scanout's second buffer");
    // A window must lie inside one object: one from inside scanout B past its end is refused.
    kassert!(check(b.start + P..b.end).is_ok() && check(b.start + P..b.end + 2 * M) == Err(MapStop::NoObject), "a window past an object's end");
    // Given back, the rung's range is free; in a full heap it is the one free range, and a slab made there may have
    // a window.
    let fillers: Vec<u32> = {
        let mut g = c.mem.heap.lock();
        fill(&mut g, Use::Kernel);
        kassert!(g.free_bytes() == 0 && g.give_back(&rung), "full, then the rung back");
        g.objects().iter().filter(|(_, o)| o.what == "fill").map(|(x, _)| x).collect()
    };
    kassert!(check(rung.clone()) == Err(MapStop::NoObject), "a range given back is free");
    let (sh, sr) = c.mem.heap.lock().create("slab", 2 * M, 2 * M, Use::Slab).map_err(|e| format!("{e:?}"))?;
    kassert!(sr == rung && check(sr).is_ok(), "the given-back range as a slab");
    {
        let mut g = c.mem.heap.lock();
        g.release(sh);
        for x in fillers {
            g.release(x);
        }
    }
    // GEM objects of every size until VRAM is full: the slabs come from the heap's free space only.
    let mut held = Vec::new();
    for pages in [512 * M / P, 2 * M / P, 1] {
        while let Ok(bo) = vram(&c.mem, pages, 0) {
            held.push(bo);
            kassert!(held.len() < 40_000, "VRAM does not fill");
        }
    }
    let fixed: Vec<Range<u64>> = {
        let g = c.mem.heap.lock();
        g.kept().iter().map(|(_, r)| r.clone()).chain(g.taken.iter().map(|(_, r)| r.clone())).collect()
    };
    let maps = c.bar.seen.maps.lock().clone();
    for (i, (r, _)) in maps.iter().enumerate() {
        kassert!(r.start % (2 * M) == 0 && r.end % (2 * M) == 0, "slab {r:x?} not whole pieces");
        kassert!(!fixed.iter().any(|f| f.start < r.end && r.start < f.end), "slab {r:x?} meets a range of the chain");
        kassert!(!maps[i + 1..].iter().any(|(o, _)| o.start < r.end && r.start < o.end), "slab {r:x?} made twice");
    }
    kassert!(!c.bar.seen.alias.load(Ordering::Acquire), "a page had two windows");
    // Full: what is left is the tables' reserve and holes smaller than a slab.
    let free = c.mem.heap.lock().free_bytes();
    kassert!(free <= TABLE_RESERVE + 4 * M, "VRAM not full: {free:#x} free, {:x?}", c.mem.memory());
    whole(&c.mem.heap.lock(), "full")?;
    held.clear();
    kassert!(c.mem.heaps.bytes().user_used == 0, "objects left");
    // A slab goes back to the heap only after its window is gone: every window still alive lies in an object, and
    // filling VRAM again over the slabs given back never meets one of them.
    {
        let live = c.bar.seen.live.lock().clone();
        let g = c.mem.heap.lock();
        kassert!(live.iter().all(|r| g.objects().holding(r).is_some()), "a window over a range the heap took back");
    }
    for pages in [512 * M / P, 2 * M / P] {
        while let Ok(bo) = vram(&c.mem, pages, 0) {
            held.push(bo);
        }
    }
    kassert!(held.len() > 8 && !c.bar.seen.alias.load(Ordering::Acquire), "a page had two windows after reuse");
    held.clear();
    let deep = top.saturating_sub(c.bar.seen.deepest.load(Ordering::Acquire));
    kassert!(deep <= STAGE_STACK, "the heap reached BAR0 {deep} bytes deep, over {STAGE_STACK}");
    Ok(())
}

ktest::ktest!("gx.rdna4.heap.model", Safe, check_model);
ktest::ktest!("gx.rdna4.heap.reservations", Safe, check_reservations);
ktest::ktest!("gx.rdna4.heap.direction", Safe, check_direction);
ktest::ktest!("gx.rdna4.heap.info", Safe, check_info);
ktest::ktest!("gx.rdna4.heap.flags", Safe, check_flags);
ktest::ktest!("gx.rdna4.heap.clear", Safe, check_clear);
ktest::ktest!("gx.rdna4.heap.slabs", Safe, check_slabs);
