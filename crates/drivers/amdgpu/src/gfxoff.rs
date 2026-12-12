//! Linux's GFXOFF request count, `adev->gfx.gfx_off_req_count` (amdgpu_gfx.c:927-989): it starts at 1 (GFXOFF not
//! allowed, amdgpu_device.c:3887), every user of the graphics block's registers holds it up, and AllowGfxOff goes
//! out only once it stood at 0 for `GFX_OFF_DELAY_ENABLE` (amdgpu_gfx.c:42, the delayed work of :967-972).
//!
//! One count, shared by both cards: the 780M's `dpm` (under its chain's lock) and the RX 9070 XT's
//! `rdna4::gfxoff` (under the card's session lock). What differs between them is how a message reaches the SMU
//! and what the RLC needs besides, not the count; so the count is here and the messages are theirs.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// GFX_OFF_DELAY_ENABLE (amdgpu_gfx.c:42): 100 ms.
pub const DELAY_US: u64 = 100_000;
/// `last_use` when no clock was at hand: the delay starts at the next look.
pub const NO_STAMP: u64 = u64::MAX;

pub struct Count {
    requests: AtomicU32,
    /// The clock of the last release (us, the caller's clock).
    last_use: AtomicU64,
}

impl Default for Count {
    fn default() -> Count {
        Count::new()
    }
}

impl Count {
    /// Linux's start: one request held, nothing released yet.
    pub const fn new() -> Count {
        Count { requests: AtomicU32::new(1), last_use: AtomicU64::new(NO_STAMP) }
    }

    /// `amdgpu_gfx_off_ctrl(adev, false)`'s count up. SeqCst: a holder that then reads the block's sleep flag
    /// without the owner's lock pairs with the Allow's second look at the count (`still_free`).
    pub fn hold(&self) {
        self.requests.fetch_add(1, Ordering::SeqCst);
    }

    /// The count down at `stamp`; true when it reached 0 (the delay starts).
    pub fn release(&self, stamp: u64) -> bool {
        self.last_use.store(stamp, Ordering::Release);
        self.requests.fetch_sub(1, Ordering::AcqRel) == 1
    }

    pub fn requests(&self) -> u32 {
        self.requests.load(Ordering::Acquire)
    }

    pub fn held(&self) -> bool {
        self.requests() > 0
    }

    /// After the sleep flag was set: the count is still 0 (SeqCst, `hold`'s pair).
    pub fn still_free(&self) -> bool {
        self.requests.load(Ordering::SeqCst) == 0
    }

    /// How much of the delay is left at `now` (0: the Allow is due). A release with no stamp starts it now.
    pub fn left_us(&self, now: u64) -> u64 {
        let mut last = self.last_use.load(Ordering::Acquire);
        if last == NO_STAMP {
            self.last_use.store(now, Ordering::Release);
            last = now;
        }
        DELAY_US.saturating_sub(now.saturating_sub(last))
    }
}
