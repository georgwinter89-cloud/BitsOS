//! R-5 to R-8 (Georg 05.12.): the stop of a kernel that found its own code copied wrong after a Reload
//! (`boot::halt_wrong_image`). It ends like every stop (R-7: `panic=` and `panic_delay=` of CONFIG.TXT, `action`).
//! The watchdog chip that ran through the jump (R-6, fch-wdt's early serve) counts on the stop's grace from here,
//! so the chip ends the halt also when this code, the code known to be wrong, does not reset the machine. And it
//! leaves a record in the crash page like a panic's (R-8), which a machine that keeps its RAM over the reset shows at
//! the next start (`crash previous`, `crash_info`). No disk copy: no disk is bound this early, and R-5 binds none.

use super::{keep, Action, Page, Watchdog, clean};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The record's first lines: what halted and why, then each copied part's verdict (pure; host-tested). The first
/// line is the one the next start logs as `crash previous`, so it names the Reload.
pub(crate) fn lines(reload: u32, parts: &[(&str, Option<crate::copycheck::Verdict>)]) -> Vec<String> {
    let mut out = Vec::with_capacity(parts.len() + 1);
    out.push(format!(
        "reload {reload} halted: this kernel's own code is not what the kernel before staged; no disk bound, /data not mounted"
    ));
    out.extend(parts.iter().filter_map(|(what, v)| v.map(|v| v.text(what))));
    out
}

/// What ends the halt, in the journal's English and the console's German (pure; host-tested for each panic
/// setting): the kernel's own reset after `panic_delay`, with the watchdog chip after it as the net, or a halt that
/// only the chip ends, or nothing on a machine without one. `Unknown`: this kernel serves no chip yet (the Reload's
/// note was not handed on), but the chip the Reload left running may still count from the jump (R-6).
pub(crate) fn then(a: Action, w: Watchdog) -> (String, String) {
    match (a, w) {
        (Action::Reboot { secs }, Watchdog::Grace { secs: chip }) => (
            format!("the machine restarts in {secs} s (the watchdog chip after {chip} s if this code does not)"),
            format!("der Rechner startet in {secs} s neu (der Watchdog-Chip nach {chip} s, falls dieser Code es nicht tut)"),
        ),
        (Action::Reboot { secs }, Watchdog::Unknown) => (
            format!("the machine restarts in {secs} s, or earlier if a watchdog chip the Reload left running runs out first"),
            format!("der Rechner startet in {secs} s neu, oder früher, falls ein Watchdog-Chip, den der Reload laufen ließ, vorher abläuft"),
        ),
        (Action::Reboot { secs }, Watchdog::Absent | Watchdog::NotArmed) => {
            (format!("the machine restarts in {secs} s"), format!("der Rechner startet in {secs} s neu"))
        }
        (Action::Halt { .. }, Watchdog::Grace { secs }) => (
            format!("the machine stops here; the watchdog chip restarts it in {secs} s"),
            format!("der Rechner hält hier an; der Watchdog-Chip startet ihn in {secs} s neu"),
        ),
        (Action::Halt { .. }, Watchdog::Unknown) => (
            String::from("the machine stops here, unless a watchdog chip the Reload left running restarts it"),
            String::from("der Rechner hält hier an, außer ein Watchdog-Chip, den der Reload laufen ließ, startet ihn neu"),
        ),
        (Action::Halt { .. }, Watchdog::Absent | Watchdog::NotArmed) => {
            (String::from("the machine stops here"), String::from("der Rechner hält hier an"))
        }
    }
}

/// The halt's record in the crash page, written as the halt goes: open, its lines, the watchdog's line, then
/// `commit` once the other CPUs are stopped (no lock and no heap from `open` on).
pub(crate) struct Record {
    page: Page,
}

impl Record {
    pub(crate) fn open() -> Record {
        Record { page: Page::open() }
    }

    pub(crate) fn line(&mut self, s: &str) {
        self.page.line(s);
    }

    /// R-6: the watchdog on the stop's grace (`clean::watchdog`: the delay plus the margin for a reset, the margin
    /// alone for a halt), its line in the record; what it does now.
    pub(crate) fn watchdog(&mut self, a: Action) -> Watchdog {
        clean::watchdog(a, Some(&mut self.page))
    }

    /// The newest log lines (the halt's own among them), then the header with the stop's counts: the record is
    /// complete. The body's bytes, `None` without a crash page.
    pub(crate) fn commit(mut self) -> Option<u32> {
        let (round, _) = keep::stop_round();
        keep::keep(&mut self.page, klog::next_seq(), 0, time::now_ns_unlocked(), hal::percpu::this_cpu(), &round).1
    }
}
