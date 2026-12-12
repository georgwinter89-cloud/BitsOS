//! Wave 58 (DI): the idle path's state as the flip's callers, its thread, the hang and the Reload share it: the core
//! (`dcnidle::Core`) and its bus behind one sleeping lock, Linux's `dc_lock` (the ISM's transitions) and
//! `dm.dmub_lock` (a command and its wait) in one, since every command here comes from an ISM transition. A holder
//! waits at most one command (Linux's 100 ms bound) under it and never sleeps.
//!
//! - `busy` (a commit, a direct flip): EXIT first, the disallow sent and waited for before the call writes a display
//!   register (`dc_allow_idle_optimizations(false)` before a commit, Linux's vblank enable); its drop wakes the thread.
//!   After a stop that left the CAB maybe on, the first exit sends the disallow once more (`Core::settle`).
//! - `busy_try` (a present into the shown buffer, which the panic path reaches too): the lock tried without sleeping,
//!   bounded by the same 100 ms; when it stays busy the present goes on unguarded and is counted (row `idle-cpu-writes`).
//!   A `Busy`'s drop takes no lock (the calls inside are an atomic count beside the lock), so neither does a present.
//! - `tick` (the thread): ENTER once nothing is inside and the last flip landed, then the deadlines.
//! - `leave` (the hang, before the picture is given back): EXIT, then the path stops for the boot; a CAB that may be
//!   on from an earlier fault gets the disallow once more, one whose disallow failed in this very call does not
//!   (one wait of Linux's bound per call).
//! - `quiesce` (Reload, interrupts off, other CPUs parked): the lock tried; the disallow whenever the CAB may be on,
//!   stopped or not; a holder parked mid-command leaves the ring to the card's pointers, read first, and the
//!   disallow goes out at them (`Ring::settled_at`). No log but `try_event`.

use super::dcnidle::{Cab, Core, Counts};
use super::dcnism::Event;
use super::dmubinbox::{MAX_WAIT_US, Ring};
use super::idleio::Bus;
use super::runhw::RegIo;
use super::vramio::Vram;
use alloc::format;
use alloc::string::String;
use core::ops::Deref;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use drm::fence::FenceCb;

pub struct Idle<R, V> {
    inner: ksync::Mutex<(Core, Bus<R, V>)>,
    wake: drm::fence::Waiter,
    /// Calls inside that touch the display (a commit, a present into the shown buffer): raised under the lock, so
    /// the thread's look sees it, and lowered without it, so a drop never waits.
    active: AtomicU32,
    /// Presents that found the lock busy for the whole bound (no lock to count them under).
    unguarded: AtomicU64,
}

/// One call inside that touches the display; its drop lets the thread look again.
pub struct Busy<'a, R, V>(Option<&'a Idle<R, V>>);

impl<R, V> Drop for Busy<'_, R, V> {
    fn drop(&mut self) {
        if let Some(i) = self.0.take() {
            i.active.fetch_sub(1, Ordering::AcqRel);
            i.wake.call();
        }
    }
}

/// What the journal says of the path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub state: &'static str,
    pub cab: Cab,
    pub ways: u32,
    pub fits: bool,
    pub counts: Counts,
    pub sent: u64,
    /// Accesses the bus refused (0 expected).
    pub refused: u32,
    pub stopped: Option<String>,
}

impl Report {
    /// What the journal's fields do not carry (they carry the state, the CAB, its ways, the counts of allows,
    /// disallows and unguarded presents).
    pub fn text(&self) -> String {
        format!(
            "dcn idle: {}; idle entered {}, commands {}, longest wait {} reads, refused accesses {}{}",
            if self.fits { "the picture fits in the CAB" } else { "the picture does not fit in the CAB" },
            self.counts.idles,
            self.sent,
            self.counts.reads_max,
            self.refused,
            self.stopped.as_ref().map_or(String::new(), |w| format!("; stopped: {w}")),
        )
    }
}

impl<R: Deref<Target: RegIo>, V: Deref<Target: Vram>> Idle<R, V> {
    pub fn new(core: Core, bus: Bus<R, V>) -> Idle<R, V> {
        Idle { inner: ksync::Mutex::named("amdgpu.rdna4.idle", (core, bus)), wake: drm::fence::Waiter::default(), active: AtomicU32::new(0), unguarded: AtomicU64::new(0) }
    }

    /// EXIT under the lock (after a stop: the disallow once more if the CAB may be on); the lines are said after it
    /// (the guard `g` is given back first).
    fn exit_and_count<'a>(&'a self, mut g: ksync::MutexGuard<'_, (Core, Bus<R, V>)>, now: u64) -> Busy<'a, R, V> {
        let (core, bus) = &mut *g;
        let busy = if core.stopped.is_some() {
            core.settle(bus, false);
            Busy(None)
        } else {
            core.event(bus, Event::ExitIdleRequested, now);
            self.active.fetch_add(1, Ordering::AcqRel);
            Busy(Some(self))
        };
        let notes = core.notes();
        drop(g);
        notes.say();
        busy
    }

