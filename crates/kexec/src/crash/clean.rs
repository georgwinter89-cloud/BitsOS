//! RB-13: before the panic path resets the machine it leaves it as the MCP `reboot` does, as far as panic context
//! allows. On 27.10. (generation 30, `panic=reboot panic_delay=90`) a panic came back in Windows: the FCH watchdog
//! (armed with 30 s, no kicks once the CPUs stop) reset the machine 60 s before the panic's own reset was due, with
//! every xHCI controller still running (the stick busy), and the firmware did not find the stick. The MCP
//! `reboot` parks the CPUs, quiesces every driver (xHCI halted, the watchdog on its grace count) and resets
//! through the FADT register (`cf9_6` in the FCH's reset status).
//!
//! Panic context: the other CPUs are stopped by NMI and may hold locks, the heap is in emergency mode. So no
//! lock is waited for, nothing allocates, every wait is a bounded spin, and each step runs once (a fault inside
//! one re-enters `report`, which goes on to `finish` and the reset without it):
//! 1. `watchdog`, right after the NMI stop: the FCH watchdog counts from the panic delay plus a margin, so the
//!    panic's own reset comes first and the watchdog stays the safety net (fch-wdt's hook);
//! 2. `devices`, after this CPU's backtrace (so its lines sit early in the record, which a 16-CPU report cuts):
//!    every xHCI controller halted, reset (HCRST, CNR clear, bounded) and its bus master off
//!    (`xhci::panic_stop_all`, Linux `xhci_shutdown`), one record line each, and the reset order. The list is
//!    xhci's lock-free panic list (an idle CPU stopped inside the poller holds the driver's list lock for good),
//!    the waits run on `super::clock` (raw TSC at the boot rate, not the clock's sequence lock);
//! 3. `step`: each reset path logged and flushed before it is tried, so the mirror shows the one that reset.
//!
//! Only for `Action::Reboot`: a halt keeps the machine (and its devices) as the panic found it. R-5's halt of a
//! kernel whose own code is wrong is the one halt that runs step 1 too (`halt`): the chip, not that code, ends it.

use super::text::Buf;
use super::Page;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use ksync::OnceRef;

/// What the watchdog hook did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watchdog {
    /// No watchdog chip.
    Absent,
    /// This kernel serves no chip, but one may count: no hook yet (a panic before fch-wdt's Subsys initcall), not
    /// looked for yet (a Reload's new kernel before its Service start, whose kernel before may have left the chip
    /// running, R-6), found but not usable, or the hook's first call broke off.
    Unknown,
    /// The chip is there but not armed: nothing to do.
    NotArmed,
    /// The chip counts from `secs` now, without kicks.
    Grace { secs: u32 },
}

/// fch-wdt's panic hook: arm the chip with this many seconds from now, without kicks. No lock, heap or log.
pub type WatchdogHook = fn(u32) -> Watchdog;

static WATCHDOG_HOOK: OnceRef<WatchdogHook> = OnceRef::new();

/// Installs the watchdog's panic hook (the first call wins).
pub fn set_watchdog_hook(f: &'static WatchdogHook) -> bool {
    WATCHDOG_HOOK.set(f)
}

