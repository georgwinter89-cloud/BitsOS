//! Wave 58 (DI): the flip's calls and DC's idle optimisation on the fake card. Every call that writes a display
//! register or the shown buffer leaves idle first (the fake flip engine refuses every write while the fake DMUB's CAB
//! is allowed, so a flip that lands proves it); the calls that only read or fill the hidden buffer send nothing; the
//! thread's ENTER waits for nothing inside and the last flip landed; nothing goes to the inbox before the stream mask
//! was taken.

use crate::rdna4::dcnflip::Dcn401;
use crate::rdna4::dcnflipbus::Listed;
use crate::rdna4::dcnscan::CardScanout;
use crate::rdna4::fakedmubring::{FakeRing, Knobs};
use crate::rdna4::fakeflip::{EngineClock, FlipEngine, RamVram};
use crate::rdna4::fakeflippair::{self as fp, Pair};
use crate::rdna4::fakeidlerig::{self, Rig, RigIdle};
use crate::rdna4::idleflip::IdleFlip;
use crate::scanflip::Flips;
use gopfb::fbdev::flip::{FlipError, ScanoutFlip};
use rdna4_core::dmubcmd::Sent;
use std::sync::{Arc, OnceLock};

static PAIR: OnceLock<Pair> = OnceLock::new();
static RIG: OnceLock<Rig> = OnceLock::new();

fn pair() -> Option<&'static CardScanout<Arc<FlipEngine>, EngineClock>> {
    PAIR.get().map(|p| &p.s)
}
fn idle() -> Option<&'static RigIdle> {
    RIG.get().map(|r| &r.idle)
}
fn now() -> u64 {
    PAIR.get().map_or(0, |p| p.e.now())
}

type Inner = Flips<Listed<Arc<FlipEngine>>, EngineClock, Dcn401>;
static FLIPS: Inner = Flips::new(pair);
static ENGINE: IdleFlip<Inner, Arc<FakeRing>, Arc<RamVram>> = IdleFlip::new(&FLIPS, idle, now);

/// To OPTIMIZED_IDLE: ENTER with nothing inside, then the 4 frames of the zeroed history.
fn into_idle(p: &Pair, i: &RigIdle) {
    let f = p.s.timing().period_ns();
    i.tick(p.e.now(), || true);
    p.e.advance(4 * f);
    i.tick(p.e.now(), || true);
}

#[test]
fn each_call_that_writes_the_display_leaves_idle_first() {
    let p = PAIR.get_or_init(|| fp::pair(|_, _| {}).expect("the pair"));
    let r = RIG.get_or_init(|| fakeidlerig::rig(p).expect("the idle path"));
    into_idle(p, &r.idle);
    assert!(r.ring.allowed(), "the CAB is allowed at the static desktop: {:?}", r.ring.refused());
    assert_eq!(r.ring.ways(), Some(4));
    let sent = r.ring.done().len();
    let src = std::vec![0x0012_3456u32; (fp::W * fp::H) as usize];
    let d = ENGINE.begin(&src, fp::W).expect("begin");
    d.present(&src, fp::W, (0, 0, fp::W, fp::H)).expect("present into the hidden buffer");
    assert!(ENGINE.vblank().is_some() && ENGINE.shown() == Some(0));
    assert_eq!(r.ring.done().len(), sent, "begin, the hidden buffer, the vblank and the shown look send nothing");
    let seq = ENGINE.commit().expect("the commit");
    assert_eq!(r.ring.done()[sent..], [Sent::NoIdle], "the disallow before the flip's first write");
    assert!(p.e.refused().is_empty(), "no flip write met an allowed CAB: {:x?}", p.e.refused());
    ENGINE.wait(seq).expect("the flip lands");
    assert!(p.shows(p.a1));
    assert_eq!(r.ring.done().len(), sent + 1, "the wait sends nothing");
    // The thread's look once the flip landed: idle again after the hysteresis, then a present into the shown buffer.
    into_idle(p, &r.idle);
    assert!(r.ring.allowed());
    ENGINE.present_shown(&src, fp::W, (0, 0, 2, 2)).expect("a present into the shown buffer");
    assert!(!r.ring.allowed(), "the CPU's write into the shown buffer left idle first");
    into_idle(p, &r.idle);
    let f = ENGINE.direct_begin().expect("direct_begin");
    assert!(r.ring.allowed(), "direct_begin sends nothing");
    let seq = ENGINE.direct_flip(f.window).expect("the direct flip");
    assert!(!r.ring.allowed());
    ENGINE.wait(seq).expect("the direct flip lands");
    assert!(p.e.refused().is_empty(), "{:x?}", p.e.refused());
    assert!(r.ring.refused().is_empty(), "{:?}", r.ring.refused());
    let rep = r.idle.report().expect("the report");
    assert_eq!((rep.counts.allows, rep.counts.disallows), (3, 3), "{}", rep.text());
    assert!(rep.text().contains("the picture fits in the CAB") && rep.text().contains("refused accesses 0"), "{}", rep.text());
}

