//! Wave 58 (DI): DC's idle optimisation held against Linux's run (`linuxseq/dcn/idle.txt`) and Linux's state
//! manager (amdgpu_dm_ism.c). The fixture's register lines are the trace's; the ring's place differs (Linux's ring
//! had taken 0x47 commands before its first idle, BitsOS's starts at 0), so a CAB block is compared by its shape:
//! the write pointer one entry on, the read pointer's old value as many times as the trace shows, then the new one.

use crate::rdna4::dcnidle::{self, Core};
use crate::rdna4::dcnism::{Config, Event, HIST_LEN, Ism, State};
use crate::rdna4::fakedmubring::{Knobs, Line, blocks};
use crate::rdna4::fakeflip::Access;
use crate::rdna4::fakeflippair as fp;
use crate::rdna4::fakeidlerig::{self, Rig};
use rdna4_core::dmubcmd::Sent;
use std::vec::Vec;

const F: u64 = 16_666_666;

fn ism() -> Ism {
    Ism::new(Config::LINUX, F)
}

fn rig() -> (fp::Pair, Rig) {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let r = fakeidlerig::rig(&p).expect("the idle path armed");
    (p, r)
}

fn shape(lines: &[Line]) -> Vec<(bool, &'static str, u32)> {
    lines.iter().map(|l| (l.write, if l.write { "w" } else { "r" }, l.times)).collect()
}

#[test]
fn the_mall_configuration_is_linuxs_for_the_lit_hubp() {
    let (p, r) = rig();
    let b = blocks();
    let mall = &b.iter().find(|(c, _)| c.starts_with("mall")).expect("a mall block").1;
    let hubp0: Vec<Access> = mall.iter().filter(|l| l.name.starts_with("HUBP0_")).map(|l| if l.write { Access::W(l.byte, l.value) } else { Access::R(l.byte, l.value) }).collect();
    assert_eq!(hubp0.len(), 4, "two read-modify-writes");
    assert_eq!(p.hubps, [0], "the firmware lit HUBP0 alone");
    let log = r.ring.log();
    assert_eq!(&log[..4], hubp0.as_slice(), "HUBP0's MALL configuration as Linux's commit writes it (load lines 26204-26207)");
    assert_eq!(r.ring.mall(0), 0xa, "USE_MALL_SEL 2, MALL_PREF_CMD_TYPE 1");
    assert_eq!(r.ring.mall(1), 0, "an unlit HUBP is not touched");
    assert_eq!(r.plan.mall_sel, 2);
}

#[test]
fn the_stream_mask_goes_out_as_linuxs_word_and_wait() {
    let (_, r) = rig();
    let log = r.ring.log();
    let b = blocks();
    let mask = &b.iter().find(|(c, _)| c.starts_with("mask")).expect("a mask block").1;
    let gp = mask[0].byte;
    let mine: Vec<Access> = log[4..].iter().copied().filter(|a| matches!(a, Access::W(b, _) | Access::R(b, _) if *b == gp)).collect();
    assert_eq!(mine[0], Access::W(gp, 0x1008_0001), "status 1, IDLE_OPT_NOTIFY_STREAM_MASK, HUBP0's bit");
    let reads_of_word = mine[1..].iter().take_while(|a| **a == Access::R(gp, 0x1008_0001)).count() as u32;
    assert_eq!(reads_of_word, mask[1].times, "the same reads as the trace's first mask before its answer");
    assert_eq!(mine.last(), Some(&Access::R(gp, 0x0008_0001)), "taken: the word with status 0");
    assert_eq!(r.ring.streams(), Some(1));
    assert_eq!(r.ring.done(), [], "no inbox command at the arm");
}

