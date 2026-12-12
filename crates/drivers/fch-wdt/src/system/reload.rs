//! The watchdog around a Reload, a reboot and a panic: the Quiesce (a Reload holds the chip, a reboot leaves it on
//! its grace count), the failed jump, the panic hook, and R-6's early serve in the next kernel.
//!
//! R-6 (Georg 05.12.): the chip runs through a Reload's jump. The Reload's Quiesce holds it (no kicks; each crumb
//! after it counts from its own time), the last crumb is `reload_jump` (its code is 359 at the fixed base,
//! `crumb::code`), and nothing stops the chip after it. The Quiesce hands on a driver note naming the chip
//! (`ChipNote`, tag "WDOG"); the next kernel serves the chip from `fch-wdt.early`, a Subsys initcall that runs
//! before `kexec.handover` (R-5's copy check and halt), before the init levels' slow parts and before the PCI
//! scan (ktest `rb.wdt.early_order`). So the jump crumb's count bounds the time from the jump to the first serve
//! (the stub's copy and the new kernel's start up to its Subsys level, about a second), and from the first serve
//! on `watchdog_timeout` with the liveness rule bounds every stall. Without the crumb range (`watchdog_timeout` or
//! `watchdog_grace` above 240 s) each crumb writes the longer of the two instead (`crumb::count`, at least 241 s),
//! and that count is the bound. A new kernel that halts (R-5) or hangs before its first serve is reset after the
//! rest of that count, after it within the timeout or the halt's grace. A new kernel of an older generation (no
//! early serve) arms the chip at its Service start, at most `SCAN_WAIT_NS` (120 s) after the start of the wait for
//! the PCI scan, also inside that count. Without the note (a firmware start, a reboot, QEMU, the Gaming-PC, a
//! Reload from a kernel before R-6, which stopped the chip) nothing happens early; the panic hook is installed
//! early in every kernel, so a stop before the Service start says a chip may count where `early` found the FCH at
//! 00:14.0, and none where it did not (`unserved`).

use super::*;

/// The driver-note tag of the chip a Reload leaves running.
pub(crate) const NOTE_TAG: u32 = u32::from_le_bytes(*b"WDOG");

/// The chip as the kernel before found it (its start's PCI check, `find_fch`), handed on so that the next kernel
/// serves it before its own PCI scan, at the window it maps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChipNote {
    pub vendor: u16,
    pub device: u16,
    pub revision: u8,
    pub mmio: u64,
}

impl ChipNote {
    pub const LEN: usize = 13;

    /// The function the start found, at this kernel's window.
    pub fn new(vendor: u16, device: u16, revision: u8) -> ChipNote {
        ChipNote { vendor, device, revision, mmio: regs::ACPI_MMIO }
    }

    pub fn encode(&self) -> [u8; Self::LEN] {
        let mut b = [0u8; Self::LEN];
        b[0..2].copy_from_slice(&self.vendor.to_le_bytes());
        b[2..4].copy_from_slice(&self.device.to_le_bytes());
        b[4] = self.revision;
        b[5..13].copy_from_slice(&self.mmio.to_le_bytes());
        b
    }

    /// `None` for anything but `LEN` bytes.
    pub fn parse(b: &[u8]) -> Option<ChipNote> {
        let b: &[u8; Self::LEN] = b.try_into().ok()?;
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let mut m = [0u8; 8];
        m.copy_from_slice(&b[5..13]);
        Some(ChipNote { vendor: u16_at(0), device: u16_at(2), revision: b[4], mmio: u64::from_le_bytes(m) })
    }

    /// The start's PCI check (`find_fch`) on the facts the kernel before read, and the window this kernel maps.
    pub fn usable(&self) -> bool {
        is_fch(self.vendor, self.device, self.revision) && self.mmio == regs::ACPI_MMIO
    }

    /// As the start names a chip it found (`find_fch` looks at 00:14.0 only).
    pub fn text(&self) -> String {
        format!("00:14.0 {:04x}:{:04x} rev {:#x}", self.vendor, self.device, self.revision)
    }
}

/// The chip this kernel serves (found by its start, or named by the note of the kernel before).
pub(super) static CHIP: Once<ChipNote> = Once::new();
/// R-6: this kernel served the chip from `fch-wdt.early` (the Reload's note), not from its Service start.
static EARLY: AtomicBool = AtomicBool::new(false);
/// The note of a Reload's Quiesce: 0 none written, 1 handed on, 2 refused (no crash page, no free slot).
static NOTE: AtomicU8 = AtomicU8::new(0);

/// Without the note, what `early` found at 00:14.0: 0 not looked, 1 no FCH there, 2 the FCH (`unserved`).
static LOOKED: AtomicU8 = AtomicU8::new(0);

