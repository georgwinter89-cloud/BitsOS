//! In-kernel tests of RB-7a: trace rings, rate limits, the `events` tool. All Safe: the rings under test are
//! local, and the global rate limit is changed only for a moment and restored (rerunnable on the Mini-PC).

use crate::tool::call_tool;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use klog::trace::{Kind, Ring};
use ktest::{TestResult, kassert, ktest};

fn err(e: mcp::ToolError) -> String {
    alloc::format!("{e:?}")
}

fn secs(ns: u64) -> String {
    alloc::format!("{}.{:09}", ns / 1_000_000_000, ns % 1_000_000_000)
}

fn registered() -> TestResult {
    let t = mcp::find("events").ok_or("events tool missing")?;
    kassert!(t.owner == "RB" && t.safety == mcp::Safety::Read);
    kassert!(mcp::Json::parse(t.input_schema).is_ok());
    kassert!(klog::trace::ring(hal::percpu::this_cpu()).is_some(), "no trace ring on this CPU");
    Ok(())
}
ktest!("rb.events.tool_registered", Safe, registered);

/// A ring keeps the newest entries in order, written from thread and interrupts-off context alike.
fn ring_wrap() -> TestResult {
    let r = Ring::new(hal::percpu::this_cpu() as u32, 64);
    for i in 0..1000u64 {
        if i % 2 == 0 {
            let _irq = hal::cpu::IrqGuard::new();
            r.push(i, Kind::Mark, 1, 0, i, !i);
        } else {
            r.push(i, Kind::Mark, 1, 0, i, !i);
        }
    }
    kassert!(r.span() == (936, 1000) && r.overwritten() == 936, "{:?}", r.span());
    let mut seen = Vec::new();
    let lost = r.scan(false, |e| {
        seen.push((e.a, e.b == !e.a));
        true
    });
    kassert!(lost == 0 && seen.len() == 64, "lost {lost}, {} seen", seen.len());
    kassert!(seen.iter().enumerate().all(|(i, &(a, ok))| ok && a == 936 + i as u64), "{:?}", seen);
    Ok(())
}
ktest!("rb.trace.ring_wrap", Safe, ring_wrap);

/// One writer pinned to every CPU, a reader on this one: no entry is ever torn, every write is counted.
fn smp_writers() -> TestResult {
    const EACH: u64 = 20_000;
    let cpus = sched::wait_cpus_online(2_000_000_000).max(1);
    let r = Arc::new(Ring::new(0, 256));
    let done = Arc::new(AtomicBool::new(false));
    let mut hs = Vec::new();
    for c in 0..cpus {
        let r = r.clone();
        let opts = sched::SpawnOpts { cpu: Some(c), pin: true, rt_prio: sched::RT_PRIO_DEFAULT };
        let h = sched::spawn_with("rb-trace", sched::Class::Normal, opts, move || {
            for i in 0..EACH {
                r.push(i, Kind::Mark, c as u64, 0, i, i ^ ((c as u64) << 40));
            }
        })
        .map_err(|e| alloc::format!("spawn on cpu {c}: {e:?}"))?;
        hs.push(h);
    }
    let mut checked = 0u64;
    let mut bad = None;
    while !done.load(Ordering::Relaxed) && checked < 1_000_000 {
        r.scan(true, |e| {
            if e.b != e.a ^ (e.thread << 40) {
                bad = Some(*e);
            }
            checked += 1;
            bad.is_none()
        });
        if r.span().1 == cpus as u64 * EACH {
            done.store(true, Ordering::Relaxed);
        }
        sched::yield_now();
    }
    for h in &hs {
        kassert!(h.join_timeout(60_000_000_000), "a writer did not finish in 60 s");
    }
    kassert!(bad.is_none(), "torn entry {:?}", bad);
    kassert!(r.span().1 == cpus as u64 * EACH, "{} writes counted of {}", r.span().1, cpus as u64 * EACH);
    Ok(())
}
ktest!("rb.trace.smp_writers", Safe, smp_writers);

