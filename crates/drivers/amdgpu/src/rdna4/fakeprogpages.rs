//! The memory of programs' GEM objects as the fake card reaches it. The model keeps VRAM and the system pages the
//! chain took in stores of its own; a program's objects live elsewhere, so a rig made for programs routes the
//! model's accesses to the objects' own memory, which the model holds by a weak reference only, until the object
//! goes. So every access, the kernel's (the wipe, the proof's CPU view), the program's (its mapping) and the fake
//! engines' (an IB's dwords, a packet's target), reaches one copy of the bytes.
//!
//! - VRAM (`ProgPages`): the fake's BAR0 has made-up addresses, so a program cannot map the model's VRAM as it maps
//!   the card's BAR0; each VRAM object gets RAM pages of its own (`hw::heap::CarveIo::object_pages`), the object's
//!   VRAM from then on.
//! - System pages (`SysPages`): a GTT object's pages are real frames the model's made-up system memory does not
//!   hold; the card's backend tells the io of each (`CarveIo::system_object`), and the model reaches each page
//!   through the object (`Exporter::read`, `write`), never by its physical address.
//!
//! An access the object refuses cannot happen while each route lies inside its object, so it is a fault of the rig:
//! a read gives zeros, and both count in the caller's `refused`, which `gx.rdna4.ms.down` reads.

use crate::bo::PAGE;
use crate::hw::heap::Window;
use alloc::collections::BTreeMap;
use alloc::sync::{Arc, Weak};
use core::sync::atomic::{AtomicU64, Ordering};
use drm::dma_buf::Exporter;

/// The bytes of an object, a VRAM object's pages or a GTT object.
trait Bytes {
    fn get(&self, off: u64, out: &mut [u8]) -> bool;
    fn put(&self, off: u64, data: &[u8]) -> bool;
}

impl Bytes for dyn Window {
    fn get(&self, off: u64, out: &mut [u8]) -> bool {
        self.read(off, out)
    }
    fn put(&self, off: u64, data: &[u8]) -> bool {
        self.write(off, data)
    }
}

impl Bytes for dyn Exporter {
    fn get(&self, off: u64, out: &mut [u8]) -> bool {
        self.read(off, out)
    }
    fn put(&self, off: u64, data: &[u8]) -> bool {
        self.write(off, data)
    }
}

/// `out` from offset `at` of a page that `found` routes; false: the page is the model's own.
fn read_via<T: Bytes + ?Sized>(found: Option<(Arc<T>, u64)>, at: u64, out: &mut [u8], refused: &AtomicU64) -> bool {
    let Some((m, base)) = found else { return false };
    if !m.get(base + at, out) {
        out.fill(0);
        refused.fetch_add(out.len() as u64, Ordering::Relaxed);
    }
    true
}

/// `data` to offset `at` of a page that `found` routes; false: the page is the model's own.
fn write_via<T: Bytes + ?Sized>(found: Option<(Arc<T>, u64)>, at: u64, data: &[u8], refused: &AtomicU64) -> bool {
    let Some((m, base)) = found else { return false };
    if !m.put(base + at, data) {
        refused.fetch_add(data.len() as u64, Ordering::Relaxed);
    }
    true
}

/// VRAM pages (by page number) that live in a program-visible object.
#[derive(Default)]
pub struct ProgPages {
    /// First page -> (end page, the object's memory).
    routes: BTreeMap<u64, (u64, Weak<dyn Window>)>,
}

impl ProgPages {
    /// The object's memory for VRAM pages `first..end`; what was routed over any of them before goes (an object
    /// that went and whose range the heap gave out again).
    pub fn route(&mut self, first: u64, end: u64, mem: &Arc<dyn Window>) {
        let over: alloc::vec::Vec<u64> = self.routes.range(..end).filter(|(_, (e, _))| *e > first).map(|(s, _)| *s).collect();
        for s in over {
            self.routes.remove(&s);
        }
        self.routes.insert(first, (end, Arc::downgrade(mem)));
    }

    /// The memory VRAM page `page` lives in and the byte offset of that page in it; `None`: the model's own.
    /// A route whose object went is no route.
    fn find(&self, page: u64) -> Option<(Arc<dyn Window>, u64)> {
        let (s, (e, w)) = self.routes.range(..=page).next_back()?;
        (page < *e).then(|| w.upgrade().map(|m| (m, (page - s) * PAGE))).flatten()
    }

    /// Bytes `at..` of VRAM page `page` (inside the page) through its object; false: the model's own page.
    pub fn read(&self, page: u64, at: u64, out: &mut [u8], refused: &AtomicU64) -> bool {
        read_via(self.find(page), at, out, refused)
    }

    pub fn write(&self, page: u64, at: u64, data: &[u8], refused: &AtomicU64) -> bool {
        write_via(self.find(page), at, data, refused)
    }
}

/// System pages (by physical page number) that belong to a program-visible GTT object.
#[derive(Default)]
pub struct SysPages {
    /// Physical page -> (the object, its page).
    routes: BTreeMap<u64, (Weak<dyn Exporter>, u64)>,
}

impl SysPages {
    /// Every page of `mem` (`phys`: its pages' physical addresses, in order) reaches the object from now on (a page
    /// an object that went had is the new one's).
    pub fn route(&mut self, mem: &Arc<dyn Exporter>, phys: &[u64]) {
        let w = Arc::downgrade(mem);
        for (k, p) in phys.iter().enumerate() {
            self.routes.insert(p / PAGE, (w.clone(), k as u64));
        }
    }

    /// The object physical page `page` belongs to and the byte offset of that page in it.
    fn find(&self, page: u64) -> Option<(Arc<dyn Exporter>, u64)> {
        let (w, k) = self.routes.get(&page)?;
        w.upgrade().map(|m| (m, k * PAGE))
    }

    /// Bytes `at..` of physical page `page` (inside the page) through its object; false: not a program's page.
    pub fn read(&self, page: u64, at: u64, out: &mut [u8], refused: &AtomicU64) -> bool {
        read_via(self.find(page), at, out, refused)
    }

    pub fn write(&self, page: u64, at: u64, data: &[u8], refused: &AtomicU64) -> bool {
        write_via(self.find(page), at, data, refused)
    }
}
