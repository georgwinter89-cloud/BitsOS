//! Counters as metrics (B6). A lane declares `klog::counter!(RX_DROPS, "net.rx_drops");` and bumps it;
//! RB-7's sampler reads every registered counter every 2 s into the trace/journal, MCP `metrics` lists them.

use core::sync::atomic::{AtomicU64, Ordering};

pub struct Counter {
    pub name: &'static str,
    value: AtomicU64,
}

impl Counter {
    pub const fn new(name: &'static str) -> Self {
        Counter { name, value: AtomicU64::new(0) }
    }
    pub fn add(&self, n: u64) {
        self.value.fetch_add(n, Ordering::Relaxed);
    }
    pub fn inc(&self) {
        self.add(1)
    }
    pub fn get(&self) -> u64 {
        self.value.load(Ordering::Relaxed)
    }
}

pub struct CounterRef(pub &'static Counter);

kreg::declare!(pub COUNTERS: CounterRef = "metric");

/// `klog::counter!(NAME, "subsystem.metric");` declares a static counter and registers it.
#[macro_export]
macro_rules! counter {
    ($vis:vis $id:ident, $name:literal) => {
        $vis static $id: $crate::metrics::Counter = $crate::metrics::Counter::new($name);
        $crate::__kreg::register!("metric", $crate::metrics::CounterRef, $crate::metrics::CounterRef(&$id));
    };
}

/// All registered counters with their current values.
pub fn snapshot() -> impl Iterator<Item = (&'static str, u64)> {
    COUNTERS.entries().iter().map(|c| (c.0.name, c.0.get()))
}

/// What a gauge's value means (klogd's sampler shows it in that unit). Wave 50 (GX): a driver's reading of its
/// own hardware (a card's power, clocks, temperatures), which no counter can carry: it goes up and down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaugeUnit {
    Milliwatt,
    Millicelsius,
    KHz,
    /// Hundredths of a percent.
    Pct,
    /// A plain number (a fan's revolutions per minute, a bit mask).
    Count,
}

/// A value a driver sets to what it read last (not added to). Unset until the first `set`: the sampler then
/// shows no series rather than a 0 nobody read.
pub struct Gauge {
    pub name: &'static str,
    pub unit: GaugeUnit,
    value: AtomicU64,
    set: core::sync::atomic::AtomicBool,
}

impl Gauge {
    pub const fn new(name: &'static str, unit: GaugeUnit) -> Self {
        Gauge { name, unit, value: AtomicU64::new(0), set: core::sync::atomic::AtomicBool::new(false) }
    }
    pub fn set(&self, v: u64) {
        self.value.store(v, Ordering::Relaxed);
        self.set.store(true, Ordering::Release);
    }
    /// Nothing read any more (the source went): the series stops.
    pub fn clear(&self) {
        self.set.store(false, Ordering::Release);
    }
    pub fn get(&self) -> Option<u64> {
        self.set.load(Ordering::Acquire).then(|| self.value.load(Ordering::Relaxed))
    }
}

pub struct GaugeRef(pub &'static Gauge);

kreg::declare!(pub GAUGES: GaugeRef = "gauge");

/// `klog::gauge!(NAME, "subsystem.metric", Milliwatt);` declares a static gauge and registers it.
#[macro_export]
macro_rules! gauge {
    ($vis:vis $id:ident, $name:literal, $unit:ident) => {
        $vis static $id: $crate::metrics::Gauge = $crate::metrics::Gauge::new($name, $crate::metrics::GaugeUnit::$unit);
        $crate::__kreg::register!("gauge", $crate::metrics::GaugeRef, $crate::metrics::GaugeRef(&$id));
    };
}

/// Every registered gauge that holds a reading, with its unit.
pub fn gauges() -> impl Iterator<Item = (&'static str, GaugeUnit, u64)> {
    GAUGES.entries().iter().filter_map(|g| g.0.get().map(|v| (g.0.name, g.0.unit, v)))
}

/// The value of the counter registered as `name` now; 0 for a name no counter has (before its crate is linked in,
/// a counter reads 0 too).
pub fn value(name: &str) -> u64 {
    snapshot().find(|(n, _)| *n == name).map_or(0, |(_, v)| v)
}

#[cfg(test)]
mod tests {
    crate::counter!(PROBE, "klog.test.value_probe");

    #[test]
    fn value_reads_a_counter_by_its_name() {
        let before = super::value("klog.test.value_probe");
        PROBE.add(3);
        assert_eq!(super::value("klog.test.value_probe"), before + 3);
        assert_eq!(super::value("klog.test.no_such_counter"), 0);
    }
}