    /// A commit or a direct flip at `now` (thread context).
    pub fn busy(&self, now: u64) -> Busy<'_, R, V> {
        self.exit_and_count(self.inner.lock(), now)
    }

    /// A present into the shown buffer at `now` (any context): never sleeps.
    pub fn busy_try(&self, now: u64) -> Busy<'_, R, V> {
        for _ in 0..MAX_WAIT_US {
            if let Some(g) = self.inner.try_lock() {
                return self.exit_and_count(g, now);
            }
            core::hint::spin_loop();
            time::delay_us(1);
        }
        self.unguarded.fetch_add(1, Ordering::Relaxed);
        Busy(None)
    }

    /// The thread's look at `now`; `settled` says (under the lock) that the last flip landed and none is ordered
    /// since. None once the path stopped; else the next deadline.
    pub fn tick(&self, now: u64, settled: impl FnOnce() -> bool) -> Option<Option<u64>> {
        let mut g = self.inner.lock();
        let (core, bus) = &mut *g;
        if core.stopped.is_some() {
            return None;
        }
        let settled = settled();
        let at = core.tick(bus, now, self.active.load(Ordering::Acquire) == 0, settled);
        let next = core.stopped.is_none().then_some(at);
        let notes = core.notes();
        drop(g);
        notes.say();
        next
    }

    /// The thread's sleep: until a call inside left, or `ns`.
    pub fn sleep(&self, ns: u64) {
        self.wake.sleep(ns)
    }

    /// The hang (thread context, the flip's door shut and its calls gone): idle left as before a commit, then no
    /// more idle in this boot. Err: what could not be sent (the picture is given back anyway).
    pub fn leave(&self, now: u64, why: &str) -> Result<(), String> {
        let mut g = self.inner.lock();
        let (core, bus) = &mut *g;
        let was = core.stopped.is_some();
        core.event(bus, Event::ExitIdleRequested, now);
        let fault = core.stopped.clone();
        // A disallow that failed just now is not sent again at once: the DMUB did not move within Linux's bound, so
        // the hang gives the picture back after one wait, not two (the Reload tries again).
        let failed_now = !was && fault.is_some();
        core.stop(String::from(why));
        if !failed_now {
            core.settle(bus, true);
        }
        let r = match (core.cab, fault) {
            (Cab::Off, _) => Ok(()),
            (c, w) => Err(format!("the CAB is {} ({})", c.name(), w.as_deref().unwrap_or("the disallow was not taken"))),
        };
        let notes = core.notes();
        drop(g);
        notes.say();
        r
    }

    /// The Reload: the disallow if the CAB may be on, stopped or not, with no lock waited for and nothing logged but
    /// `try_event`.
    pub fn quiesce(&self, spare: &mut Bus<R, V>) {
        let failed = |fault: &str, why: &str| {
            klog::try_event!(Error, "gx", "rdna4.dmub.idle_quiesce", fault = fault; "{why}");
        };
        let got = (0..1 << 16).find_map(|_| {
            let g = self.inner.try_lock();
            if g.is_none() {
                core::hint::spin_loop();
            }
            g
        });
        match got {
            Some(mut g) => {
                let (core, bus) = &mut *g;
                core.stopped.get_or_insert_with(|| String::from("the Reload"));
                core.settle(bus, true);
                if core.cab != Cab::Off {
                    failed(core.cab.name(), "the Reload's CAB disallow was not taken");
                }
            }
            // A holder parked mid-command: the card's pointers are the truth; the disallow goes out at them.
            None => match spare.wptr().map(|w| Ring::settled_at(spare, w)) {
                Some(Ok(mut ring)) => {
                    if let Err(f) = ring.run(spare, &super::dcnidle::off()) {
                        failed(f.text().as_str(), "the Reload's CAB disallow failed");
                    }
                }
                Some(Err(f)) => failed(f.text().as_str(), "the Reload found the DMUB mid-command"),
                None => failed("DMCUB_INBOX1_WPTR did not read", "the Reload's CAB disallow did not go out"),
            },
        }
    }

    /// The journal's look (never waits: None while a command runs).
    pub fn report(&self) -> Option<Report> {
        let g = self.inner.try_lock()?;
        let c = &g.0;
        let mut counts = c.counts;
        counts.unguarded = self.unguarded.load(Ordering::Relaxed);
        Some(Report { state: c.ism.state.name(), cab: c.cab, ways: c.plan.ways, fits: c.plan.fits(), counts, sent: c.ring.submitted, refused: g.1.refused(), stopped: c.stopped.clone() })
    }
}
