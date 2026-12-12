//! Wave 45 (MM): the card's BAR0 for the heap's tests: 16 GiB, of which only pages written with something other
//! than zero are kept, and a counting HDP flush. It watches what the real BAR0 cannot report: two windows over one
//! page at once (two memory types), a store no barrier followed, a barrier with no flush behind it.

use super::cardcarve::HdpFlush;
use crate::hw::heap::{CarveIo, MemKind, Window};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use ksync::SpinLock;

const P: u64 = 4096;

/// What the fake saw.
pub struct Seen {
    /// Every window made: (VRAM offsets, kind).
    pub maps: SpinLock<Vec<(Range<u64>, MemKind)>>,
    /// The windows alive now.
    pub live: SpinLock<Vec<Range<u64>>>,
    /// Two windows met.
    pub alias: AtomicBool,
    /// A store no barrier followed yet.
    pub dirty: AtomicBool,
    pub barriers: AtomicU64,
    /// The lowest stack address at which a window was made or used (`depth::stack_at`).
    pub deepest: AtomicUsize,
}

/// The pages, by page number; a page never written, or filled with zero, is not kept.
pub type Pages = Arc<SpinLock<BTreeMap<u64, Box<[u8]>>>>;

pub struct FakeBar {
    pub pages: Pages,
    pub seen: Arc<Seen>,
}

impl Seen {
    fn new() -> Seen {
        Seen {
            maps: SpinLock::named("gx.fakebar.maps", Vec::new()),
            live: SpinLock::named("gx.fakebar.live", Vec::new()),
            alias: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            barriers: AtomicU64::new(0),
            deepest: AtomicUsize::new(usize::MAX),
        }
    }
}

impl FakeBar {
    pub fn new() -> FakeBar {
        FakeBar { pages: Arc::new(SpinLock::named("gx.fakebar.pages", BTreeMap::new())), seen: Arc::new(Seen::new()) }
    }

    /// Reads VRAM directly, as the card would (no window).
    pub fn peek(&self, at: u64, out: &mut [u8]) {
        let g = self.pages.lock();
        for (i, b) in out.iter_mut().enumerate() {
            let a = at + i as u64;
            *b = g.get(&(a / P)).map_or(0, |p| p[(a % P) as usize]);
        }
    }

    /// Writes VRAM directly, as the card would.
    pub fn poke(&self, at: u64, data: &[u8]) {
        let mut g = self.pages.lock();
        for (i, b) in data.iter().enumerate() {
            let a = at + i as u64;
            g.entry(a / P).or_insert_with(|| alloc::vec![0u8; P as usize].into_boxed_slice())[(a % P) as usize] = *b;
        }
    }
}

impl Default for FakeBar {
    fn default() -> Self {
        FakeBar::new()
    }
}

struct FakeWindow {
    pages: Pages,
    seen: Arc<Seen>,
    start: u64,
    len: u64,
}

impl Drop for FakeWindow {
    fn drop(&mut self) {
        let mut l = self.seen.live.lock();
        if let Some(i) = l.iter().position(|r| r.start == self.start) {
            l.swap_remove(i);
        }
    }
}

impl FakeWindow {
    fn walk(&self, off: u64, n: u64, f: &mut dyn FnMut(&mut BTreeMap<u64, Box<[u8]>>, u64, usize, usize)) -> bool {
        self.seen.deepest.fetch_min(super::depth::stack_at(), Ordering::AcqRel);
        let Some(end) = off.checked_add(n).filter(|&e| e <= self.len) else { return false };
        let mut g = self.pages.lock();
        let (mut at, stop, mut done) = (self.start + off, self.start + end, 0usize);
        while at < stop {
            let k = (P - at % P).min(stop - at) as usize;
            f(&mut g, at, done, k);
            at += k as u64;
            done += k;
        }
        true
    }
}

impl Window for FakeWindow {
    fn read64(&self, off: u64) -> Option<u64> {
        let mut b = [0u8; 8];
        self.read(off, &mut b).then(|| u64::from_le_bytes(b))
    }
    fn write64(&self, off: u64, value: u64) -> bool {
        self.write(off, &value.to_le_bytes())
    }
    fn read(&self, off: u64, out: &mut [u8]) -> bool {
        self.walk(off, out.len() as u64, &mut |g, at, into, k| {
            let dst = &mut out[into..into + k];
            match g.get(&(at / P)) {
                Some(p) => dst.copy_from_slice(&p[(at % P) as usize..(at % P) as usize + k]),
                None => dst.fill(0),
            }
        })
    }
    fn write(&self, off: u64, data: &[u8]) -> bool {
        self.seen.dirty.store(true, Ordering::Release);
        self.walk(off, data.len() as u64, &mut |g, at, into, k| {
            let p = g.entry(at / P).or_insert_with(|| alloc::vec![0u8; P as usize].into_boxed_slice());
            p[(at % P) as usize..(at % P) as usize + k].copy_from_slice(&data[into..into + k]);
        })
    }
    /// Zero over whole pages drops them: 16 GiB of cleared objects cost nothing.
    fn fill(&self, off: u64, len: u64, value: u64) -> bool {
        self.seen.dirty.store(true, Ordering::Release);
        self.seen.deepest.fetch_min(super::depth::stack_at(), Ordering::AcqRel);
        if value == 0 && off.is_multiple_of(P) && len.is_multiple_of(P) && off.checked_add(len).is_some_and(|e| e <= self.len) {
            let first = (self.start + off) / P;
            let mut g = self.pages.lock();
            let keys: Vec<u64> = g.range(first..first + len / P).map(|(k, _)| *k).collect();
            for k in keys {
                g.remove(&k);
            }
            return true;
        }
        (0..len / 8).all(|i| self.write64(off + i * 8, value))
    }
}

impl CarveIo for FakeBar {
    fn map(&self, range: Range<u64>, kind: MemKind) -> Option<Arc<dyn Window>> {
        self.seen.deepest.fetch_min(super::depth::stack_at(), Ordering::AcqRel);
        self.seen.maps.lock().push((range.clone(), kind));
        let mut live = self.seen.live.lock();
        if live.iter().any(|r| r.start < range.end && range.start < r.end) {
            self.seen.alias.store(true, Ordering::Release);
        }
        live.push(range.clone());
        Some(Arc::new(FakeWindow { pages: self.pages.clone(), seen: self.seen.clone(), start: range.start, len: range.end - range.start }))
    }
    fn barrier(&self) {
        self.seen.dirty.store(false, Ordering::Release);
        self.seen.barriers.fetch_add(1, Ordering::AcqRel);
    }
    fn mappable(&self) -> bool {
        true
    }
}

/// The flush, counted.
#[derive(Default)]
pub struct CountingHdp(pub AtomicU64);

impl HdpFlush for CountingHdp {
    fn flush(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}