/// Linux's four CAB commands: each block's shape is the engine's for the same pace.
#[test]
fn each_cab_command_has_the_traces_shape() {
    let b = blocks();
    let cabs: Vec<_> = b.iter().filter(|(c, _)| c.starts_with("cab")).collect();
    assert_eq!(cabs.len(), 4);
    for (i, (c, lines)) in cabs.iter().enumerate() {
        let allow = c.contains("-> OPTIMIZED_IDLE ");
        assert_eq!(allow, i % 2 == 0, "allow, leave, allow, leave: {c}");
        assert_eq!(lines[0].value, lines[1].value + 0x40, "the write pointer one entry on: {c}");
        assert_eq!(lines.last().map(|l| l.value), Some(lines[0].value), "the wait ends at the write pointer: {c}");
        let (p, r) = rig();
        r.ring.set(|k| k.rptr_after = lines[1].times);
        let at = r.ring.log().len();
        let now = p.e.now();
        if allow {
            r.idle.tick(now, || true);
            r.idle.tick(now + 4 * p.s.timing().period_ns(), || true);
        } else {
            r.idle.tick(now, || true);
            r.idle.tick(now + 4 * p.s.timing().period_ns(), || true);
            r.ring.set(|k| k.rptr_after = lines[1].times);
            drop(r.idle.busy(now + 5 * p.s.timing().period_ns()));
        }
        let log = r.ring.log();
        let last: Vec<Access> = log[at..].iter().copied().skip_while(|a| !allow && !matches!(a, Access::W(_, 0x80))).collect();
        let want_w = if allow { 0x40 } else { 0x80 };
        let mut got: Vec<(bool, &str, u32)> = Vec::new();
        for a in &last {
            match (a, got.last_mut()) {
                (Access::R(_, v), Some((false, _, n))) if *v == want_w - 0x40 => *n += 1,
                (Access::R(_, v), _) if *v == want_w - 0x40 => got.push((false, "r", 1)),
                (Access::R(_, v), _) if *v == want_w => got.push((false, "r", 1)),
                (Access::W(_, v), _) if *v == want_w => got.push((true, "w", 1)),
                _ => {}
            }
        }
        assert_eq!(got, shape(lines), "{c}: {last:x?}");
        assert_eq!(r.ring.done().last(), Some(&if allow { Sent::Fit(4) } else { Sent::NoIdle }), "{c}");
    }
}

#[test]
fn the_isms_way_into_idle_and_out() {
    let mut m = ism();
    let c = m.event(Event::EnterIdleRequested, 1_000);
    assert_eq!(c, [None, None], "ENTER commits nothing");
    assert_eq!(m.state, State::HysteresisWaiting);
    assert_eq!(m.hysteresis_at, Some(1_000 + 4 * F), "the zeroed history counts as short: 4 frames");
    assert_eq!(m.due(1_000 + 4 * F - 1), None);
    let c = m.event(Event::TimerElapsed, 1_000 + 4 * F);
    assert_eq!(m.state, State::OptimizedIdle);
    let c0 = c[0].expect("the allow");
    assert!(!c0.disallows() && c0.allows(), "commit(false, false)");
    assert_eq!(m.sso_at, Some(1_000 + 15 * F), "11 frames to the static screen step");
    let c = m.event(Event::ExitIdleRequested, 1_000 + 6 * F);
    let c0 = c[0].expect("the disallow");
    assert!(c0.disallows() && !c0.allows(), "commit(true, false)");
    assert_eq!(m.state, State::FullPowerRunning);
    assert_eq!((m.sso_at, m.hysteresis_at), (None, None));
    assert_eq!(m.records[0].duration_ns, 6 * F, "from ENTER to the exit");
}

#[test]
fn an_exit_in_the_hysteresis_aborts_and_commits_a_disallow_that_sends_nothing() {
    let (p, r) = rig();
    let t = p.e.now();
    r.idle.tick(t, || true);
    let at = r.ring.log().len();
    drop(r.idle.busy(t + F));
    assert_eq!(r.ring.log().len(), at, "TIMER_ABORTED: dc_allow_idle_optimizations(false) returns early");
    let rep = r.idle.report().expect("the report");
    assert_eq!(rep.state, "FULL_POWER_RUNNING");
    assert_eq!((rep.counts.allows, rep.counts.disallows, rep.sent), (0, 0, 0));
}

#[test]
fn eight_long_idles_give_an_immediate_allow() {
    let mut m = ism();
    let mut t = 10 * F;
    for _ in 0..8 {
        m.event(Event::EnterIdleRequested, t);
        if let Some(at) = m.hysteresis_at {
            m.event(Event::TimerElapsed, at);
        }
        t += 20 * F;
        m.event(Event::ExitIdleRequested, t);
        t += F;
    }
    m.event(Event::EnterIdleRequested, t);
    assert_eq!(m.state, State::OptimizedIdle, "no short period among the newest 8: delay 0, IMMEDIATE");
    let mut short = m.clone();
    short.event(Event::ExitIdleRequested, t + F);
    short.event(Event::EnterIdleRequested, t + 2 * F);
    assert_eq!(short.state, State::HysteresisWaiting, "one short period brings the 4 frames back");
}