fn reported_now(since: u64, subsystem: &str) -> u64 {
    let filter = klog::Filter { subsystem: Some("klog"), name: Some("ratelimit.suppressed"), ..klog::Filter::ALL };
    klog::read(since, usize::MAX, &filter)
        .records
        .iter()
        .filter(|r| klog::fields::value_of(&r.text, "subsystem") == Some(subsystem))
        .filter_map(|r| klog::fields::value_of(&r.text, "count")?.parse::<u64>().ok())
        .sum()
}

/// Sum of `count=` over klogd's `ratelimit.suppressed` records for `subsystem` from `since` on: waits (bounded)
/// until it reaches `want`, then one more sweep (klogd sweeps once a second), so a count reported twice shows.
fn reported(since: u64, subsystem: &str, want: u64) -> u64 {
    let t0 = time::now_ns();
    while reported_now(since, subsystem) < want && time::now_ns() - t0 < 5_000_000_000 {
        sched::sleep_ms(50);
    }
    sched::sleep_ms(1200);
    reported_now(since, subsystem)
}

/// A suppressed record takes no sequence number: the log from `since` on has no gap (unless the ring wrapped
/// past `since` meanwhile, then there is nothing to check).
fn no_gap(since: u64) -> TestResult {
    let page = klog::read(since, usize::MAX, &klog::Filter::ALL);
    if page.oldest > since {
        return Ok(());
    }
    kassert!(page.gaps.is_empty(), "gaps {:?}", page.gaps.iter().map(|g| (g.before, g.count)).collect::<Vec<_>>());
    let bad = page.records.windows(2).find(|w| w[1].seq != w[0].seq + 1).map(|w| (w[0].seq, w[1].seq));
    kassert!(bad.is_none(), "sequence jumps {:?}", bad);
    Ok(())
}

fn stored(since: u64, subsystem: &str) -> usize {
    klog::read(since, usize::MAX, &klog::Filter { subsystem: Some(subsystem), ..klog::Filter::ALL }).records.len()
}

/// 300 records of one event at a limit of 20 at once: about 20 stored, the rest counted, and klogd reports them.
fn ratelimit() -> TestResult {
    let before = klog::ratelimit::get();
    let lost0 = klog::lost();
    klog::ratelimit::set(20, 5);
    let start = klog::next_seq();
    for i in 0..300u32 {
        klog::event!(Warn, "rbrl", "flood", i = i);
    }
    klog::ratelimit::set(before.0, before.1);
    let kept = stored(start, "rbrl") as u64;
    // 20 at once plus 5 per second (a rerun right after the last finds less of the burst left).
    kassert!(kept <= 22, "{kept} of 300 stored at a limit of 20");
    kassert!(klog::lost() == lost0, "{} records lost", klog::lost() - lost0);
    // Exact: the last run waited for its whole report, so nothing of it comes after `start`; more is a double report.
    let sum = reported(start, "rbrl", 300 - kept);
    kassert!(sum == 300 - kept, "klogd reported {sum} suppressed, want {}", 300 - kept);
    no_gap(start)
}
ktest!("rb.events.ratelimit", Safe, ratelimit);

/// RB-12: a storm of Debug records (sched's pi.boost/pi.unboost on the Mini-PC) is summarised at Debug, not as
/// a warning; nothing real is hidden (every suppressed record is still counted). Debug is switched on for the
/// test's own subsystem only, and the boot's level settings come back afterwards. Rerunnable (Safe).
fn ratelimit_level() -> TestResult {
    let spec = klog::levels();
    klog::set_levels(&alloc::format!("{spec},rbrld=debug")).map_err(|e| alloc::format!("levels: {e}"))?;
    let r = ratelimit_level_on();
    let back = klog::set_levels(&spec);
    r?;
    back.map_err(|e| alloc::format!("levels back to {spec}: {e}"))
}

