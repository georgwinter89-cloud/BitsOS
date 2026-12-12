//! Wave 58 (DI): what a fault leaves. A command whose write pointer went out but whose answer was not Linux's leaves
//! the CAB's state unknown (the DMUB may still take it): the next exit sends the disallow once more, a disallow not
//! taken either marks it lost and sends nothing more from the flips, the hang and the Reload try again. A `Busy`'s
//! drop takes no lock (a present may run where nothing may wait). The bus and the fake DMUB refuse what Linux would
//! not send: a GPINT word that is not the lit pipes' stream mask, a FIT_IN_CAB while a lit HUBP does not fetch from
//! the MALL or with other ways than the plan's.

use crate::rdna4::dcnidle::Cab;
use crate::rdna4::dmubinbox::InboxIo;
use crate::rdna4::fakedmubring::Knobs;
use crate::rdna4::fakeflippair::{self as fp, Pair};
use crate::rdna4::fakeidlerig::{self, Rig};
use crate::rdna4::idleio::Bus;
use crate::rdna4::runhw::RegIo;
use crate::rdna4::dmubinbox::{Fault, Ring};
use crate::rdna4::vramio::Vram;
use rdna4_core::dmubcmd::{self, Cab as CabSub, GPINT_STREAM_MASK, Sent, allow_for, gpint};
use std::sync::mpsc;
use std::time::Duration;

fn rig(k: impl FnOnce(&mut Knobs)) -> (Pair, Rig) {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let r = fakeidlerig::rig(&p).expect("the idle path armed");
    r.ring.set(k);
    (p, r)
}

/// ENTER and the hysteresis: the first allow goes out.
fn allow(p: &Pair, r: &Rig) {
    let f = p.s.timing().period_ns();
    r.idle.tick(p.e.now(), || true);
    r.idle.tick(p.e.now() + 4 * f, || true);
}

fn cab(r: &Rig) -> Cab {
    r.idle.report().expect("the report").cab
}

#[test]
fn an_allow_the_dmub_takes_late_is_disallowed_at_the_next_exit() {
    let (p, r) = rig(|k| k.stuck = true);
    allow(&p, &r);
    let rep = r.idle.report().expect("the report");
    assert_eq!(rep.cab, Cab::Unknown, "{rep:?}");
    assert!(rep.stopped.as_ref().is_some_and(|w| w.contains("the CAB's state is not known")), "{rep:?}");
    // The DMUB comes back: it takes the allow, then the disallow the exit sends once more.
    r.ring.set(|k| k.stuck = false);
    drop(r.idle.busy(p.e.now()));
    assert_eq!(cab(&r), Cab::Off);
    assert_eq!(r.ring.done(), [Sent::Fit(4), Sent::NoIdle]);
    assert!(!r.ring.allowed(), "the flips after the stop meet no allowed CAB");
    let at = r.ring.log().len();
    drop(r.idle.busy(p.e.now()));
    assert_eq!(r.ring.log().len(), at, "once off, a stopped path sends nothing");
}

#[test]
fn a_disallow_not_taken_either_is_lost_and_only_the_hang_and_the_reload_try_again() {
    let (p, r) = rig(|k| k.stuck = true);
    allow(&p, &r);
    drop(r.idle.busy(p.e.now()));
    assert_eq!(cab(&r), Cab::Lost);
    let at = r.ring.log().len();
    drop(r.idle.busy(p.e.now()));
    drop(r.idle.busy_try(p.e.now()));
    assert_eq!(r.ring.log().len(), at, "the flips do not wait for a DMUB that took nothing twice");
    let left = r.idle.leave(p.e.now(), "the card hung");
    assert!(left.as_ref().is_err_and(|w| w.contains("the CAB is lost")), "{left:?}");
    assert!(r.ring.log().len() > at, "the hang tried once more");
    r.ring.set(|k| k.stuck = false);
    let mut spare = Bus::new(r.ring.clone(), r.inbox.clone(), fakeidlerig::places(fakeidlerig::lit(&p)).expect("places"), r.plan.allow, |_| {});
    r.idle.quiesce(&mut spare);
    assert_eq!(cab(&r), Cab::Off, "the Reload's disallow, stopped or not");
    assert!(!r.ring.allowed());
}

/// The hang on a DMUB that stops answering while the CAB is on: one disallow, one wait, then the picture goes back
/// (the CAB's state unknown); the Reload sends it once more.
#[test]
fn a_hang_waits_for_the_dmub_once() {
    let (p, r) = rig(|_| {});
    allow(&p, &r);
    assert_eq!(cab(&r), Cab::On);
    r.ring.set(|k| k.stuck = true);
    let at = fakeidlerig::places(fakeidlerig::lit(&p)).expect("places");
    let before = r.ring.log().len();
    let left = r.idle.leave(p.e.now(), "the card hung");
    assert!(left.as_ref().is_err_and(|w| w.contains("the CAB is unknown")), "{left:?}");
    let pointers = r.ring.log()[before..].iter().filter(|a| matches!(a, crate::rdna4::fakeflip::Access::W(b, _) if *b == at.wptr)).count();
    assert_eq!(pointers, 1, "the disallow went out once");
    r.ring.set(|k| k.stuck = false);
    let mut spare = Bus::new(r.ring.clone(), r.inbox.clone(), at, r.plan.allow, |_| {});
    r.idle.quiesce(&mut spare);
    assert_eq!(cab(&r), Cab::Off, "the Reload's disallow");
}

