//! Wave 45 (MM, spec piece 18): the object half of the card's VRAM manager. `vram::Bump` keeps the picture, the
//! secure processor's window and the firmware's regions and hands the chain's stages their ranges lowest first; the
//! objects here (the scanout's second buffer, the slabs of the GEM and table heaps, `cardcarve::CardSlabs`) live in
//! the same struct, so `take` sees them as busy and they never meet anything `take` handed out or anything kept.
//! They stay out of `taken` and `kept()`, which the chain's comparison and its tests read by name and count.
//!
//! Placement: every object top-down, the highest free range that fits. Linux's `amdgpu_bo_placement_from_domain`
//! (amdgpu_object.c:112-148) only limits a CPU_ACCESS_REQUIRED object to the visible part (all of VRAM on this
//! card, so no limit) and marks every other TOPDOWN; neither is bottom-up, since the buddy takes the smallest free
//! block that fits and its high end (`alloc_from_freetree`, buddy.c:885-926; TOPDOWN the highest such block,
//! `get_maxblock` :857-883). So Linux's kernel objects sit near the top whatever their flag, the trace's GART table
//! (CPU_ACCESS_REQUIRED, amdgpu_gart.c:270 and amdgpu_object.c:258-260) right below the VBIOS's region. Where a
//! later object lands differs from Linux's buddy (spec section 6, declared difference 5). Every object here is
//! contiguous (Linux's are only with VRAM_CONTIGUOUS; spec section 7, `fragmentation`). Until the firmware's
//! region is known (the ring stage) nothing goes above half of VRAM, as for `take`. No eviction (G6). Freeing an
//! object takes its range back at once: no pending reservations as Linux's `do_reserve` keeps them.

use super::vram::{Bump, Layout, RangeStop};
use crate::bo::PAGE;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ops::Range;

/// The card's VRAM manager under its desktop name: one struct, the chain's ranges and the objects.
pub type VramHeap = Bump;

/// The scanout's second buffer (the map's A1): a kernel object of the heap, found by this name.
pub const SCANOUT_B: &str = "scanout B";
/// The scanout buffers' alignment and size step: the display maps them in 2 MiB pages (`attach::BACK_OFFSET`'s
/// rule on the 780M).
pub const SCANOUT_ALIGN: u64 = 2 << 20;

/// What an object is for: INFO counts a kernel object as pinned, a slab through the heap it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Kernel,
    Slab,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    pub what: &'static str,
    pub range: Range<u64>,
    pub use_: Use,
}

/// The objects by handle and by start.
#[derive(Clone, Debug, Default)]
pub struct Objects {
    by_handle: BTreeMap<u32, Object>,
    /// start -> (end, handle)
    by_start: BTreeMap<u64, (u64, u32)>,
    next: u32,
}

impl Objects {
    /// Every object's range, lowest first.
    pub fn ranges(&self) -> impl DoubleEndedIterator<Item = Range<u64>> + '_ {
        self.by_start.iter().map(|(&s, &(e, _))| s..e)
    }

    pub fn len(&self) -> usize {
        self.by_handle.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_handle.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, &Object)> {
        self.by_handle.iter().map(|(h, o)| (*h, o))
    }

    /// The object whose range holds all of `r`.
    pub fn holding(&self, r: &Range<u64>) -> Option<u32> {
        let (_, &(end, h)) = self.by_start.range(..=r.start).next_back()?;
        (r.end <= end).then_some(h)
    }

    fn insert(&mut self, o: Object) -> u32 {
        // A handle still in use after a wrap is skipped; there are fewer objects than handles (each holds a page).
        let mut h = self.next.wrapping_add(1).max(1);
        while self.by_handle.contains_key(&h) {
            h = h.wrapping_add(1).max(1);
        }
        self.by_start.insert(o.range.start, (o.range.end, h));
        self.by_handle.insert(h, o);
        self.next = h;
        h
    }

    fn remove(&mut self, h: u32) -> Option<Object> {
        let o = self.by_handle.remove(&h)?;
        self.by_start.remove(&o.range.start);
        Some(o)
    }
}

/// Two sequences in one direction merged: the few kept and taken ranges and the objects' map (no list of all of
/// them is made: the heap may hold thousands of slabs).
struct Merge<B: Iterator<Item = Range<u64>>> {
    a: core::iter::Peekable<alloc::vec::IntoIter<Range<u64>>>,
    b: core::iter::Peekable<B>,
    up: bool,
}

impl<B: Iterator<Item = Range<u64>>> Iterator for Merge<B> {
    type Item = Range<u64>;
    fn next(&mut self) -> Option<Range<u64>> {
        let a_first = match (self.a.peek(), self.b.peek()) {
            (Some(x), Some(y)) => (x.start <= y.start) == self.up,
            (Some(_), None) => true,
            _ => false,
        };
        if a_first { self.a.next() } else { self.b.next() }
    }
}