fn ratelimit_level_on() -> TestResult {
    let before = klog::ratelimit::get();
    klog::ratelimit::set(20, 5);
    let start = klog::next_seq();
    for i in 0..200u32 {
        klog::event!(Debug, "rbrld", "dflood", i = i);
    }
    klog::ratelimit::set(before.0, before.1);
    let kept = stored(start, "rbrld") as u64;
    let sum = reported(start, "rbrld", 200 - kept);
    let levels: Vec<klog::Level> = klog::read(start, usize::MAX, &klog::Filter { subsystem: Some("klog"), name: Some("ratelimit.suppressed"), ..klog::Filter::ALL })
        .records
        .iter()
        .filter(|r| klog::fields::value_of(&r.text, "subsystem") == Some("rbrld"))
        .map(|r| r.level)
        .collect();
    kassert!(kept <= 22, "{kept} of 200 stored at a limit of 20");
    kassert!(sum == 200 - kept, "klogd reported {sum} suppressed, want {}", 200 - kept);
    kassert!(!levels.is_empty() && levels.iter().all(|l| *l == klog::Level::Debug), "summary levels {levels:?}, want Debug");
    Ok(())
}
ktest!("rb.events.ratelimit_level", Safe, ratelimit_level);

/// Every CPU logs one event as fast as it can: the ring gets about the burst, not the storm, and every record
/// is either stored or reported as suppressed.
fn storm_bounded() -> TestResult {
    const EACH: u64 = 3000;
    let cpus = sched::wait_cpus_online(2_000_000_000).max(1);
    let (burst, rate) = klog::ratelimit::get();
    if rate == 0 {
        return ktest::fail("rate limits are off (CONFIG log_ratelimit=off)");
    }
    let lost0 = klog::lost();
    let start = klog::next_seq();
    let t0 = time::now_ns();
    let mut hs = Vec::new();
    for c in 0..cpus {
        let opts = sched::SpawnOpts { cpu: Some(c), pin: true, rt_prio: sched::RT_PRIO_DEFAULT };
        let h = sched::spawn_with("rb-rlstorm", sched::Class::Normal, opts, move || {
            for i in 0..EACH {
                // One call site (= one rate-limit key), every second record with interrupts off.
                let _irq = (i % 2 == 1).then(hal::cpu::IrqGuard::new);
                klog::event!(Warn, "rbsb", "storm", c = c, i = i);
            }
        })
        .map_err(|e| alloc::format!("spawn on cpu {c}: {e:?}"))?;
        hs.push(h);
    }
    for h in &hs {
        kassert!(h.join_timeout(60_000_000_000), "a storm thread did not finish in 60 s");
    }
    let secs = (time::now_ns() - t0) / 1_000_000_000 + 1;
    let total = cpus as u64 * EACH;
    let kept = stored(start, "rbsb") as u64;
    let bound = burst + rate * secs + cpus as u64;
    kassert!(kept <= bound, "{kept} of {total} stored, bound {bound}");
    kassert!(klog::lost() == lost0, "{} records lost", klog::lost() - lost0);
    let sum = reported(start, "rbsb", total - kept);
    kassert!(sum == total - kept, "reported {sum} suppressed, want {}", total - kept);
    no_gap(start)?;
    klog::event!(Info, "rb", "ktest.rl_storm", cpus = cpus, attempted = total, stored = kept, secs = secs);
    Ok(())
}
ktest!("rb.events.storm_bounded", Safe, storm_bounded);

