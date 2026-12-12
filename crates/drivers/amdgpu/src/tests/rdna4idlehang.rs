//! Wave 58 (DI): the hang and the Reload leave idle before the display's registers are written again. The hang's
//! `leave` sends the disallow and stops the path, so the restore of A0 lands (the fake display refuses it while the
//! CAB is allowed); the Reload's hook sends the disallow under the lock when it gets it, and with the card's own
//! pointers when a holder stopped mid-command (the other CPUs are parked at a Reload).

use crate::rdna4::fakeflippair::{self as fp, Pair};
use crate::rdna4::fakeidlerig::{self, Rig};
use crate::rdna4::fakemodel::MC_BASE;
use crate::rdna4::idleio::Bus;
use rdna4_core::dmubcmd::Sent;
use std::sync::mpsc;

fn idle_rig() -> (Pair, Rig) {
    let p = fp::pair(|_, _| {}).expect("the pair");
    let r = fakeidlerig::rig(&p).expect("the idle path");
    let f = p.s.timing().period_ns();
    let src = std::vec![3u32; (fp::W * fp::H) as usize];
    let b = p.s.begin(&src, fp::W).expect("begin");
    devmodel::display::DisplayDevice::present(b, &src, fp::W, (0, 0, fp::W, fp::H)).expect("present");
    let seq = p.s.commit().expect("a flip to A1 before idle");
    p.s.wait(seq).expect("it lands");
    r.idle.tick(p.e.now(), || true);
    r.idle.tick(p.e.now() + 4 * f, || true);
    assert!(r.ring.allowed());
    (p, r)
}

#[test]
fn the_hang_leaves_idle_before_the_picture_is_given_back() {
    let (p, r) = idle_rig();
    assert!(p.s.restore().is_err(), "the display refuses A0 while the CAB is allowed: the order matters");
    let (p, r2) = idle_rig();
    drop(r);
    assert_eq!(r2.idle.leave(p.e.now(), "the card hung"), Ok(()));
    assert!(!r2.ring.allowed());
    assert_eq!(r2.ring.done().last(), Some(&Sent::NoIdle));
    p.s.restore().expect("A0 back once idle was left");
    p.e.advance(p.s.timing().period_ns());
    assert!(p.shows(MC_BASE), "{:x?}", p.shown());
    let rep = r2.idle.report().expect("the report");
    assert_eq!(rep.stopped.as_deref(), Some("the card hung"));
    assert_eq!(r2.idle.tick(p.e.now() + 100 * p.s.timing().period_ns(), || true), None, "no idle after the hang");
}

#[test]
fn the_reload_sends_the_disallow_under_the_lock() {
    let (_, r) = idle_rig();
    let mut spare = Bus::new(r.ring.clone(), r.inbox.clone(), fakeidlerig::places(1).expect("places"), r.plan.allow, |_| {});
    let at = r.ring.log().len();
    r.idle.quiesce(&mut spare);
    assert!(!r.ring.allowed());
    assert_eq!(r.ring.done().last(), Some(&Sent::NoIdle));
    assert!(r.ring.log()[at..].iter().all(|a| !matches!(a, crate::rdna4::fakeflip::Access::R(b, _) if *b == fakeidlerig::places(1).expect("places").wptr)), "the software ring was used, not the card's pointer");
    assert_eq!(r.idle.report().and_then(|x| x.stopped), Some(std::string::String::from("the Reload")));
}

#[test]
fn the_reload_goes_by_the_cards_pointers_past_a_holder_that_stopped() {
    let (p, r) = idle_rig();
    let r: &'static Rig = std::boxed::Box::leak(std::boxed::Box::new(r));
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
    let mut spare = Bus::new(r.ring.clone(), r.inbox.clone(), fakeidlerig::places(1).expect("places"), r.plan.allow, |_| {});
    r.idle.quiesce(&mut spare);
    assert!(!r.ring.allowed(), "the disallow went out at the card's pointers: {:?}", r.ring.refused());
    assert_eq!(r.ring.pointers(), (0x80, 0x80), "after the allow at 0x40, the disallow's entry");
    hold.0.send(()).expect("release the holder");
    assert!(holder.join().is_ok(), "the holder ends");
}

/// The kernel's wiring, which no fake reaches (`flipoff::give_up` and the Reload hooks are statics of the boot):
/// the hang leaves idle before it gives A0 back, the step registers the Reload hook, and the step `idle` runs after
/// the step `flip`, whose attach registers the flip's hook (hooks run newest first: idle's before the flip's).
#[test]
fn the_hang_and_the_reload_leave_idle_first_in_the_kernels_wiring() {
    let code = |text: &'static str| -> std::string::String { text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<std::vec::Vec<_>>().join("\n") };
    let off = code(include_str!("../rdna4/flipoff.rs"));
    let give_up = &off[off.find("pub fn give_up()").expect("give_up")..];
    let (leave, restore) = (give_up.find("cardidle::leave_for_hang()"), give_up.find("pair.restore()"));
    assert!(leave.zip(restore).is_some_and(|(l, r)| l < r), "the hang must leave idle before the restore of A0");
    let idle = code(include_str!("../rdna4/cardidle.rs"));
    let up = &idle[idle.find("pub fn up(").expect("up")..idle.find("fn build(").expect("build")];
    assert!(up.contains("devmodel::register_quiesce(Arc::new(IdleQuiesce"), "the step registers the Reload hook");
    assert!(idle.contains("\"amdgpu.rdna4.idle\""));
    let flip = code(include_str!("../rdna4/cardflip.rs"));
    assert!(flip.contains("devmodel::register_quiesce(Arc::new(CardQuiesce))"), "the flip's hook at its attach");
    let steps = code(include_str!("../rdna4/cardup.rs"));
    let (f, i) = (steps.find("s.flip(&rt)"), steps.find("s.idle()"));
    assert!(f.zip(i).is_some_and(|(f, i)| f < i), "the step idle after the step flip");
}
