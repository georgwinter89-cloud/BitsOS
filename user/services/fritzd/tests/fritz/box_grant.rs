//! The free time (plan/spec/tv-block.md 4.3): a timed grant ends with a block, also at shutdown and at the next
//! start whatever the clock says; "bis auf Weiteres" survives a restart; a block that fails is tried again every
//! 30 s with the error shown.

use crate::common::*;
use std::time::Duration;

/// At its time the grant blocks the TV (read back), and fritz.state no longer holds it.
#[test]
fn a_grant_that_ends_blocks() {
    let fake = fake();
    let d = dir("ends");
    let c = Clock::new();
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(0));
    core.free(Some(T0 + 1800), c.at(0)).unwrap();
    assert_eq!((core.state().blocked, core.state().until), (Some(false), Some(T0 + 1800)));
    assert_eq!(file(&d).lines().last(), Some(format!("free {} {T0}", T0 + 1800).as_str()));
    core.tick(c.at(1799));
    assert!(!fake.dev(TV).disallow);
    core.tick(c.at(1800));
    assert!(fake.dev(TV).disallow);
    assert_eq!((core.state().blocked, core.state().until, core.state().error.as_deref()), (Some(true), None, None));
    assert!(!file(&d).contains("free"));
    assert!(core.free(Some(T0 + 1800 + 24 * 3600 + 1), c.at(1800)).unwrap_err().contains("24 Stunden"));
    assert!(core.free(Some(T0), c.at(1800)).unwrap_err().contains("vorbei"));
}

/// A restart with a timed grant in fritz.state blocks at once, though the clock says the time still runs (V2 may
/// start without a trustworthy clock; a crash skipped the SIGTERM).
#[test]
fn a_restart_with_a_timed_grant_blocks() {
    let fake = fake();
    let d = dir("restart-timed");
    let c = Clock::new();
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(0));
    core.free(Some(T0 + 3600), c.at(0)).unwrap();
    drop(core);
    assert!(!fake.dev(TV).disallow);
    let (core, lines) = start(&fake, &d, cfg("geheim"), c.at(10));
    assert!(fake.dev(TV).disallow);
    assert_eq!((core.state().blocked, core.state().until), (Some(true), None));
    assert!(!file(&d).contains("free"));
    assert!(lines.lock().unwrap().iter().any(|l| l.starts_with("fritzd grant.ended_at_start")));
}

/// A fritz.state that does not read may have held a timed grant: the start says so and blocks the TV (read back).
#[test]
fn an_unreadable_state_file_blocks_at_start() {
    let fake = fake();
    let d = dir("unreadable");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("fritz.state"), "free soon\n").unwrap();
    let c = Clock::new();
    let (core, lines) = start(&fake, &d, cfg("geheim"), c.at(0));
    assert!(fake.dev(TV).disallow);
    assert_eq!(core.state().blocked, Some(true));
    assert!(lines.lock().unwrap().iter().any(|l| l.starts_with("fritzd state.unreadable")));
}

/// Another TV chosen while a free time runs ends that free time with the TV chosen before blocked: no device is
/// left free that the bar no longer shows and no later block reaches.
#[test]
fn another_tv_chosen_during_a_free_time_blocks_the_one_before() {
    let fake = fake();
    let d = dir("tv-changed");
    let c = Clock::new();
    let (mut core, lines) = start(&fake, &d, cfg("geheim"), c.at(0));
    core.free(Some(T0 + 3600), c.at(0)).unwrap();
    let mut other = cfg("geheim");
    other.tv = Some(OTHER.into());
    core.set_config(other, c.at(10));
    assert!(fake.dev(TV).disallow);
    assert!(!fake.dev(OTHER).disallow, "the newly chosen device is left as the box has it");
    assert!(!file(&d).contains("free"));
    assert_eq!(core.state().tv.as_ref().map(|t| t.mac.as_str()), Some(OTHER));
    assert_eq!((core.state().blocked, core.state().until), (Some(false), None));
    assert!(lines.lock().unwrap().iter().any(|l| l.starts_with("fritzd grant.ended_by_tv_change")));
}

