//! Wave 50: GFXOFF on the RX 9070 XT as Linux 7.3.1 runs it (`amdgpu_gfx_off_ctrl`, amdgpu_gfx.c:927-989, over
//! `smu_v14_0_gfx_off_control`, smu_v14_0.c:623-647): Linux's request count (`crate::gfxoff::Count`, shared with
//! the 780M) starts at 1; the late stage's power gating drops it (`gfx_v12_0_set_powergating_state` :4132, which
//! on GC 12 writes no register: `gfx_v12_cntl_pg` is a TODO); once it stood at 0 for 100 ms, AllowGfxOff goes out
//! (`amdgpu_device_delay_enable_gfx_off`, amdgpu_device.c:3016-3027). PMFW and the RLC then power the graphics
//! block down whenever it is idle, and a doorbell wakes it (Linux rings its doorbells with no hold, and so does the
//! job half).
//!
//! **No GC register is read or written while GFXOFF is allowed** but under a hold: `hold` counts up and, when the
//! Allow went out, sends DisallowGfxOff first (Linux's `amdgpu_gfx_off_ctrl(adev, false)`, which cancels the delayed
//! work and disallows at once, :954-966); `release` counts down. Who holds: every stage call after the late stage
//! (`livestage`), INFO's register reads (`cardgpu`, Linux's amdgpu_kms.c:911-923), and the IH fault taker for
//! the whole of a fault that reaches GC (`gfxih`: GFXHUB's status and clear, and the CP look, BitsOS's own debug
//! read). Linux reads a fault's status bare (`gmc_v12_0_process_interrupt` gmc_v12_0.c:91-157), but BitsOS has a
//! fault at 0 with every picture (desk-offen, row `faults`), and the Allow can go out between the fault and the IH's pass
//! (row `gfxoff-gc-access`). A Reload sends Disallow first (`livepm`'s Quiesce hook, newest first so before the
//! hooks that halt GC).
//!
//! Every message goes through the thermal taker's gate opened for it (`thermalhw::send_power`) under the card's
//! session lock; only the Reload's hook sends with no lock, the other CPUs parked (CONTRACTS 7a). A refused or
//! unanswered Allow or Disallow ends GFXOFF for the boot (`off`): Allow is not tried again, and an unanswered Allow
//! counts as asleep (it may still take effect).

use super::regs14::Regs14;
use super::thermalhw::{self, Sent};
use crate::gfxoff::Count;
use crate::gpucore::psp::Hw;
use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use drm::fence::FenceCb;
use rdna4_core::thmgate::Power;

/// The card's GFXOFF for the boot (in its session, `latestage::State`; the Reload hook keeps a clone). Linux
/// waits for nothing after DisallowGfxOff's answer on SMU 14.0.2 (`smu_v14_0_gfx_off_control`, the PMFW answers once
/// the block is up), and neither does this; the 780M's 50 ms (`dpm::WAKE_US`) is its own hardware's (row
/// `gfxoff-allow`).
pub struct GfxOff {
    count: Count,
    /// The late stage's power gating ran: the boot's own request was dropped.
    gated: AtomicBool,
    /// AllowGfxOff went out and no Disallow was answered since.
    asleep: AtomicBool,
    /// A message failed: no Allow any more in this boot, why in `why`.
    off: AtomicBool,
    allows: AtomicU64,
    disallows: AtomicU64,
    failures: AtomicU64,
    why: ksync::SpinLock<Option<String>>,
    /// `livepm`'s thread sleeps on it; the release that reaches 0 wakes it for the delay.
    wake: drm::fence::Waiter,
}

/// What `due` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    /// Nothing to do until a release or the late stage changes it.
    Idle,
    /// Look again after this many microseconds.
    AfterUs(u64),
    /// The Allow may go out now (asked again under the session lock).
    Now,
}

impl GfxOff {
    pub fn new() -> GfxOff {
        GfxOff {
            count: Count::new(),
            gated: AtomicBool::new(false),
            asleep: AtomicBool::new(false),
            off: AtomicBool::new(false),
            allows: AtomicU64::new(0),
            disallows: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            why: ksync::SpinLock::named("amdgpu.rdna4.gfxoff_why", None),
            wake: drm::fence::Waiter::default(),
        }
    }

    /// The late stage's `amdgpu_gfx_off_ctrl(adev, true)`: the boot's request dropped at `now`, once.
    pub fn gate(&self, now: u64) {
        if !self.gated.swap(true, Ordering::AcqRel) {
            self.release(now);
        }
    }

    /// Whether GFXOFF may be on now: the block may be powered down, so a GC register needs a hold.
    pub fn asleep(&self) -> bool {
        self.asleep.load(Ordering::SeqCst)
    }

    /// GFXOFF is over for this boot (a message failed).
    pub fn off(&self) -> bool {
        self.off.load(Ordering::Acquire)
    }

    fn fail(&self, what: String) {
        self.failures.fetch_add(1, Ordering::Relaxed);
        self.off.store(true, Ordering::Release);
        klog::event!(Error, "gx", "rdna4.gfxoff.failed", what = what.as_str(); "GFXOFF stays off for the rest of the boot");
        *self.why.lock() = Some(what);
    }

