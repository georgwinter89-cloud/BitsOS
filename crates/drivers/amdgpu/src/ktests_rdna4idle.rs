//! Wave 58 (DI) in the kernel: DC's idle optimisation on the fake card (QEMU has none), with the kernel's heap, locks
//! and stack. The fake DMUB's ring (`fakedmubring`) takes only Linux's commands and paces them as the trace's
//! (`linuxseq/dcn/idle.txt`); the fake display refuses every flip write while the CAB is allowed. Each part is boxed
//! and its own function that is never inlined: the gate's release run holds every test to 48 KiB, and a command
//! reaches the card no deeper than a stage may (`STAGE_STACK`), as the idle thread is the same kind of thread.

use crate::rdna4::depth::below;
use crate::rdna4::fakedmubring::blocks;
use crate::rdna4::fakeflip::Access;
use crate::rdna4::fakeflippair as fp;
use crate::rdna4::fakeidlerig;
use crate::rdna4::fakemodel::{MC_BASE, STAGE_STACK, stack_at};
use alloc::boxed::Box;
use alloc::vec::Vec;
use ktest::kassert;
use rdna4_core::dmubcmd::Sent;

/// The arm and the first allow on the fake as Linux's run shows them: HUBP0's MALL configuration (load lines
/// 26204-26207), the stream mask with the trace's wait, then CAB FIT_IN_CAB with its 37 reads of the old pointer.
#[inline(never)]
fn fixture() -> ktest::TestResult {
    let p = Box::new(fp::pair(|_, _| {})?);
    let top = stack_at();
    let r = Box::new(fakeidlerig::rig(&p)?);
    let f = p.s.timing().period_ns();
    r.idle.tick(p.e.now(), || true);
    r.idle.tick(p.e.now() + 4 * f, || true);
    let depth = below(top, r.ring.deepest());
    let b = blocks();
    let mall: Vec<Access> = b.iter().find(|(c, _)| c.starts_with("mall")).ok_or("no mall block")?.1.iter().filter(|l| l.name.starts_with("HUBP0_")).map(|l| if l.write { Access::W(l.byte, l.value) } else { Access::R(l.byte, l.value) }).collect();
    let log = r.ring.log();
    kassert!(log.len() > 4 && log[..4] == mall[..], "the MALL configuration: {:x?}", &log[..log.len().min(4)]);
    let cab = &b.iter().find(|(c, _)| c.starts_with("cab")).ok_or("no cab block")?.1;
    let old = log.iter().filter(|a| matches!(a, Access::R(_, 0))).count() as u32;
    kassert!(log.contains(&Access::W(cab[0].byte, 0x40)) && old >= cab[1].times, "the allow's write pointer and its wait: {old} reads");
    kassert!(r.ring.done() == [Sent::Fit(4)] && r.ring.allowed() && r.ring.refused().is_empty(), "{:?} {:?}", r.ring.done(), r.ring.refused());
    kassert!(depth <= STAGE_STACK, "the idle path reached the card {depth} bytes deep, more than a stage's {STAGE_STACK}");
    Ok(())
}
ktest::ktest!("gx.rdna4.idle.fixture", Safe, fixture);

/// The pair with the idle path: idle at the static desktop, the flip's commit after the disallow lands on A1, the
/// hang's leave before A0 comes back, nothing refused.
#[inline(never)]
fn pair() -> ktest::TestResult {
    let p = Box::new(fp::pair(|_, _| {})?);
    let r = Box::new(fakeidlerig::rig(&p)?);
    let f = p.s.timing().period_ns();
    r.idle.tick(p.e.now(), || true);
    r.idle.tick(p.e.now() + 4 * f, || true);
    kassert!(r.ring.allowed(), "idle at the static desktop: {:?}", r.ring.refused());
    {
        let _busy = r.idle.busy(p.e.now());
        kassert!(!r.ring.allowed(), "the commit's exit did not disallow");
        p.flip_to(0x00ff_0000)?;
    }
    kassert!(p.shows(p.a1) && p.e.refused().is_empty(), "after the flip: {:x?} {:x?}", p.shown(), p.e.refused());
    r.idle.tick(p.e.now(), || true);
    r.idle.tick(p.e.now() + 4 * f, || true);
    kassert!(r.ring.allowed(), "idle again");
    r.idle.leave(p.e.now(), "the card hung")?;
    p.s.restore().map_err(crate::scanout::reg_error_text)?;
    p.e.advance(f);
    kassert!(p.shows(MC_BASE) && !r.ring.allowed(), "A0 after the hang's leave: {:x?}", p.shown());
    kassert!(r.ring.done() == [Sent::Fit(4), Sent::NoIdle, Sent::Fit(4), Sent::NoIdle], "{:?}", r.ring.done());
    Ok(())
}
ktest::ktest!("gx.rdna4.idle.pair", Safe, pair);
