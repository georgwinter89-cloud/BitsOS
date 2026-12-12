//! Wave 45, item RT: Georg's rule for a hang of the card (DECISIONS 20.11.2026): the picture is gone, the log says
//! why in one plain line, and the PC needs a restart; nothing tries to recover. One flag per card, kept by its
//! owner (`owner::Owner::hang`); the job half (wave 46) raises it when a job times out, where Linux would run
//! `amdgpu_job_timedout` (amdgpu_job.c:88) and `amdgpu_device_gpu_recover` (amdgpu_device.c:5705).
//!
//! Unlike Linux's `amdgpu_device_halt` (amdgpu_device.c:6567-6600) nothing is switched off: the IH stays on, so the
//! thermal taker still hears the card, which is the PC's protection from heat while it runs on with a hung card.
//!
//! Wave 47 (BW): `lost` is raised on the job thread under the job half's locks, so it only wakes whoever waits in
//! `wait_lost` (`cardhang`'s thread, which shows the console's line and gives the flip up outside those locks).

use core::sync::atomic::{AtomicBool, Ordering};

/// The text console's line once the card hung.
pub const CONSOLE_LINE: &str = "Die Grafikkarte hängt: das Bild ist weg. Bitte den PC neu starten.";
/// The boot answer's line once the card hung.
pub const ANSWER_LINE: &str = "boot: the card hung after its start: the picture is gone, nothing recovers it, the PC needs a restart";

#[derive(Default)]
pub struct Hang {
    lost: AtomicBool,
    /// Whoever waits for the hang (`wait_lost`).
    waiters: ksync::WaitQueue,
}

impl core::fmt::Debug for Hang {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Hang").field("lost", &self.is_lost()).finish()
    }
}

impl Hang {
    pub const fn new() -> Hang {
        Hang { lost: AtomicBool::new(false), waiters: ksync::WaitQueue::new() }
    }

    /// The card hung (`why`, plain words). True the first time: only then is it logged.
    pub fn lost(&self, card: usize, why: &str) -> bool {
        if self.lost.swap(true, Ordering::AcqRel) {
            return false;
        }
        klog::event!(Error, "gx", "rdna4.lost", card = card, why = why; "the card hung: the picture is gone, nothing recovers it, the PC needs a restart");
        self.waiters.wake_all();
        true
    }

    /// Sleeps until the card hung (thread context).
    pub fn wait_lost(&self) {
        self.waiters.wait_until(|| self.is_lost());
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }
}