/// R-6: whether this kernel serves the chip since its Subsys level.
pub(crate) fn served_early() -> bool {
    EARLY.load(Ordering::Acquire)
}

kreg::initcall!(kreg::Level::Subsys, "fch-wdt.early", early);
/// R-6: the next kernel's first serve of the chip a Reload left running: only with the note of the kernel before,
/// which found the chip on this machine in this boot (the note's checksum holds the boot id). The chip is read
/// before anything is written (`first_look`: the jump's crumb, still counting down), then armed with the
/// timeout, kicked by the hrtimer and judged as at a Service start (`boot_with`).
fn early() -> Result<(), &'static str> {
    // The panic hook from here on in every kernel, before `kexec.handover` can halt (R-5): a stop before the
    // Service start then says that a chip may count which this kernel does not serve (`panic_grace`).
    static PANIC: kexec::crash::WatchdogHook = panic_grace;
    if !kexec::crash::set_watchdog_hook(&PANIC) {
        klog::event!(Warn, "watchdog", "panic_hook.taken"; "another watchdog panic hook is installed: a panic does not put this chip on its grace");
    }
    let Some(bytes) = kexec::crash::note_from_last(NOTE_TAG) else {
        // No note (none handed on, or none to hand on). With the FCH on this machine its chip may still count from a
        // Reload's jump until the Service start serves it, so a stop before that says so; without it, there is none.
        LOOKED.store(if fch_at_cf8() { 2 } else { 1 }, Ordering::Release);
        return Ok(());
    };
    let Some(chip) = ChipNote::parse(&bytes).filter(ChipNote::usable) else {
        klog::event!(Warn, "watchdog", "early.note_refused", bytes = bytes.len();
            "the Reload's chip note names no FCH watchdog at this kernel's window: the Service start looks for the chip");
        return Ok(());
    };
    set_state(State::Starting);
    let cfg = take_config();
    CHIP.get_or_init(|| chip);
    FOUND.get_or_init(|| format!("{} (found by the kernel before this Reload)", chip.text()));
    klog::event!(Info, "watchdog", "early", chip = chip.text().as_str(); "the Reload left the chip running: served from the Subsys level on");
    if let Some(r) = map_window() {
        EARLY.store(true, Ordering::Release);
        boot_with(r, cfg);
    }
    Ok(())
}

/// Whether 00:14.0 is the FCH, read through 0xCF8 (the configuration access that works before the PCI scan).
fn fch_at_cf8() -> bool {
    use pci::ConfigAccess;
    let at = pci::Loc::new(0, 0, 0x14, 0);
    let id = pci::access::PortCf8.read32(at, 0);
    is_fch(id as u16, (id >> 16) as u16, pci::access::PortCf8.read32(at, 8) as u8)
}

struct WdtQuiesce;

impl devmodel::Quiesce for WdtQuiesce {
    fn name(&self) -> &str {
        "fch-wdt"
    }
    /// No lock, no log (the Reload path runs it with interrupts off and the other CPUs parked).
    fn quiesce(&self) {
        if kexec::tool::reload_jumping() {
            quiesce_for_jump();
        } else {
            quiesce_for_reboot();
        }
    }
}

/// Registers the Quiesce, places it last and installs kexec's failed-jump hook (once, from `go`; the panic hook
/// comes from `early`).
pub(super) fn register() {
    devmodel::register_quiesce(Arc::new(WdtQuiesce));
    // RB-16: last of all (its grace covers everything before the reset), after the mirror's transport.
    devmodel::set_place("fch-wdt", devmodel::Place::Final);
    static HOOK: fn() = after_failed_jump;
    kexec::tool::set_jump_failed_hook(&HOOK);
}

/// RB-17, R-6: a Reload's quiesce. The chip is held (no kicks, still counting) instead of stopped: a stopped chip
/// keeps the count it stopped with, so the crumbs after this one (`reload_sweep`, `reload_jump`) would not reach the
/// next start, and it runs on through the jump (R-6) under the note that tells the next kernel to serve it early.
/// A hang between here and the jump is reset by the crumbs' own counts (minutes). Returns the state it left. No
/// lock, no log, no heap.
pub fn quiesce_for_jump() -> State {
    QUIESCED.store(true, Ordering::Release);
    let Some(d) = SYSTEM.get() else { return state() };
    if !d.armed() && state() != State::Armed {
        return state();
    }
    if d.hold() {
        set_state(State::Grace);
        if let Some(n) = CHIP.get() {
            NOTE.store(if kexec::crash::hand_on_note(NOTE_TAG, &n.encode()) { 1 } else { 2 }, Ordering::Release);
        }
    } else {
        d.stop();
        set_state(State::Stopped);
    }
    state()
}

