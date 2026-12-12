//! Wave 46 in the kernel: the stage `dmub` (Linux's start of the display's microcontroller) on the model, under
//! the kernel's own locks, clock and klog: it passes and equals the trace's section dmub within the stage's stack
//! budget, and a DMUB that never says ready is warned of after Linux's 1001 reads, nothing is written after the
//! release, and the stage passes so the chain goes on to gcboot, as Linux (Georg 21.11., row `dmub-stop`). QEMU has
//! no RX 9070 XT: the model stands in for it.
//!
//! A test's parts are functions of their own that are never inlined: a model and a session are a few KiB by value
//! each, and the gate's release run holds every test to 48 KiB of stack (MCP's thread has 64).

use crate::attach::Gop;
use crate::devs::Key;
use crate::gpucore::psp::Timeouts;
use crate::rdna4::Card;
use crate::rdna4::attach::{Attached, PciFacts};
use crate::rdna4::fakecard::FakeCard;
use crate::rdna4::fakefiles::{PICTURE, Stick, model};
use crate::rdna4::fakemodel::{Model, STAGE_STACK, stack_at};
use crate::rdna4::stage::{self, Ctx, Done, Opts, Session, Stage};
use alloc::boxed::Box;
use alloc::string::String;
use ktest::kassert;
use rdna4_core::card::CARD_A;

fn rig() -> Result<Box<(PciFacts, Attached)>, &'static str> {
    let (card, _) = Card::attach(crate::ktests_devs::card_facts(Key::new(0, 4, 0, 0)), FakeCard::measured());
    let facts = card.facts;
    card.state.map(|a| Box::new((facts, a))).map_err(|_| "the measured card did not attach")
}

fn ctx(r: &(PciFacts, Attached)) -> Ctx<'_> {
    Ctx { index: 0, display: true, facts: &r.0, att: &r.1, gop: Some(Gop { phys: CARD_A.bar0_base, bytes: PICTURE }), inherited: None, t: Timeouts::LINUX }
}

/// Linux's chain up to `pmfw` on a cold model.
#[inline(never)]
fn up(c: &Ctx, s: &mut Session) -> Result<Box<Model>, String> {
    let mut m = Box::new(model());
    for st in Stage::CHAIN.iter().take_while(|st| **st != Stage::Dmub) {
        let (d, back) = stage::run(s, Opts { stage: *st }, c, *m, &mut Stick::full());
        *m = back;
        if !d.pass {
            return Err(alloc::format!("{st:?} did not pass: {}", d.line));
        }
    }
    Ok(m)
}

#[inline(never)]
fn dmub(c: &Ctx, s: &mut Session, m: Box<Model>) -> (Box<Done>, Box<Model>) {
    let (d, back) = stage::run(s, Opts { stage: Stage::Dmub }, c, *m, &mut Stick::full());
    (Box::new(d), Box::new(back))
}

pub(crate) fn start() -> ktest::TestResult {
    let r = rig()?;
    let c = ctx(&r);
    let mut s = Box::new(Session::default());
    let mut m = up(&c, &mut s)?;
    kassert!(s.next() == Some(Stage::Dmub), "before the start: {:?}", s.next());
    let top = stack_at();
    m.deepest = usize::MAX;
    let (d, m) = dmub(&c, &mut s, m);
    kassert!(d.pass && d.refused.is_empty() && m.refused.is_empty() && d.trail_lost == 0, "{} {:?} {:?}", d.line, d.lines, m.refused);
    kassert!(d.lines.last().is_some_and(|l| l == "linuxseq dmub: equal"), "{:?}", d.lines.last());
    let deep = top.saturating_sub(m.deepest);
    kassert!(deep <= STAGE_STACK, "dmub reached the card {deep} bytes deep in the stack, over {STAGE_STACK}");
    kassert!(d.totals.writes == 64 && s.dmub.ready == Some((0x83, 43)) && m.dmub.running() && s.next() == Some(Stage::GcBoot), "{} writes, {:?}", d.totals.writes, s.dmub.ready);
    Ok(())
}
ktest::ktest!("gx.rdna4.dmub.start", Safe, start);

pub(crate) fn silent() -> ktest::TestResult {
    let r = rig()?;
    let c = ctx(&r);
    let mut s = Box::new(Session::default());
    let mut m = up(&c, &mut s)?;
    m.dmub.silent = true;
    let t0 = m.card.now_us;
    let (d, m) = dmub(&c, &mut s, m);
    kassert!(d.pass && d.refused.is_empty() && m.refused.is_empty() && m.card.now_us - t0 == 100_100, "{} {:?}", d.line, d.lines.last());
    kassert!(d.lines.iter().any(|l| l.starts_with("dmub: SCRATCH0 0x00000000 after 1001 reads 100 us apart: the DMUB did not say ready; the start goes on without it")), "{:?}", d.lines);
    let cntl2 = m.dmub.regs.byte(dcn401_regs::dcn_4_1_0::DMCUB_CNTL2).ok_or("DMCUB_CNTL2 has no place")?;
    kassert!(m.writes.last() == Some(&(cntl2, 0)) && s.dmub.tried, "the release was not the last write");
    kassert!(s.passed(Stage::Dmub) && s.dmub.ready.is_none() && s.dmub.not_ready == Some(0) && s.next() == Some(Stage::GcBoot), "{} next {:?}", s.dmub.describe(), s.next());
    Ok(())
}
ktest::ktest!("gx.rdna4.dmub.silent", Safe, silent);