fn union_len(sorted: impl Iterator<Item = Range<u64>>, ceiling: u64) -> u64 {
    let (mut sum, mut to) = (0u64, 0u64);
    for r in sorted {
        let (s, e) = (r.start.max(to), r.end.min(ceiling));
        if e > s {
            sum += e - s;
        }
        to = to.max(r.end);
    }
    sum
}

impl Bump {
    /// The kept and taken ranges, lowest first (a handful).
    fn fixed(&self) -> Vec<Range<u64>> {
        let mut v: Vec<Range<u64>> = self.kept().iter().map(|(_, r)| r.clone()).chain(self.taken.iter().map(|(_, r)| r.clone())).collect();
        v.sort_by_key(|r| r.start);
        v
    }

    /// Everything busy, lowest first: kept, taken and the objects.
    fn busy_up(&self) -> impl Iterator<Item = Range<u64>> + '_ {
        Merge { a: self.fixed().into_iter().peekable(), b: self.objects.ranges().peekable(), up: true }
    }

    /// The same, highest first.
    fn busy_down(&self) -> impl Iterator<Item = Range<u64>> + '_ {
        let mut fixed = self.fixed();
        fixed.reverse();
        Merge { a: fixed.into_iter().peekable(), b: self.objects.ranges().rev().peekable(), up: false }
    }

    fn check(what: &'static str, bytes: u64, align: u64) -> Result<(u64, u64), RangeStop> {
        if bytes == 0 || !align.is_power_of_two() {
            return Err(RangeStop::Bad { what });
        }
        let bytes = bytes.checked_next_multiple_of(PAGE).ok_or(RangeStop::Bad { what })?;
        Ok((bytes, align.max(PAGE)))
    }

    fn find_down(&self, bytes: u64, align: u64) -> Option<u64> {
        let mut top = self.ceiling();
        for b in self.busy_down() {
            if b.start >= top {
                continue;
            }
            let s = top.checked_sub(bytes)? & !(align - 1);
            if s >= b.end {
                return Some(s);
            }
            top = b.start;
        }
        top.checked_sub(bytes).map(|s| s & !(align - 1))
    }

    /// An object of `bytes` (whole pages) at `align`, the highest place below the ceiling outside everything kept,
    /// taken or made before.
    pub fn create(&mut self, what: &'static str, bytes: u64, align: u64, use_: Use) -> Result<(u32, Range<u64>), RangeStop> {
        let (bytes, align) = Self::check(what, bytes, align)?;
        let at = self.find_down(bytes, align).ok_or(RangeStop::NoRoom { what, bytes })?;
        let range = at..at + bytes;
        let h = self.objects.insert(Object { what, range: range.clone(), use_ });
        Ok((h, range))
    }

    /// Frees an object; false for a handle that is none.
    pub fn release(&mut self, handle: u32) -> bool {
        self.objects.remove(handle).is_some()
    }

    pub fn object(&self, handle: u32) -> Option<&Object> {
        self.objects.by_handle.get(&handle)
    }

    /// The first object of that name.
    pub fn named(&self, what: &str) -> Option<(u32, &Object)> {
        self.objects.by_handle.iter().find(|(_, o)| o.what == what).map(|(h, o)| (*h, o))
    }

    pub fn objects(&self) -> &Objects {
        &self.objects
    }

    /// The scanout's second buffer: made once, behind nothing the chain takes. Its size is the firmware picture's
    /// rounded up to 2 MiB pages, its place the highest such free range below the ceiling (half of VRAM until the
    /// firmware's region is known), so `take`'s lowest-first ranges of the chain stay exactly where they were and
    /// it lies outside the picture and the secure processor's window (`gmcstage::plan` makes it before any stage
    /// needs the window). A card without a firmware picture has no flip and gets none.
    pub fn scanout_b(&mut self, l: &Layout) -> Option<Range<u64>> {
        if let Some((_, o)) = self.named(SCANOUT_B) {
            return Some(o.range.clone());
        }
        let fb = l.fb.as_ref()?;
        let bytes = (fb.end - fb.start).checked_next_multiple_of(SCANOUT_ALIGN)?;
        self.create(SCANOUT_B, bytes, SCANOUT_ALIGN, Use::Kernel).ok().map(|(_, r)| r)
    }

    /// Free bytes below the ceiling.
    pub fn free_bytes(&self) -> u64 {
        let c = self.ceiling();
        c.saturating_sub(union_len(self.busy_up(), c))
    }

    /// What programs can never have: everything kept, everything taken and every kernel object.
    pub fn kernel_bytes(&self) -> u64 {
        let v = self.vram_bytes();
        union_len(self.fixed().into_iter(), v) + self.objects.by_handle.values().filter(|o| o.use_ == Use::Kernel).map(|o| o.range.end - o.range.start).sum::<u64>()
    }

    /// What kept or taken range meets `r`, by its name.
    pub fn fixed_over(&self, r: &Range<u64>) -> Option<&'static str> {
        let meets = |x: &Range<u64>| x.start < r.end && r.start < x.end;
        if self.kept().iter().any(|(_, x)| meets(x)) {
            return Some("a kept range");
        }
        self.taken.iter().find(|(_, x)| meets(x)).map(|(w, _)| *w)
    }
}

