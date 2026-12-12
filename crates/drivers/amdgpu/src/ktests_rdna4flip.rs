//! Wave 46 (DF) in the kernel: the RX 9070 XT's flip on the fake card (QEMU has none), with the kernel's heap,
//! locks and stack. The engine (`fakeflip`) takes only flip.txt's writes; no part of the model is written. Each part
//! is boxed and its own function that is never inlined: the gate's release run holds every test to 48 KiB, and a
//! flip reaches the card no deeper than a stage may (`STAGE_STACK`), as it runs on the same kind of thread.

use crate::attach::Pipe;
use crate::flip::{Seq, Types};
use crate::rdna4::dcnflip::Dcn401;
use crate::rdna4::dcnflipbus::Listed;
use crate::rdna4::dcnflipmap::FlipMap;
use crate::rdna4::depth::below;
use crate::rdna4::fakeflip::odm_two;
use crate::rdna4::fakeflippair::{self as fp, FROM, TO};
use crate::rdna4::fakemodel::{MC_BASE, STAGE_STACK, stack_at};
use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;
use ktest::kassert;

#[inline(never)]
fn fixture_once(hubps: [bool; 4]) -> ktest::TestResult {
    let disc = Box::new(fp::disc()?);
    let map = FlipMap::new(&fp::dcn_map(&disc)?).ok_or("the flip's registers have no place")?;
    let e = fp::fixture(map, hubps);
    let bus = Box::new(Listed::new(e.clone(), map.lists(0, hubps)));
    let pipes: Vec<Pipe> = (0..4).filter(|p| hubps[*p]).map(|p| Pipe { hubp: p as u8, otg: 0, flip_type: 0, address: FROM }).collect();
    let seq = Dcn401 { map };
    let top = stack_at();
    let o = seq.order(&*bus, &pipes, TO, Types::Vsync).map_err(|e| format!("the order: {e:?}"))?;
    let landed = seq.landed(&*bus, &pipes, TO).map_err(|e| format!("the landing check: {e:?}"))?;
    let depth = below(top, e.deepest());
    kassert!(o.lock_seen && !landed, "lock seen {}, landed before the vblank {landed}", o.lock_seen);
    let (got, want) = (e.log(), fp::fixture_log(hubps));
    let at = got.iter().zip(&want).position(|(a, b)| a != b);
    kassert!(got == want, "{} accesses against flip.txt's {}, first difference at {at:?}", got.len(), want.len());
    kassert!(bus.refused() == 0 && e.refused().is_empty() && e.triggers() == 1, "refused {} / {:x?}", bus.refused(), e.refused());
    kassert!(depth <= STAGE_STACK, "the flip reached the card {depth} bytes deep, more than a stage's {STAGE_STACK}");
    Ok(())
}

/// One flip on the engine as kwin's flip found the card: every access equals flip.txt's, for its two HUBPs and for
/// the firmware's one.
fn fixture() -> ktest::TestResult {
    fixture_once([true, true, false, false])?;
    fixture_once([true, false, false, false])
}
ktest::ktest!("gx.rdna4.flip.fixture", Safe, fixture);

#[inline(never)]
fn pair_once(two: bool) -> ktest::TestResult {
    let r = Box::new(if two { fp::pair(odm_two)? } else { fp::pair(|_, _| {})? });
    kassert!(r.hubps.len() == if two { 2 } else { 1 } && r.shows(MC_BASE), "at the start: {:x?}", r.shown());
    let top = stack_at();
    r.flip_to(0x00ff_0000)?;
    kassert!(r.shows(r.a1) && r.s.shown() == 1, "after the flip to A1: {:x?}", r.shown());
    r.flip_to(0x0000_ff00)?;
    let depth = below(top, r.e.deepest());
    kassert!(r.shows(MC_BASE) && r.s.shown() == 0, "after the flip back: {:x?}", r.shown());
    let b = fp::scanout_b()?;
    let w = [r.s.direct_buffer(0), r.s.direct_buffer(1)];
    kassert!(w[0].is_some_and(|d| d.phys == crate::ktests_rdna4heap::BAR0.phys) && w[1].is_some_and(|d| d.phys == crate::ktests_rdna4heap::BAR0.phys + b.start), "{w:x?}");
    kassert!(r.e.triggers() == 2 && r.s.regs().refused() == 0 && r.e.refused().is_empty() && !r.e.locked(), "triggers {}, refused {}", r.e.triggers(), r.s.regs().refused());
    kassert!(depth <= STAGE_STACK, "the flip reached the card {depth} bytes deep, more than a stage's {STAGE_STACK}");
    Ok(())
}

/// The scanout pair on the fake display: A0 -> A1 -> A0 lands on the firmware's HUBP and on both HUBPs of an ODM
/// split, the two windows for FBIO_BITSOS_SCANOUT, nothing refused, the lock never left set.
fn pair() -> ktest::TestResult {
    pair_once(false)?;
    pair_once(true)
}
ktest::ktest!("gx.rdna4.flip.pair", Safe, pair);