/// The loop sleeps until the next poll when no timed grant runs (no wake-up every second for nothing) and at most a
/// second while one runs (its end is wall time); red if the one-second cap holds always or never.
#[test]
fn the_loop_wakes_each_second_only_while_a_timed_grant_runs() {
    let fake = fake();
    let c = Clock::new();
    let (mut core, _) = start(&fake, &dir("wait"), cfg("geheim"), c.at(0));
    assert!(core.wait(c.at(0)) > Duration::from_secs(1), "no grant: {:?}", core.wait(c.at(0)));
    core.free(None, c.at(0)).unwrap();
    assert!(core.wait(c.at(0)) > Duration::from_secs(1), "bis auf Weiteres: {:?}", core.wait(c.at(0)));
    core.free(Some(T0 + 600), c.at(0)).unwrap();
    assert!(core.wait(c.at(0)) <= Duration::from_secs(1), "timed grant: {:?}", core.wait(c.at(0)));
    core.tick(c.at(600));
    assert!(fake.dev(TV).disallow);
    assert!(core.wait(c.at(600)) > Duration::from_secs(1), "after its end: {:?}", core.wait(c.at(600)));
}

/// A timed grant that ended while the box is gone stays saved until its block works, but nothing waits on the wall
/// clock any more: the loop sleeps until the retry, not a second (red if the cap still holds for the saved grant).
#[test]
fn a_grant_whose_block_failed_waits_for_the_retry_not_each_second() {
    let fake = fake();
    let d = dir("wait-retry");
    let c = Clock::new();
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(0));
    core.free(Some(T0 + 600), c.at(0)).unwrap();
    fake.set_up(false);
    core.tick(c.at(600));
    assert!(file(&d).contains(&format!("free {} ", T0 + 600)), "kept until the block works");
    let w = core.wait(c.at(600));
    assert!(w > Duration::from_secs(1) && w <= fritzd::core::RETRY, "after the failed block: {w:?}");
    fake.set_up(true);
    core.tick(c.at(630));
    assert!(fake.dev(TV).disallow);
}

/// "bis auf Weiteres" survives a restart: nothing is blocked at start, the state says free without a time.
#[test]
fn until_further_notice_survives_a_restart() {
    let fake = fake();
    let d = dir("restart-forever");
    let c = Clock::new();
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(0));
    core.free(None, c.at(0)).unwrap();
    drop(core);
    let before = changes(&fake).len();
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(100_000));
    assert_eq!(changes(&fake).len(), before, "no change at start");
    assert_eq!((core.state().blocked, core.state().until), (Some(false), None));
    assert!(file(&d).contains("free forever"));
    core.shutdown(c.at(100_001));
    assert!(!fake.dev(TV).disallow, "a shutdown keeps it free too");
}

/// SIGTERM's path: a running timed grant ends with one block and leaves fritz.state; when the box does not answer,
/// the grant stays in the file so the next start blocks.
#[test]
fn shutdown_with_a_timed_grant_blocks() {
    let fake = fake();
    let d = dir("shutdown");
    let c = Clock::new();
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(0));
    core.free(Some(T0 + 3600), c.at(0)).unwrap();
    core.shutdown(c.at(5));
    assert!(fake.dev(TV).disallow);
    assert!(!file(&d).contains("free"));
    let (mut core, _) = start(&fake, &d, cfg("geheim"), c.at(10));
    core.free(Some(T0 + 3600), c.at(10)).unwrap();
    fake.set_up(false);
    core.shutdown(c.at(11));
    assert!(file(&d).contains(&format!("free {} ", T0 + 3600)), "kept for the next start");
    fake.set_up(true);
    start(&fake, &d, cfg("geheim"), c.at(20));
    assert!(fake.dev(TV).disallow);
}

/// A grant that ends while the box is gone: the grey state, a new try every 30 s (not before), then the block and
/// the error gone.
#[test]
fn a_failed_block_is_tried_again_every_30_s() {
    let fake = fake();
    let c = Clock::new();
    let (mut core, lines) = start(&fake, &dir("retry"), cfg("geheim"), c.at(0));
    core.free(Some(T0 + 600), c.at(0)).unwrap();
    fake.set_up(false);
    core.tick(c.at(600));
    assert!(core.state().error.as_deref().is_some_and(|e| e.starts_with("Fritzbox nicht erreichbar")));
    fake.set_up(true);
    let conns = fake.st.lock().unwrap().conns;
    core.tick(c.at(605));
    assert!(!fake.dev(TV).disallow, "no new try before 30 s");
    assert!(core.state().error.is_some(), "the poll does not clear the error while the block is due");
    assert!(fake.st.lock().unwrap().conns > conns, "the poll went on meanwhile");
    core.tick(c.at(630));
    assert!(fake.dev(TV).disallow);
    assert_eq!((core.state().blocked, core.state().error.as_deref()), (Some(true), None));
    assert!(lines.lock().unwrap().iter().any(|l| l.starts_with("fritzd grant.block_failed")));
}