#[test]
fn the_fake_refuses_a_flip_while_idle_is_allowed() {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let r = fakeidlerig::rig(&p).expect("the idle path");
    into_idle(&p, &r.idle);
    let src = std::vec![1u32; (fp::W * fp::H) as usize];
    p.s.begin(&src, fp::W).expect("begin");
    assert_eq!(p.s.commit(), Err(FlipError::Late), "a commit past the idle path is refused by the display");
    assert!(!p.e.refused().is_empty());
}

#[test]
fn the_thread_enters_only_with_nothing_inside_and_the_last_flip_landed() {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let r = fakeidlerig::rig(&p).expect("the idle path");
    let (t, f) = (p.e.now(), p.s.timing().period_ns());
    let busy = r.idle.busy(t);
    r.idle.tick(t, || true);
    r.idle.tick(t + 10 * f, || true);
    assert_eq!(r.idle.report().map(|x| x.state), Some("FULL_POWER_RUNNING"), "a call inside keeps it out");
    drop(busy);
    r.idle.tick(t + 10 * f, || false);
    assert_eq!(r.idle.report().map(|x| x.state), Some("FULL_POWER_RUNNING"), "a flip ordered since the thread's wait");
    r.idle.tick(t + 10 * f, || true);
    assert_eq!(r.idle.report().map(|x| x.state), Some("HYSTERESIS_WAITING"));
    // A flip that races the timer: its exit aborts the hysteresis, nothing is sent.
    drop(r.idle.busy(t + 12 * f));
    r.idle.tick(t + 14 * f + 1, || false);
    assert!(r.ring.done().is_empty(), "{:?}", r.ring.done());
}

#[test]
fn nothing_goes_into_the_inbox_before_the_stream_mask_was_taken() {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let mut k = Knobs::trace();
    k.gpint_stuck = true;
    let r = fakeidlerig::rig_with(&p, &fakeidlerig::inputs(&p), k);
    assert!(r.as_ref().is_err_and(|e| e.contains("the stream mask")), "{:?}", r.as_ref().err());
    // And the fake itself refuses a CAB allow sent past the mask.
    let (ring, inbox, at) = fakeidlerig::ring(&p, Knobs::trace()).expect("the ring");
    let plan = crate::rdna4::dcnidle::plan(&fakeidlerig::inputs(&p)).expect("the plan");
    let mut bus = crate::rdna4::idleio::Bus::new(ring.clone(), inbox, at, plan.allow, |_| {});
    let mut core = crate::rdna4::dcnidle::Core::new(plan);
    core.tick(&mut bus, 0, true, true);
    core.tick(&mut bus, 4 * p.s.timing().period_ns(), true, true);
    assert!(ring.refused().iter().any(|w| w.contains("before the stream mask")), "{:?}", ring.refused());
    assert!(!ring.allowed());
}