/// The `events` tool merges log records and trace entries and filters them by time, level, subsystem, fields.
fn filters() -> TestResult {
    if !klog::trace::enabled(Kind::Mark) {
        return ktest::fail("trace kind mark is off (CONFIG trace=)");
    }
    let t0 = klog::now();
    let tm = klog::ktests::with_trace("rbev", || {
        klog::event!(Warn, "rbev", "x.one", dev = "eth0", n = 1u32);
        klog::trace::mark("rbev", "m.hit", 7, 9);
        let tm = klog::now();
        klog::event!(Info, "rbev", "x.two", n = 5u32);
        tm
    })?;
    let t1 = klog::now();
    let from = secs(t0);
    let ask = |extra: &str| call_tool("events", &alloc::format!(r#"{{"from":{from},"subsystem":"rbev"{extra}}}"#)).map_err(err);
    let all = ask("")?;
    let lines: Vec<&str> = all.lines().collect();
    kassert!(lines.len() == 4 && lines[0].starts_with("events from=") && lines[0].contains("shown=3 more=0"), "{all}");
    kassert!(lines[1].starts_with('#') && lines[1].ends_with("W rbev x.one dev=eth0 n=1"), "{all}");
    kassert!(lines[2].starts_with('~') && lines[2].contains(" D rbev m.hit a=7 b=9 cpu="), "{all}");
    kassert!(lines[3].ends_with("I rbev x.two n=5"), "{all}");
    let f = ask(r#","fields":"n>2""#)?;
    kassert!(f.contains("shown=1") && f.contains("x.two"), "{f}");
    let w = ask(r#","level":"warn""#)?;
    kassert!(w.contains("shown=1") && w.contains("x.one"), "{w}");
    let t = ask(r#","source":"trace""#)?;
    kassert!(t.contains("shown=1") && t.contains("m.hit"), "{t}");
    let one = ask(r#","max":1"#)?;
    kassert!(one.contains("shown=1 more=1") && one.contains("x.one"), "from: the oldest first: {one}");
    let tail = call_tool("events", r#"{"subsystem":"rbev","max":1}"#).map_err(err)?;
    kassert!(tail.contains("shown=1 more=1") && tail.contains("x.two"), "without from: the newest: {tail}");
    let later = call_tool("events", &alloc::format!(r#"{{"from":{},"subsystem":"rbev"}}"#, secs(t1 + 1000))).map_err(err)?;
    kassert!(later.contains("shown=0"), "{later}");
    kassert!(call_tool("events", r#"{"fields":"a>b"}"#) == Err(mcp::ToolError::BadArgument(String::from("fields"))));
    // Time range: `to` ends it, `last` counts back from now, and the two ways cannot be mixed.
    let mid = call_tool("events", &alloc::format!(r#"{{"from":{from},"to":{},"subsystem":"rbev"}}"#, secs(tm))).map_err(err)?;
    kassert!(mid.contains("shown=2 more=0") && mid.contains("x.one") && mid.contains("m.hit") && !mid.contains("x.two"), "{mid}");
    let none = call_tool("events", &alloc::format!(r#"{{"from":{from},"to":{from},"subsystem":"rbev"}}"#)).map_err(err)?;
    kassert!(none.contains("shown=0"), "a range that ends before the first event: {none}");
    let bad = |a: &str, which: &str| call_tool("events", a) == Err(mcp::ToolError::BadArgument(String::from(which)));
    kassert!(bad(r#"{"from":5,"to":4}"#, "to") && bad(r#"{"from":1,"last":2}"#, "last") && bad(r#"{"last":-1}"#, "last"));
    sched::sleep_ms(50);
    let recent = call_tool("events", r#"{"last":0.01,"subsystem":"rbev"}"#).map_err(err)?;
    kassert!(recent.contains("shown=0"), "nothing of rbev in the last 10 ms: {recent}");
    let hour = call_tool("events", r#"{"last":3600,"subsystem":"rbev","max":1}"#).map_err(err)?;
    kassert!(hour.contains("shown=1 more=1") && hour.contains("x.two"), "last: the newest of the window: {hour}");
    Ok(())
}
ktest!("rb.events.filters", Safe, filters);

/// The hooks the other lanes wire in (slow syscall, lock wait, switch) record through to `events` with the
/// limits in force (CONFIG `trace_syscall_ms=`, `trace_lock_us=`); a blocked syscall is not slow.
fn hooks() -> TestResult {
    let hz = klog::trace::tsc_hz();
    if hz == 0 {
        return ktest::fail("no TSC rate set (klogd not started)");
    }
    let lim = klog::trace::limits();
    let kinds = klog::trace::kinds();
    let t0 = klog::now();
    klog::trace::set_kinds("all").map_err(|e| alloc::format!("kinds: {e}"))?;
    let slow = t0.saturating_sub(2 * lim.syscall_ns);
    klog::trace::syscall_done(4242, slow, -4, false);
    klog::trace::syscall_done(4243, slow, -4, true);
    klog::trace::syscall_done(4244, klog::now(), 0, false);
    let ticks = |ns: u64| ((ns as u128 * hz as u128) / 1_000_000_000) as u64;
    klog::trace::lock_wait("rbtest.lock", 0x1234, ticks(2 * lim.lock_wait_ns) + 1);
    klog::trace::lock_wait("rbtest.short", 0x5678, ticks(lim.lock_wait_ns / 2));
    klog::trace::switch(77_001, 77_002);
    klog::trace::set_kinds(&kinds).map_err(|e| alloc::format!("kinds: {e}"))?;
    let from = secs(t0);
    let ask = |extra: &str| call_tool("events", &alloc::format!(r#"{{"from":{from},"source":"trace"{extra}}}"#)).map_err(err);
    let sys = ask(r#","subsystem":"syscall","fields":"nr>=4242 nr<=4244""#)?;
    kassert!(sys.contains("shown=1") && sys.contains("trace.slow_syscall nr=4242 ret=-4 us="), "{sys}");
    let lock = ask(r#","subsystem":"lock","fields":"addr=0x1234""#)?;
    kassert!(lock.contains("shown=1") && lock.contains("lock=rbtest.lock"), "{lock}");
    let short = ask(r#","subsystem":"lock","fields":"addr=0x5678""#)?;
    kassert!(short.contains("shown=0"), "a wait under the limit: {short}");
    let sw = ask(r#","subsystem":"sched","fields":"prev=77001 next=77002""#)?;
    kassert!(sw.contains("shown=1") && sw.contains(" T sched trace.switch "), "{sw}");
    Ok(())
}
ktest!("rb.trace.hooks", Safe, hooks);

/// The `trace.lock_hold` entries of lock `name` since `t0`, each with its fields (after the entry's head
/// `~cpu.pos [time] L subsystem name`).
fn holds_of(name: &str, t0: u64) -> Result<Vec<String>, String> {
    let got = call_tool("events", &alloc::format!(r#"{{"from":{},"source":"trace","name":"trace.lock_hold","fields":"lock={name}"}}"#, secs(t0)))
        .map_err(err)?;
    Ok(got.lines().filter(|l| l.contains(" trace.lock_hold ")).filter_map(|l| l.find("lock=").map(|i| String::from(&l[i..]))).collect())
}

fn field<'a>(l: &'a str, key: &str) -> Option<&'a str> {
    klog::fields::value_of(l, key)
}

/// W67: a kernel thread holds a mutex and sleeps across three slices while this thread waits for it: the waiter's
/// `trace.lock_hold` entries name the holder's thread id, that it sleeps, the line it took the lock on (this file)
/// and a hold that grows, and `events` finds them by the lock's name. Then the holder's other states as the
/// scheduler has them: a holder that itself waits for another mutex is `on_lock` (the priority-passing book), one
/// that computes is `running` or `ready`. Fails without the long-wait hook, the scheduler's holder state (or with
/// its states mixed up) or the call site carried through `lock`.
fn lock_hold() -> TestResult {
    static M: ksync::Mutex<()> = ksync::Mutex::named("rbtest.hold", ());
    static HOLDER: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if !klog::trace::enabled(Kind::LockHold) {
        return ktest::fail("trace kind hold is off (CONFIG trace=)");
    }
    TAKEN.store(false, Ordering::Release);
    let t0 = klog::now();
    let line = line!() + 2;
    let h = sched::spawn("rbtest-holder", sched::Class::Normal, || {
        let _g = M.lock();
        HOLDER.store(ksync::thread_id(), Ordering::Release);
        TAKEN.store(true, Ordering::Release);
        // Half a slice off the waiter's slice beat: no report meets the holder awake on its way to the release.
        sched::sleep_ms((3 * ksync::HOLD_SLICE_NS + ksync::HOLD_SLICE_NS / 2) / 1_000_000);
    })
    .map_err(|e| alloc::format!("spawn: {e:?}"))?;
    while !TAKEN.load(Ordering::Acquire) {
        sched::sleep_ms(1);
    }
    drop(M.lock());
    h.join();
    let holder = HOLDER.load(Ordering::Acquire);
    let lines = holds_of("rbtest.hold", t0)?;
    kassert!(lines.len() >= 2, "a wait of three and a half slices gave {} hold entries: {lines:?}", lines.len());
    let want = alloc::format!("holder={holder} state=sleeping site={}:{line} held_ms=", file!());
    for l in &lines {
        kassert!(l.contains(&want), "{l} lacks {want}");
    }
    let held = |l: &String| field(l, "held_ms").and_then(|v| v.parse::<u64>().ok());
    kassert!(lines.iter().all(|l| held(l).is_some()), "every entry has its held_ms: {lines:?}");
    kassert!(lines.windows(2).all(|p| held(&p[1]) > held(&p[0])), "the hold grows: {lines:?}");
    holder_on_lock()?;
    holder_computing()
}
ktest!("rb.trace.lock_hold", Safe, lock_hold);

/// A holder of lock A that waits for lock B (held by a third thread that sleeps four slices) is reported `on_lock`
/// by A's waiter. The order is A before B, as in every thread here (build rule 10).
fn holder_on_lock() -> TestResult {
    static A: ksync::Mutex<()> = ksync::Mutex::named("rbtest.hold_a", ());
    static B: ksync::Mutex<()> = ksync::Mutex::named("rbtest.hold_b", ());
    static MIDDLE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    static B_TAKEN: AtomicBool = AtomicBool::new(false);
    static A_TAKEN: AtomicBool = AtomicBool::new(false);
    B_TAKEN.store(false, Ordering::Release);
    A_TAKEN.store(false, Ordering::Release);
    let t0 = klog::now();
    let last = sched::spawn("rbtest-hold-b", sched::Class::Normal, || {
        let _b = B.lock();
        B_TAKEN.store(true, Ordering::Release);
        sched::sleep_ms(4 * ksync::HOLD_SLICE_NS / 1_000_000);
    })
    .map_err(|e| alloc::format!("spawn: {e:?}"))?;
    while !B_TAKEN.load(Ordering::Acquire) {
        sched::sleep_ms(1);
    }
    let middle = sched::spawn("rbtest-hold-ab", sched::Class::Normal, || {
        let _a = A.lock();
        MIDDLE.store(ksync::thread_id(), Ordering::Release);
        A_TAKEN.store(true, Ordering::Release);
        drop(B.lock());
    })
    .map_err(|e| alloc::format!("spawn: {e:?}"))?;
    while !A_TAKEN.load(Ordering::Acquire) {
        sched::sleep_ms(1);
    }
    // The middle thread is asleep on B by now (it spins at most 20 us on a holder that is not running).
    sched::sleep_ms(20);
    drop(A.lock());
    middle.join();
    last.join();
    let id = MIDDLE.load(Ordering::Acquire);
    let lines = holds_of("rbtest.hold_a", t0)?;
    let on_lock = lines.iter().filter(|l| field(l, "holder") == Some(&*alloc::format!("{id}")) && field(l, "state") == Some("on_lock")).count();
    kassert!(on_lock >= 2, "A's waiter named the holder {id} waiting on B in {on_lock} of its entries, want 2: {lines:?}");
    Ok(())
}

/// A holder that computes without sleeping for two slices is reported `running` (or `ready`, when the waiter's
/// report took its CPU), never `sleeping` or `on_lock`.
fn holder_computing() -> TestResult {
    static M: ksync::Mutex<()> = ksync::Mutex::named("rbtest.hold_busy", ());
    static TAKEN: AtomicBool = AtomicBool::new(false);
    TAKEN.store(false, Ordering::Release);
    let t0 = klog::now();
    let h = sched::spawn("rbtest-hold-busy", sched::Class::Normal, || {
        let _g = M.lock();
        TAKEN.store(true, Ordering::Release);
        let end = klog::now() + 2 * ksync::HOLD_SLICE_NS + ksync::HOLD_SLICE_NS / 2;
        while klog::now() < end {
            core::hint::spin_loop();
        }
    })
    .map_err(|e| alloc::format!("spawn: {e:?}"))?;
    while !TAKEN.load(Ordering::Acquire) {
        sched::sleep_ms(1);
    }
    drop(M.lock());
    h.join();
    let lines = holds_of("rbtest.hold_busy", t0)?;
    kassert!(lines.len() >= 2, "a wait of two slices gave {} hold entries: {lines:?}", lines.len());
    for l in &lines {
        kassert!(matches!(field(l, "state"), Some("running" | "ready")), "a computing holder reported as {l}");
    }
    Ok(())
}