/// A reboot's (or power-off's) quiesce: the chip keeps running on the grace count without kicks, a safety net while
/// the machine resets and the next kernel boots. Returns the state it left. No lock, no log.
pub fn quiesce_for_reboot() -> State {
    QUIESCED.store(true, Ordering::Release);
    let Some(d) = SYSTEM.get() else { return state() };
    let grace = CONFIG.get().map_or(config::DEFAULT_GRACE_S, |c| c.grace_s);
    if !d.armed() && state() != State::Armed {
        return state();
    }
    if d.grace(grace) {
        set_state(State::Grace);
    } else {
        set_state(State::Stopped);
    }
    state()
}

/// kexec's hook after a failed jump: devices quiesced, other CPUs halted. Armed without kicks so the reset
/// brings the machine back. No lock (try_event only).
pub(crate) fn after_failed_jump() {
    let Some(d) = SYSTEM.get() else { return };
    if d.arm_unkicked().is_ok() {
        set_state(State::Grace);
        let note = match NOTE.load(Ordering::Acquire) {
            0 => "none",
            1 => "handed on",
            _ => "refused",
        };
        klog::try_event!(Error, "watchdog", "rearmed", timeout_s = d.timeout_s(), chip_note = note;
            "the Reload failed after the quiesce: the watchdog resets the machine");
    }
}

/// kexec's panic hook (RB-13): the chip counts from `secs` without kicks (the CPUs are stopped), so the panic's
/// own reset, due earlier, comes first and the watchdog resets only if that one fails. Before RB-13 the 30 s
/// timeout ran out during a 90 s `panic_delay` (27.10.). No lock (the dog's exclusive flag is tried), no heap,
/// no log (the panic path logs the answer).
pub(crate) fn panic_grace(secs: u32) -> kexec::crash::Watchdog {
    let Some(d) = SYSTEM.get() else {
        let fch = match LOOKED.load(Ordering::Acquire) {
            0 => None,
            v => Some(v == 2),
        };
        return unserved(state(), fch);
    };
    if !d.armed() && state() != State::Armed {
        return kexec::crash::Watchdog::NotArmed;
    }
    let secs = secs.clamp(1, regs::MAX_SECONDS);
    QUIESCED.store(true, Ordering::Release);
    // RB-13 fixer: only a running chip that took the count is reported as counting (the record must not claim a
    // safety net a stopped chip does not give).
    if !d.grace(secs) {
        set_state(State::Stopped);
        return kexec::crash::Watchdog::NotArmed;
    }
    set_state(State::Grace);
    kexec::crash::Watchdog::Grace { secs }
}

/// What the panic hook answers while this kernel serves no chip (pure; host-tested). `fch`: whether `early` found
/// the FCH at 00:14.0 (`None`: it did not look, the note was there). No chip once the start found none, or before
/// its verdict while `early` found no FCH (the Gaming-PC, QEMU). With the FCH and no served chip (a Reload's new kernel whose
/// note did not come: the chip may count from the jump, R-6), while the start looks, or with a chip it cannot use,
/// a chip may count that nothing here serves.
fn unserved(s: State, fch: Option<bool>) -> kexec::crash::Watchdog {
    match (s, fch) {
        (State::Absent, _) | (State::NotStarted | State::Starting, Some(false)) => kexec::crash::Watchdog::Absent,
        (State::NotStarted | State::Starting | State::Unusable, _) => kexec::crash::Watchdog::Unknown,
        // The served states come with the dog (`boot_with` sets it before `go`); without it nothing is known.
        (State::Armed | State::Stopped | State::Grace, _) => kexec::crash::Watchdog::Unknown,
    }
}

#[cfg(test)]
mod tests {
    /// R-6 fixer: while this kernel serves no chip the panic hook says "no chip" only where there is none (the
    /// start found none, or `early` found no FCH); with the FCH and no served chip (a Reload whose note did not
    /// come), while the start looks, or with a chip it cannot use, a chip may count (R-5's halt then never says
    /// "stops here" alone on the Mini-PC).
    #[test]
    fn the_panic_hook_without_a_served_chip_says_no_chip_only_where_there_is_none() {
        use super::{unserved, State};
        use kexec::crash::Watchdog;
        for fch in [None, Some(false), Some(true)] {
            assert_eq!(unserved(State::Absent, fch), Watchdog::Absent);
            for s in [State::Unusable, State::Armed, State::Stopped, State::Grace] {
                assert_eq!(unserved(s, fch), Watchdog::Unknown, "{s:?} {fch:?}");
            }
        }
        // Before the start's verdict: no FCH at 00:14.0 is no chip; the FCH without the note, or no look, may count.
        for s in [State::NotStarted, State::Starting] {
            assert_eq!(unserved(s, Some(false)), Watchdog::Absent, "{s:?}");
            assert_eq!(unserved(s, Some(true)), Watchdog::Unknown, "{s:?}");
            assert_eq!(unserved(s, None), Watchdog::Unknown, "{s:?}");
        }
    }
}