#[test]
fn a_busy_drop_takes_no_lock() {
    let (p, r) = rig(|_| {});
    let r: &'static Rig = std::boxed::Box::leak(std::boxed::Box::new(r));
    let busy = r.idle.busy_try(p.e.now());
    let (held, hold) = (mpsc::channel::<()>(), mpsc::channel::<()>());
    let (tell, wait) = (held.0, hold.1);
    let now = p.e.now();
    let holder = std::thread::spawn(move || {
        r.idle.tick(now, || {
            tell.send(()).expect("say held");
            wait.recv().expect("released");
            false
        })
    });
    held.1.recv().expect("the lock is held");
    let (done, dropped) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        drop(busy);
        done.send(()).expect("say dropped");
    });
    let ok = dropped.recv_timeout(Duration::from_secs(10));
    hold.0.send(()).expect("release the holder");
    assert!(ok.is_ok(), "the drop waited for the lock's holder");
    assert!(holder.join().is_ok());
}

#[test]
fn the_bus_lets_only_the_lit_pipes_stream_mask_into_gpint() {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let (ring, inbox, at) = fakeidlerig::ring(&p, Knobs::trace()).expect("the ring");
    let mut bus = Bus::new(ring.clone(), inbox, at, rdna4_core::dmubcmd::allow_for(4), |_| {});
    assert!(!bus.set_gpint(gpint(GPINT_STREAM_MASK, at.lit ^ 0x8)), "another pipe mask");
    assert!(!bus.set_gpint(gpint(GPINT_STREAM_MASK + 1, at.lit)), "another GPINT command");
    assert!(!bus.set_gpint(gpint(GPINT_STREAM_MASK, at.lit) & !(1 << 28)), "the word without its status");
    assert_eq!(bus.refused(), 3);
    assert!(ring.log().is_empty() && ring.refused().is_empty(), "nothing reached the card: {:?}", ring.log());
    assert!(bus.set_gpint(gpint(GPINT_STREAM_MASK, at.lit)));
}

#[test]
fn the_bus_lets_only_the_plans_allow_and_the_disallow_into_the_ring() {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let (ring, inbox, at) = fakeidlerig::ring(&p, Knobs::trace()).expect("the ring");
    let plan = crate::rdna4::dcnidle::plan(&fakeidlerig::inputs(&p)).expect("the plan");
    assert_eq!(plan.allow, allow_for(4));
    let mut bus = Bus::new(ring.clone(), inbox.clone(), at, plan.allow, |_| {});
    let mut r = Ring::new();
    for other in [allow_for(3), allow_for(16), dmubcmd::cab(CabSub::NotFitInCab, 0)] {
        assert_eq!(r.run(&mut bus, &other), Err(Fault::Bus("inbox1's window")), "{:02x?}", &other[..6]);
    }
    assert_eq!((bus.refused(), r), (3, Ring::new()), "refused, the ring's pointers unmoved");
    let mut first = [0u8; 64];
    assert!(inbox.read(0, &mut first) && first == [0u8; 64], "nothing went into the inbox");
    assert!(ring.log().is_empty(), "nothing reached the card: {:?}", ring.log());
    assert!(r.run(&mut bus, &crate::rdna4::dcnidle::off()).is_ok(), "the disallow");
    assert!(r.run(&mut bus, &plan.allow).is_ok(), "the plan's allow goes in");
    assert!(ring.refused().iter().any(|w| w.contains("before the stream mask")), "and reached the fake DMUB: {:?}", ring.refused());
    assert_eq!(bus.refused(), 3);
}

#[test]
fn the_fake_dmub_refuses_a_fit_before_the_mall_configuration_or_with_other_ways() {
    let (p, r) = rig(|_| {});
    let at = fakeidlerig::places(fakeidlerig::lit(&p)).expect("places");
    let h = (0..4).find(|h| at.lit & 1 << h != 0).expect("a lit HUBP");
    assert!(RegIo::write32(&*r.ring, at.mall[h], 0), "the HUBP back to no MALL");
    allow(&p, &r);
    assert!(r.ring.refused().iter().any(|w| w.contains("USE_MALL_SEL")), "{:?}", r.ring.refused());
    assert!(!r.ring.allowed());
    let (p, r) = rig(|k| k.ways = Some(5));
    allow(&p, &r);
    assert!(r.ring.refused().iter().any(|w| w.contains("the plan's are")), "{:?}", r.ring.refused());
    assert!(!r.ring.allowed());
    let (p, r) = rig(|_| {});
    allow(&p, &r);
    assert!(r.ring.allowed() && r.ring.refused().is_empty(), "the plan's 4 ways after the MALL configuration: {:?}", r.ring.refused());
}
