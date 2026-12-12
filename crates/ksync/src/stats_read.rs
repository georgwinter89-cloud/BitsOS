//! RV-15: the statistics' read side and the `locks` tool's text, in the test kernel alone (`stats.rs` names
//! what both kernels share; the everyday kernel counts nothing, `lockstat_off.rs`).

use super::{ClassStats, ReportOpts, SortBy, tsc_hz, ticks_to_ns};
use crate::class::{self, LockClass};
use crate::order;
use alloc::string::String;
use alloc::vec::Vec;
use alloc::format;
use core::sync::atomic::Ordering;

fn snap(c: &'static LockClass) -> ClassStats {
    let s = c.stats.sums();
    ClassStats {
        name: c.name,
        level: c.level,
        acquired: s.acquired,
        contended: s.contended,
        wait_ticks: s.wait_ticks,
        wait_max_ticks: s.wait_max,
        hold_ticks: s.hold_ticks,
        hold_max_ticks: s.hold_max,
        try_failed: s.try_failed,
        timeouts: s.timeouts,
    }
}

/// How one class's acquisitions spread over the CPUs (PF-2 checks): CPUs with a slot, the acquisitions
/// counted in the shared slot (CPUs without one), and `(cpu, acquired)` for every CPU slot that counted any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spread {
    pub covered: usize,
    pub shared: u64,
    pub cpus: Vec<(usize, u64)>,
}

/// The per-CPU spread of one class (None if no such class).
pub fn spread(name: &str) -> Option<Spread> {
    let mut r = None;
    class::for_each(|c| {
        if r.is_none() && c.name == name {
            let mut sp = Spread { covered: c.stats.covered(), shared: 0, cpus: Vec::new() };
            c.stats.for_each_slot(|cpu, s| {
                let n = s.acquired.load(Ordering::Relaxed);
                match cpu {
                    None => sp.shared = n,
                    Some(i) if n > 0 => sp.cpus.push((i, n)),
                    Some(_) => {}
                }
            });
            sp.cpus.sort_unstable();
            r = Some(sp);
        }
    });
    r
}

/// Every class with its counters (allocates).
pub fn classes() -> Vec<ClassStats> {
    let mut v = Vec::new();
    class::for_each(|c| v.push(snap(c)));
    v
}

/// The counters of one class by name (None if no lock of that name was ever taken or named in the table).
pub fn class(name: &str) -> Option<ClassStats> {
    let mut r = None;
    class::for_each(|c| {
        if r.is_none() && c.name == name {
            r = Some(snap(c));
        }
    });
    r
}

fn time(out: &mut String, ticks: u64) {
    match ticks_to_ns(ticks) {
        Some(ns) if ns >= 10_000_000 => {
            out.push_str(&format!("{}ms", ns / 1_000_000));
        }
        Some(ns) => {
            out.push_str(&format!("{}.{}us", ns / 1000, (ns % 1000) / 100));
        }
        None => {
            out.push_str(&format!("{ticks}t"));
        }
    }
}

/// The `locks` tool's answer: a head line, one line per class, then the checker's findings.
pub fn report(o: &ReportOpts) -> String {
    let mut v: Vec<ClassStats> = classes()
        .into_iter()
        .filter(|c| o.all || c.acquired > 0)
        .filter(|c| o.prefix.as_deref().is_none_or(|p| c.name.starts_with(p)))
        .collect();
    match o.sort {
        SortBy::Wait => v.sort_by(|a, b| b.wait_ticks.cmp(&a.wait_ticks).then(b.acquired.cmp(&a.acquired))),
        SortBy::Hold => v.sort_by_key(|c| core::cmp::Reverse(c.hold_ticks)),
        SortBy::Acquired => v.sort_by_key(|c| core::cmp::Reverse(c.acquired)),
        SortBy::Contended => v.sort_by(|a, b| b.contended.cmp(&a.contended).then(b.wait_ticks.cmp(&a.wait_ticks))),
        SortBy::Name => v.sort_by(|a, b| a.name.cmp(b.name)),
    }
    let total = v.len();
    if o.max > 0 {
        v.truncate(o.max);
    }
    let cnt = crate::lockdep::counts();
    let mut out = String::new();
    out.push_str(&format!(
        "locks classes={} shown={} checker={} violations={} unexpected={} injected={} unrecorded={} untracked={} tsc_hz={} irq_depth={}\n",
        total,
        v.len(),
        if crate::lockdep::enabled() { "on" } else { "off" },
        cnt.total,
        cnt.unexpected,
        cnt.injected,
        cnt.unrecorded,
        cnt.untracked,
        tsc_hz(),
        crate::cpu::irq_lock_depth(),
    ));
    out.push_str("class level acquired contended wait_total wait_max hold_avg hold_max try_failed timeouts\n");
    for c in &v {
        out.push_str(&format!("{} {}:{} {} {} ", c.name, order::level_name(c.level), c.level, c.acquired, c.contended));
        time(&mut out, c.wait_ticks);
        out.push(' ');
        time(&mut out, c.wait_max_ticks);
        out.push(' ');
        time(&mut out, c.hold_ticks.checked_div(c.acquired).unwrap_or(0));
        out.push(' ');
        time(&mut out, c.hold_max_ticks);
        out.push_str(&format!(" {} {}\n", c.try_failed, c.timeouts));
    }
    let list = crate::lockdep::list();
    if !list.is_empty() {
        out.push_str("violations (kind held -> taking: count, injected, first thread)\n");
        for x in list {
            out.push_str(&format!(
                "{} {}:{} -> {}:{}: {} injected={} thread={}\n",
                x.kind.name(),
                x.held,
                x.held_level,
                x.taking,
                x.taking_level,
                x.count,
                x.injected,
                x.first_thread
            ));
        }
    }
    out
}
