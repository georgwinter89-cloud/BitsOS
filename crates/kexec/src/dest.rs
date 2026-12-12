//! Where the new kernel's image and initramfs will lie once the stub copied them (R-2): one contiguous range each
//! (the new kernel reads one KERNEL_IMAGE and one MODULE range), chosen from the RAM that is free after the
//! hand-over (`memmap::free_ranges` of the rebuilt map: the running kernel's own image, tables and the replaced
//! initramfs included, never `BITS_KEEP`, a kept module, ACPI or MMIO). Pure.
//!
//! Top-down in the highest range that fits, as Linux's `locate_mem_hole_top_down`, so the new kernel's largest
//! free piece (its heap seed) stays whole below. Never below 1 MiB (`memmap::FLOOR`, also the new kernel's heap
//! seed's). Memory the running kernel uses is fine: it is stopped before the copy. Only the frames that must
//! survive the copy and cannot move are kept out, by the map the caller builds (the bridge root the jump runs on,
//! marked as page tables); everything else Reload holds is moved out of the way by `Kimage::place`.

use crate::kimage::PAGE;
use crate::memmap::FLOOR;
use alloc::vec::Vec;

/// Starts for ranges of `sizes` bytes (page multiples), in the order of `sizes`, inside `free` (sorted, disjoint
/// `[start, end)` ranges), not overlapping each other. The largest is placed first. `None`: no such place.
pub fn choose(free: &[(u64, u64)], sizes: &[u64]) -> Option<Vec<u64>> {
    let mut holes: Vec<(u64, u64)> = Vec::new();
    for &(s, e) in free {
        let s = s.max(FLOOR).next_multiple_of(PAGE);
        let e = e & !(PAGE - 1);
        if e > s {
            holes.push((s, e));
        }
    }
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&i| core::cmp::Reverse(sizes[i]));
    let mut out = alloc::vec![0u64; sizes.len()];
    for i in order {
        let size = sizes[i].next_multiple_of(PAGE).max(PAGE);
        let h = holes.iter_mut().filter(|h| h.1 - h.0 >= size).max_by_key(|h| h.1)?;
        h.1 -= size;
        out[i] = h.1;
    }
    Some(out)
}
