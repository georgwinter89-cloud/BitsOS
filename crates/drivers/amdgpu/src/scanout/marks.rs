//! What was written into each buffer since its last `begin` (one packed rectangle per buffer), and the two buffers
//! as display devices whose presents are remembered there.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use devmodel::DevError;
use devmodel::display::{DisplayDevice, Fence, Mode, PixelFormat, VblankEvent};
use gopfb::GopFb;

/// A rectangle packed as x0, y0, x1, y1 by 16 bits (end exclusive; 0 = empty): one atomic per buffer.
pub fn pack(r: (u32, u32, u32, u32)) -> u64 {
    let (x, y, w, h) = r;
    if w == 0 || h == 0 {
        return 0;
    }
    let c = |v: u32| u64::from(v.min(0xFFFF));
    c(x) << 48 | c(y) << 32 | c(x.saturating_add(w)) << 16 | c(y.saturating_add(h))
}

pub fn unpack(v: u64) -> Option<(u32, u32, u32, u32)> {
    let (x0, y0, x1, y1) = ((v >> 48) as u32, (v >> 32 & 0xFFFF) as u32, (v >> 16 & 0xFFFF) as u32, (v & 0xFFFF) as u32);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

fn union(a: u64, b: u64) -> u64 {
    match (unpack(a), unpack(b)) {
        (None, _) => b,
        (_, None) => a,
        (Some(p), Some(q)) => {
            let (x0, y0) = (p.0.min(q.0), p.1.min(q.1));
            let (x1, y1) = ((p.0 + p.2).max(q.0 + q.2), (p.1 + p.3).max(q.1 + q.3));
            pack((x0, y0, x1 - x0, y1 - y0))
        }
    }
}

/// What was written into each buffer since its last `begin`, and writers inside it now.
pub(super) struct Marks {
    pub(super) written: [AtomicU64; 2],
    pub(super) busy: [AtomicU32; 2],
    /// The size shown (GX-4: a mode switch changes it), packed `w << 32 | h`.
    pub(super) size: AtomicU64,
}

impl Marks {
    pub(super) fn size(&self) -> (u32, u32) {
        let v = self.size.load(Ordering::Acquire);
        ((v >> 32) as u32, v as u32)
    }
}

impl Marks {
    fn mark(&self, i: usize, r: (u32, u32, u32, u32)) {
        let p = pack(r);
        if p != 0 {
            let _ = self.written[i].try_update(Ordering::AcqRel, Ordering::Acquire, |v| Some(union(v, p)));
        }
    }
}

/// One scanout buffer as a display device: presents land in its memory and are remembered.
pub struct BufDev {
    pub(super) fb: GopFb,
    pub(super) idx: usize,
    pub(super) marks: Arc<Marks>,
}

impl DisplayDevice for BufDev {
    fn name(&self) -> &str {
        if self.idx == 0 { "dcn.a0" } else { "dcn.a1" }
    }
    fn modes(&self) -> Vec<Mode> {
        self.fb.modes()
    }
    fn current_mode(&self) -> Mode {
        let (width, height) = self.marks.size();
        Mode { width, height, ..self.fb.current_mode() }
    }
    fn format(&self) -> PixelFormat {
        self.fb.format()
    }
    fn present(&self, src: &[u32], stride: u32, damage: (u32, u32, u32, u32)) -> Result<Fence, DevError> {
        self.marks.mark(self.idx, damage);
        self.fb.present(src, stride, damage)
    }
    fn last_vblank(&self) -> VblankEvent {
        self.fb.last_vblank()
    }
}