    /// A hold under the session lock, with the card (`hw` reaches the SMU's mailbox): the count up, and
    /// DisallowGfxOff first when the Allow went out. True: the graphics block is awake for the hold's GC accesses;
    /// false: it may be asleep (the Disallow failed), and the caller reads no GC register. Either way the hold is
    /// taken and must be released.
    pub fn hold_locked(&self, hw: &mut dyn Hw, regs: &Regs14) -> bool {
        self.count.hold();
        if !self.asleep() {
            return true;
        }
        match thermalhw::send_power(hw, regs, Power::DisallowGfxOff) {
            Sent::Ok => {
                self.asleep.store(false, Ordering::SeqCst);
                self.disallows.fetch_add(1, Ordering::Relaxed);
                true
            }
            other => {
                self.fail(format!("DisallowGfxOff: {other:?}"));
                false
            }
        }
    }

    /// The count down at `now`; at 0 the worker is woken for the delay.
    pub fn release(&self, now: u64) {
        if self.count.release(now) {
            self.wake.call();
        }
    }

    /// The worker's sleep: until a release reached 0, or `ns`.
    pub fn sleep(&self, ns: u64) {
        self.wake.sleep(ns)
    }

    /// When the Allow is due, at `now`.
    pub fn due(&self, now: u64) -> Due {
        if self.off() || self.asleep() || !self.gated.load(Ordering::Acquire) || self.count.held() {
            return Due::Idle;
        }
        match self.count.left_us(now) {
            0 => Due::Now,
            us => Due::AfterUs(us),
        }
    }

    /// Under the session lock: AllowGfxOff if it is still due. The sleep flag is set before the message (a
    /// Reload between the message and its answer must send Disallow), then the count looked at once more
    /// (`Count::still_free`: a holder that saw the flag clear and skipped the lock).
    pub fn allow_locked(&self, hw: &mut dyn Hw, regs: &Regs14, now: u64) -> Due {
        let due = self.due(now);
        if due != Due::Now {
            return due;
        }
        self.asleep.store(true, Ordering::SeqCst);
        if !self.count.still_free() {
            self.asleep.store(false, Ordering::SeqCst);
            return Due::Idle;
        }
        match thermalhw::send_power(hw, regs, Power::AllowGfxOff) {
            Sent::Ok => {
                self.allows.fetch_add(1, Ordering::Relaxed);
            }
            Sent::Unanswered => self.fail(String::from("AllowGfxOff: no answer (it may still take effect: the block counts as asleep)")),
            other => {
                self.asleep.store(false, Ordering::SeqCst);
                self.fail(format!("AllowGfxOff: {other:?}"));
            }
        }
        Due::Idle
    }

    /// The Reload's way out, with no lock (the other CPUs are parked; `send_power` waits for an answer to what
    /// went out before, as Linux's mailbox does): Disallow when the Allow went out; nothing else. A failed one is
    /// counted and said without waiting (`try_event`): the hooks after it then halt a block that may be asleep.
    pub fn quiesce(&self, hw: &mut dyn Hw, regs: &Regs14) {
        if !self.asleep() {
            return;
        }
        match thermalhw::send_power(hw, regs, Power::DisallowGfxOff) {
            Sent::Ok => {
                self.asleep.store(false, Ordering::SeqCst);
                self.disallows.fetch_add(1, Ordering::Relaxed);
            }
            other => {
                self.failures.fetch_add(1, Ordering::Relaxed);
                self.off.store(true, Ordering::Release);
                klog::try_event!(Error, "gx", "rdna4.gfxoff.quiesce", sent = format!("{other:?}").as_str(); "the Reload's DisallowGfxOff failed: the graphics block may be asleep while it is halted");
            }
        }
    }

    /// The counters for the journal and the `gpu` look.
    pub fn report(&self) -> Report {
        Report {
            requests: self.count.requests(),
            gated: self.gated.load(Ordering::Acquire),
            asleep: self.asleep(),
            off: self.off(),
            allows: self.allows.load(Ordering::Relaxed),
            disallows: self.disallows.load(Ordering::Relaxed),
            failures: self.failures.load(Ordering::Relaxed),
        }
    }

    pub fn describe(&self) -> String {
        let r = self.report();
        let why = self.why.lock().clone().map_or(String::new(), |w| format!(" ({w})"));
        format!("gfxoff: {}{why}; requests {}; allow {}, disallow {}, failed messages {}", r.state(), r.requests, r.allows, r.disallows, r.failures)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub requests: u32,
    pub gated: bool,
    pub asleep: bool,
    pub off: bool,
    pub allows: u64,
    pub disallows: u64,
    pub failures: u64,
}

impl Report {
    /// GFXOFF's state in words, the one naming for the `gpu` look and the journal.
    pub fn state(&self) -> &'static str {
        match (self.gated, self.off, self.asleep) {
            (false, _, _) => "not gated yet (the late stage did not run)",
            (_, true, true) => "off for this boot after a failed message, the block perhaps asleep",
            (_, true, false) => "off for this boot after a failed message",
            (_, false, true) => "allowed",
            (_, false, false) => "held off",
        }
    }
}
