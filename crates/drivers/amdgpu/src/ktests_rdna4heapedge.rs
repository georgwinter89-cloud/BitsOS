//! Wave 45 (MM): the edges of the RX 9070 XT's VRAM heap, beside `ktests_rdna4heap`: refused requests, the
//! ceiling with a firmware region not at the top, the 8 MiB rule alone, a BAR0 smaller than VRAM. All Safe.

use crate::hw::heap::CarveIo;
use crate::ktests_rdna4heap::{BAR0, FW, GTT, M, MC, P, VRAM, after_gmc, card, card_with, fill, layout, vram, whole};
use crate::rdna4::attach::BarFact;
use crate::rdna4::cardcarve::{self, CardCarve, MapStop};
use crate::rdna4::cardmem::{CardInputs, CardMem, TABLE_RESERVE, VM_RESERVED_VRAM};
use crate::rdna4::fakebar::{CountingHdp, FakeBar};
use crate::rdna4::vram::{Kept, RangeStop};
use crate::rdna4::vramheap::{SCANOUT_B, Use};
use alloc::format;
use alloc::sync::Arc;
use ktest::kassert;

/// Refused requests change nothing: an empty object, an alignment that is no power of two, a size past the end of
/// the numbers once rounded, one larger than VRAM; a firmware region over a heap object (the scanout's second
/// buffer), named with a free one, keeps neither.
pub(crate) fn check_refusals() -> ktest::TestResult {
    let l = layout()?;
    let mut h = after_gmc(&l, false)?;
    let (n, free) = (h.objects().len(), h.free_bytes());
    for (bytes, align) in [(0, P), (P, 3 * P), (u64::MAX - 5, P)] {
        kassert!(h.create("bad", bytes, align, Use::Kernel) == Err(RangeStop::Bad { what: "bad" }), "{bytes:#x} at {align:#x}");
    }
    kassert!(h.create("big", VRAM, P, Use::Kernel) == Err(RangeStop::NoRoom { what: "big", bytes: VRAM }), "larger than VRAM");
    kassert!(h.objects().len() == n && h.free_bytes() == free, "a refused object changed the heap");
    let b = h.named(SCANOUT_B).ok_or("no scanout B")?.1.range.clone();
    let kept = h.kept().to_vec();
    let over = b.start + P..b.start + 2 * P;
    let r = h.keep_firmware(&[FW[0].clone(), over.clone()]);
    kassert!(r == Err(RangeStop::Overlap { kept: Kept::Firmware, range: over, over: SCANOUT_B, at: b }), "{r:x?}");
    kassert!(h.kept() == &kept[..] && h.free_bytes() == free, "a refused region was kept: {:x?}", h.kept());
    Ok(())
}

/// A firmware region that does not end at the top of VRAM is kept, and the ceiling stays at half: Linux keeps the
/// VBIOS's region then (amdgpu_psp.c:1098-1101). Filled up, nothing lies above half. With the top region named too
/// the rest of VRAM is the heap's, the space between the two regions among it (Linux frees it, :1103).
pub(crate) fn check_firmware_top() -> ktest::TestResult {
    let l = layout()?;
    let mut h = after_gmc(&l, false)?;
    h.keep_firmware(core::slice::from_ref(&FW[1])).map_err(|e| format!("{e:?}"))?;
    kassert!(h.kept().iter().any(|(k, r)| *k == Kept::Firmware && *r == FW[1]), "{:x?}", h.kept());
    fill(&mut h, Use::Slab);
    kassert!(h.free_bytes() == 0 && h.objects().ranges().all(|r| r.end <= VRAM / 2), "an object above half");
    kassert!(h.take("rung", P, P).is_err(), "a range above half");
    whole(&h, "one region")?;
    h.keep_firmware(&FW).map_err(|e| format!("{e:?}"))?;
    fill(&mut h, Use::Slab);
    kassert!(h.free_bytes() == 0 && h.objects().ranges().any(|r| r.start >= FW[1].end && r.end <= FW[0].start), "the space between the regions stayed empty");
    whole(&h, "both regions")
}

/// The 8 MiB rule alone (AMDGPU_VM_RESERVED_VRAM): with no table reserve and a 12 MiB hole as the only free space,
/// an object that ends exactly at VRAM less 8 MiB is made; the next page is refused though the heap has room, and
/// the refusal takes nothing.
pub(crate) fn check_vm_reserve() -> ktest::TestResult {
    let l = layout()?;
    let mut h = after_gmc(&l, true)?;
    let (hole, _) = h.create("hole", 12 * M, 2 * M, Use::Kernel).map_err(|e| format!("{e:?}"))?;
    fill(&mut h, Use::Kernel);
    kassert!(h.free_bytes() == 0 && h.release(hole), "the hole");
    let c = card_with(h, 0)?;
    kassert!(c.mem.memory().vram_usage == VRAM - 12 * M, "{:x?}", c.mem.memory());
    let a = vram(&c.mem, 4 * M / P, 0)?;
    kassert!(c.mem.memory().vram_usage == VRAM - VM_RESERVED_VRAM, "{:x?}", c.mem.memory());
    let free = c.mem.heap.lock().free_bytes();
    kassert!(free == 8 * M && vram(&c.mem, 1, 0).is_err(), "{free:#x} free, and a page past the limit");
    kassert!(c.mem.heap.lock().free_bytes() == free && c.mem.memory().vram_usage == VRAM - VM_RESERVED_VRAM, "the refusal took something");
    drop(a);
    Ok(())
}

/// BAR0 shows all of VRAM, or the card's memory is not made: every object lies top-down, so a BAR0 of 256 MiB
/// (no resized BAR) would reach none (row `bar0-full`). A window past BAR0 is outside; the full BAR0's visible
/// size is VRAM's.
pub(crate) fn check_bar0() -> ktest::TestResult {
    let l = layout()?;
    let small = BarFact { bytes: 256 * M, ..BAR0 };
    let bar = Arc::new(FakeBar::new());
    let hdp = Arc::new(CountingHdp::default());
    let heap = cardcarve::shared(after_gmc(&l, true)?);
    let raw: Arc<dyn CarveIo> = bar.clone();
    let made = CardMem::new(CardInputs { heap: heap.clone(), bar0: small, mc_base: MC, raw, hdp: hdp.clone(), table_reserve: TABLE_RESERVE, gtt_total: GTT, tcc: 0x20 });
    kassert!(made.is_none() && bar.seen.maps.lock().is_empty(), "a BAR0 of 256 MiB over 16304 MiB of VRAM");
    let b = heap.lock().named(SCANOUT_B).ok_or("no scanout B")?.1.range.clone();
    let carve = |bar0: BarFact| CardCarve { heap: heap.clone(), bar0, raw: bar.clone(), hdp: hdp.clone() };
    kassert!(carve(small).check(&b) == Err(MapStop::Outside) && carve(BAR0).check(&b).is_ok(), "scanout B past a small BAR0");
    let c = card(after_gmc(&l, true)?)?;
    let m = c.mem.memory();
    kassert!(m.vram_visible == VRAM && m.visible_pinned == m.vram_pinned && m.vis_vram_usage == m.vram_usage, "{m:x?}");
    Ok(())
}

ktest::ktest!("gx.rdna4.heap.refusals", Safe, check_refusals);
ktest::ktest!("gx.rdna4.heap.firmware_top", Safe, check_firmware_top);
ktest::ktest!("gx.rdna4.heap.vm_reserve", Safe, check_vm_reserve);
ktest::ktest!("gx.rdna4.heap.bar0", Safe, check_bar0);
