//! Hold/wait statistics per lock class and the text of the `locks` MCP tool.
//!
//! RV-15: kept only in the test kernel (feature `lockstat`; the everyday kernel has none, as distribution kernels
//! build Linux without CONFIG_LOCK_STAT). Counted there for every acquisition (release builds too): taken, contended (had to wait), total and longest wait,
//! total and longest hold, failed tries, timeouts. Times are TSC ticks, shown in µs once the scheduler gave
//! the TSC frequency (`set_tsc_hz`). Counters are per class, not per lock (one line per name); each CPU
//! counts in its own slot of the class and a read sums them (PF-2, `slots.rs`).

use alloc::string::String;
use core::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "lockstat")]
#[path = "stats_read.rs"]
mod read;
#[cfg(feature = "lockstat")]
pub use read::{class, classes, report, spread, Spread};

static TSC_HZ: AtomicU64 = AtomicU64::new(0);

/// The TSC frequency, for turning ticks into time (sched::init).
pub fn set_tsc_hz(hz: u64) {
    TSC_HZ.store(hz, Ordering::Release);
}

pub fn tsc_hz() -> u64 {
    TSC_HZ.load(Ordering::Acquire)
}

/// Ticks in ns (None before `set_tsc_hz`).
pub fn ticks_to_ns(t: u64) -> Option<u64> {
    let hz = tsc_hz();
    (hz != 0).then(|| ((t as u128 * 1_000_000_000) / hz as u128).min(u64::MAX as u128) as u64)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassStats {
    pub name: &'static str,
    pub level: u16,
    pub acquired: u64,
    pub contended: u64,
    pub wait_ticks: u64,
    pub wait_max_ticks: u64,
    pub hold_ticks: u64,
    pub hold_max_ticks: u64,
    pub try_failed: u64,
    pub timeouts: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SortBy {
    /// Total wait (default): where time is lost.
    #[default]
    Wait,
    Hold,
    Acquired,
    Contended,
    Name,
}

impl SortBy {
    pub fn parse(s: &str) -> Option<SortBy> {
        Some(match s {
            "wait" => SortBy::Wait,
            "hold" => SortBy::Hold,
            "acquired" => SortBy::Acquired,
            "contended" => SortBy::Contended,
            "name" => SortBy::Name,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct ReportOpts {
    /// Only classes whose name starts with this.
    pub prefix: Option<String>,
    pub sort: SortBy,
    /// At most this many class lines (0 = all).
    pub max: usize,
    /// Also classes never taken.
    pub all: bool,
}

/// The `locks` tool's answer in the everyday kernel: there are no statistics to show.
#[cfg(not(feature = "lockstat"))]
pub fn report(_o: &ReportOpts) -> String {
    String::from("locks statistics=off: kept only in the test kernel, as Linux's CONFIG_LOCK_STAT is off in distribution kernels\n")
}