#[test]
fn the_static_screen_step_is_a_disallow_then_an_allow() {
    let mut m = ism();
    m.event(Event::EnterIdleRequested, 0);
    m.event(Event::TimerElapsed, 4 * F);
    let c = m.event(Event::SsoTimerElapsed, 15 * F);
    let c0 = c[0].expect("commit(false, true)");
    assert!(c0.disallows() && c0.allows(), "allow_panel_sso: disallow first, then allow again (no PSR or Replay on an external monitor)");
    assert_eq!(m.state, State::OptimizedIdleSso);
    let c = m.event(Event::ExitIdleRequested, 20 * F);
    assert!(c[0].is_some_and(|c| c.disallows()));
    assert_eq!(m.state, State::FullPowerRunning);
    // On the rig: the SSO step sends NO_IDLE then FIT again, and the exit NO_IDLE.
    let (p, r) = rig();
    let (t, f) = (p.e.now(), p.s.timing().period_ns());
    r.idle.tick(t, || true);
    r.idle.tick(t + 4 * f, || true);
    r.idle.tick(t + 15 * f, || true);
    assert_eq!(r.ring.done(), [Sent::Fit(4), Sent::NoIdle, Sent::Fit(4)]);
    drop(r.idle.busy(t + 16 * f));
    assert_eq!(r.ring.done().last(), Some(&Sent::NoIdle));
}

#[test]
fn the_history_wraps_after_sixteen_records() {
    let mut m = ism();
    for i in 0..(HIST_LEN as u64 + 3) {
        m.event(Event::EnterIdleRequested, i * 100 * F);
        m.event(Event::ExitIdleRequested, i * 100 * F + 2 * F + i);
    }
    assert_eq!(m.next_record, 3, "the next record after 19 is the fourth slot");
    assert_eq!(m.records[2].duration_ns, 2 * F + 18);
    assert_eq!(m.records[3].duration_ns, 2 * F + 3, "the oldest kept");
}

#[test]
fn the_cursor_transitions_are_linuxs_table() {
    let mut m = ism();
    m.event(Event::BeginCursorUpdate, 0);
    assert_eq!(m.state, State::FullPowerBusy);
    m.event(Event::EnterIdleRequested, 1);
    assert_eq!(m.state, State::HysteresisBusy);
    m.event(Event::TimerElapsed, 2);
    assert_eq!(m.state, State::HysteresisBusy, "an event the table does not name changes nothing");
    m.event(Event::EndCursorUpdate, 3);
    assert_eq!(m.state, State::HysteresisWaiting);
}

/// The frame of the firmware's assumed mode sets the hysteresis: 4 and 11 frames of 2720 x 1481 at 241.5 MHz.
#[test]
fn the_frame_is_the_modes() {
    let (p, r) = rig();
    assert_eq!(r.plan.frame_ns, p.s.timing().period_ns());
    let f = r.plan.frame_ns;
    assert!((16_600_000..16_700_000).contains(&f), "{f}");
    let core = Core::new(r.plan);
    assert_eq!(core.ism.sso_delay(), 11 * f);
    assert_eq!(dcnidle::plan(&fakeidlerig::inputs(&p)).map(|p| p.ways), Ok(4));
    assert_eq!(Knobs::trace().rptr_after, 37);
}

/// The trace's two idles that reached OPTIMIZED_IDLE (trace-load lines 158993 to 159058 and 159663 to 159664, the
/// trace's 280 Hz mode): ENTER at 97.433326 and 97.465421 s, TIMER_ELAPSED at 97.449347 and 97.480606 s, an exit at
/// 97.454051 s between them. The ISM's deadline lies within 2 ms of each: Linux arms `nsecs_to_jiffies(delay)`, which
/// truncates to a jiffy, and the worker runs on a later tick. 3 or 5 frames would miss one of them.
#[test]
fn the_hysteresis_fits_the_traces_two_idles() {
    let mut m = Ism::new(Config::LINUX, 1_000_000_000 / 280);
    let ns = |us: u64| us * 1_000;
    m.event(Event::ExitIdleRequested, ns(97_383_784));
    for (enter, elapsed, exit) in [(97_433_326, 97_449_347, Some(97_454_051)), (97_465_421, 97_480_606, None)] {
        m.event(Event::EnterIdleRequested, ns(enter));
        let at = m.hysteresis_at.expect("the hysteresis is armed");
        assert!(at.abs_diff(ns(elapsed)) < 2_000_000, "{at} against the trace's {}", ns(elapsed));
        m.event(Event::TimerElapsed, ns(elapsed));
        assert_eq!(m.state, State::OptimizedIdle);
        if let Some(x) = exit {
            m.event(Event::ExitIdleRequested, ns(x));
        }
    }
}