/// The sound controllers' panic hook (SN-12 change request, INT-W23): `now` the panic clock in ns, `line` one line
/// per controller; returns how many. Only core types, because kexec cannot depend on hda (hda -> amdgpu -> kexec).
/// The installed hook may be terminal (hda keeps its verb locks), so it runs only on the real panic path.
pub type SoundHook = fn(now: &(dyn Fn() -> u64 + Sync), line: &mut dyn FnMut(core::fmt::Arguments<'_>)) -> usize;

static SOUND_HOOK: OnceRef<SoundHook> = OnceRef::new();

/// Installs the sound controllers' panic hook (the first call wins).
pub fn set_sound_hook(f: &'static SoundHook) -> bool {
    SOUND_HOOK.set(f)
}

/// How long the watchdog keeps counting past the panic's own reset (it fires only when that reset failed).
pub const WATCHDOG_MARGIN_S: u64 = 30;
/// The chip's count register is 16 bits of seconds.
const WATCHDOG_MAX_S: u64 = 0xFFFF;

/// The watchdog's count for a reset `delay_s` from now (pure; host-tested).
pub fn watchdog_secs(delay_s: u64) -> u32 {
    delay_s.saturating_add(WATCHDOG_MARGIN_S).min(WATCHDOG_MAX_S) as u32
}

impl super::Action {
    /// The watchdog chip's count for this end of a stop: the kernel's own reset plus the margin, the margin alone
    /// for a halt (the panic report, R-5's halt and a hang's panic all give the chip this; host-tested).
    pub fn chip_grace_s(self) -> u32 {
        watchdog_secs(self.own_reset_s().unwrap_or(0))
    }
}

/// The watchdog step's answer, kept for later calls: 0 not asked, `ASKING` while the first call runs, else
/// `encode`d.
static WATCHDOG: AtomicU64 = AtomicU64::new(0);
const ASKING: u64 = 1;
static DEVICES_DONE: AtomicBool = AtomicBool::new(false);

fn encode(w: Watchdog) -> u64 {
    match w {
        Watchdog::Absent => 2,
        Watchdog::Unknown => 3,
        Watchdog::NotArmed => 4,
        Watchdog::Grace { secs } => 5 | (secs as u64) << 8,
    }
}

fn decode(v: u64) -> Watchdog {
    match v & 0xFF {
        2 => Watchdog::Absent,
        4 => Watchdog::NotArmed,
        5 => Watchdog::Grace { secs: (v >> 8) as u32 },
        // 3, or `ASKING`: the first call broke off inside the hook (a fault re-entered the report), so what the
        // chip does is not known.
        _ => Watchdog::Unknown,
    }
}

/// The record's watchdog line for what the chip does, `own_reset_s` of the stop's `Action` (pure; host-tested).
pub(crate) fn watchdog_line(w: Watchdog, own_reset_s: Option<u64>) -> Buf<120> {
    let mut l = Buf::new();
    match (w, own_reset_s) {
        (Watchdog::Grace { secs }, Some(delay_s)) => l.put(format_args!("watchdog: counts from {secs} s, the panic resets after {delay_s} s")),
        (Watchdog::Grace { secs }, None) => l.put(format_args!("watchdog: counts from {secs} s, it restarts the halted machine")),
        (Watchdog::NotArmed, _) => l.put(format_args!("watchdog: not armed")),
        (Watchdog::Unknown, _) => l.put(format_args!("watchdog: none served here; a chip left running may still count")),
        (Watchdog::Absent, _) => l.put(format_args!("watchdog: none")),
    }
    l
}

/// Step 1: the watchdog on the stop's grace (`Action::chip_grace_s`: the panic's delay plus the margin; for a halt,
/// where the chip is what restarts the machine, the margin alone). What the chip does now is returned, so the halt
/// can say which of the two ends it. The hook runs once; a later call returns the first call's answer and changes
/// nothing.
pub(super) fn watchdog(a: super::Action, page: Option<&mut Page>) -> Watchdog {
    if let Err(v) = WATCHDOG.compare_exchange(0, ASKING, Ordering::AcqRel, Ordering::Acquire) {
        return decode(v);
    }
    let (secs, own_reset_s) = (a.chip_grace_s(), a.own_reset_s());
    // Without the hook nothing has looked for a chip yet: one may count all the same.
    let w = WATCHDOG_HOOK.get().map_or(Watchdog::Unknown, |f| f(secs));
    WATCHDOG.store(encode(w), Ordering::Release);
    match (w, own_reset_s) {
        (Watchdog::Grace { secs }, Some(delay_s)) => {
            klog::try_event!(Error, "crash", "watchdog.grace", count_s = secs, reset_in_s = delay_s;
                "the FCH watchdog counts from {secs} s without kicks: the panic's own reset comes first");
        }
        (Watchdog::Grace { secs }, None) => {
            klog::try_event!(Error, "crash", "watchdog.grace", count_s = secs, halt = true;
                "the FCH watchdog counts from {secs} s without kicks: it restarts the halted machine");
        }
        (Watchdog::NotArmed, _) => {
            klog::try_event!(Error, "crash", "watchdog.not_armed");
        }
        (Watchdog::Unknown, _) => {
            klog::try_event!(Warn, "crash", "watchdog.unknown";
                "this kernel serves no watchdog chip (not looked for yet, or not usable): one left running may still count");
        }
        (Watchdog::Absent, _) => {}
    }
    if let Some(p) = page {
        p.line(watchdog_line(w, own_reset_s).as_str());
    }
    klog::flush_emergency();
    w
}

/// Step 2: every xHCI controller halted and reset, bus master off; the reset order.
pub(super) fn devices(mut page: Option<&mut Page>) {
    if DEVICES_DONE.swap(true, Ordering::AcqRel) {
        return;
    }
    let n = xhci::panic_stop_all(&super::clock, &mut |name, r| {
        let us = r.ns / 1000;
        klog::try_event!(Error, "crash", "xhci.stopped", ctrl = name, halted = r.halted, reset = r.reset, ready = r.ready,
            gone = r.gone, us = us);
        let mut l = Buf::<120>::new();
        let _ = write!(l, "{name}: halted={} reset={} ready={} gone={} us={us}", r.halted, r.reset, r.ready, r.gone);
        if let Some(p) = page.as_deref_mut() {
            p.line(l.as_str());
        }
    });
    if n == 0 {
        if let Some(p) = page.as_deref_mut() {
            p.line("xhci: no controller");
        }
    }
    // SN-12: the sound controllers' streams stopped and codecs shut down (HDMI audio flooded a reset otherwise).
    let n = SOUND_HOOK.get().map_or(0, |f| {
        f(&super::clock, &mut |args| {
            let mut l = Buf::<160>::new();
            let _ = l.write_fmt(args);
            klog::try_event!(Error, "crash", "sound.stopped"; "{}", l.as_str());
            if let Some(p) = page.as_deref_mut() {
                p.line(l.as_str());
            }
        })
    });
    if n == 0 {
        if let Some(p) = page.as_deref_mut() {
            p.line("sound: no controller");
        }
    }
    let mut order = Buf::<160>::new();
    let _ = write!(order, "reset: ");
    super::describe_reset(&mut order);
    klog::try_event!(Error, "crash", "reset.order"; "{}", order.as_str());
    if let Some(p) = page {
        p.line(order.as_str());
    }
    klog::flush_emergency();
}

/// Step 3: one reset path, logged and flushed before it is tried.
pub(super) fn step(n: usize, method: &str) {
    klog::try_event!(Error, "crash", "reset.step", n = n, method = method);
    klog::flush_emergency();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A later call of the watchdog step returns the first call's answer (never "no chip" for a chip that counts),
    /// and a first call that broke off reads as unknown.
    #[test]
    fn the_watchdog_steps_answer_is_kept_for_later_calls() {
        for w in [Watchdog::Absent, Watchdog::Unknown, Watchdog::NotArmed, Watchdog::Grace { secs: 1 }, Watchdog::Grace { secs: 0xFFFF }] {
            assert_eq!(decode(encode(w)), w);
            assert!(encode(w) > ASKING);
        }
        assert_eq!(decode(ASKING), Watchdog::Unknown);
    }
}
