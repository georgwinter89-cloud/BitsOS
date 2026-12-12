//! Wave 58 (DS) in the kernel: the step `dal` on the fake card (QEMU has none), with the kernel's heap, locks and
//! stack: on kwin's mode with Linux's commit (which told the DMUB its FAMS2 config) only the messages without a
//! mode, and with a commit that told the DMUB nothing the whole of Linux's sequence through the gate, the hub's burst
//! before the allow; on the firmware's mode only the messages without a mode. The idle path's seam (`idleseam::of`)
//! opens only on the replayed commit. The model is boxed and each test its own function that is
//! never inlined: the gate's release run holds every test to 48 KiB, and the step reaches the card no deeper than
//! a stage may (`STAGE_STACK`), as it runs on the boot's thread.

use crate::gpucore::disc::parse;
use crate::rdna4::dalseq;
use crate::rdna4::idleseam::{self, Unarmed};
use crate::rdna4::dalstate::{Pstate, State, WmSet};
use crate::rdna4::dcnfix;
use crate::rdna4::dcnlit::Ctx;
use crate::rdna4::dcnmap::DcnMap;
use crate::rdna4::depth::below;
use crate::rdna4::guard::Mc;
use rdna4_core::dalsmc::msg;
use crate::rdna4::fakemodel::{MC_BASE, Model, STAGE_STACK, stack_at};
use crate::rdna4::dalrun::Trace;
use crate::rdna4::{dalmode, dalrun, fakefiles};
use alloc::boxed::Box;
use alloc::vec::Vec;
use ktest::kassert;

const TABLE: u64 = MC_BASE + (300 << 20);

#[inline(never)]
fn run(m: &mut Model, trace: &Trace) -> Result<(State, usize), &'static str> {
    let disc = Box::new(parse(&m.card.blob).map_err(|_| "the measured blob does not parse")?);
    let map = DcnMap::from_disc(&disc).ok_or("the measured table has no display")?;
    let regs = Box::new(m.regs.clone());
    let ctx = Ctx { vram_bytes: m.vram_bytes(), mc_base: Some(MC_BASE), gop: Some((0, 2560 * 1440 * 4)) };
    let memsize = regs.memsize;
    m.deepest = usize::MAX;
    let top = stack_at();
    let bytes = m.vram_bytes();
    let st = dalrun::on_card(&mut Mc { hw: &mut *m, base: MC_BASE, bytes }, &regs, &map, ctx, trace, TABLE, (rdna4_core::nbreg::REMAPPED_MEM_FLUSH_BYTE, memsize));
    Ok((st, below(top, m.deepest)))
}

#[inline(never)]
fn kwins_model() -> Result<Box<Model>, alloc::string::String> {
    let mut m = Box::new(fakefiles::warm());
    for (_, b, v) in dcnfix::part(dalmode::MODE, "state")?.filter_map(dcnfix::state) {
        m.dcn.regs.insert(b, v);
    }
    Ok(m)
}

#[inline(never)]
fn kwins() -> ktest::TestResult {
    let mut trace = Box::new(Trace::linux()?);
    let mut m = kwins_model()?;
    let (st, depth) = run(&mut m, &trace)?;
    kassert!(!st.mode_equal() && st.fams2.is_some() && st.stop.is_none() && st.mode.as_ref().is_some_and(Vec::is_empty), "{}", st.describe());
    kassert!(m.dal.messages.iter().all(|x| x.0 != msg::SET_UCLK_PSTATE_ALLOW) && m.dal.hub_writes.is_empty(), "the mode's messages went with Linux's FAMS2 commit");
    // Intended: the shipped trace's FAMS2 commit keeps the idle path shut on every real boot, kwin's mode included,
    // until dalmode compares the OTG's DRR range (spec row dcn-idle, CONTRACTS 7a).
    kassert!(idleseam::of(&st) == Err(Unarmed::Mode), "the idle path on a commit the step did not replay: {:?}", idleseam::of(&st));
    kassert!(depth <= STAGE_STACK, "the step reached the card {depth} bytes deep, more than a stage's {STAGE_STACK}");
    // A trace whose commit told the DMUB nothing (Linux with FAMS off): the whole commit, the deepest the step goes.
    trace.fams2.clear();
    let mut m = kwins_model()?;
    let (st, depth) = run(&mut m, &trace)?;
    kassert!(st.mode_equal() && st.stop.is_none() && st.seq.starts_with("linuxseq dal: equal: 56 messages"), "{} / {}", st.describe(), st.seq);
    kassert!(st.pstate == Pstate::Allowed && st.wm == WmSet::Trace && st.hub_writes == 43 && m.dal.watermarks_in_place(), "{}", st.describe());
    kassert!(m.dal.refused.is_empty() && m.refused.is_empty(), "refused {:?} {:?}", m.dal.refused, m.refused);
    kassert!(idleseam::of(&st).is_ok_and(|t| t.umc_channels == 16), "the idle path on the replayed commit: {:?}", idleseam::of(&st));
    kassert!(depth <= STAGE_STACK, "the step reached the card {depth} bytes deep, more than a stage's {STAGE_STACK}");
    Ok(())
}
ktest::ktest!("gx.rdna4.dal.fixture", Safe, kwins);

#[inline(never)]
fn firmware() -> ktest::TestResult {
    let mut m = Box::new(fakefiles::warm());
    let trace = Box::new(Trace::linux()?);
    let (st, depth) = run(&mut m, &trace)?;
    let unit = dalseq::unit(false)?;
    let asked: Vec<u16> = m.dal.messages.iter().map(|x| x.0).collect();
    let want: Vec<u16> = unit.iter().map(|u| u.msg).collect();
    kassert!(asked == want && !st.mode_equal() && st.stop.is_none(), "{asked:x?} / {}", st.describe());
    kassert!(st.pstate == Pstate::NotTold && st.wm == WmSet::Firmware && m.dal.hub_writes.is_empty(), "{}", st.describe());
    kassert!(idleseam::of(&st) == Err(Unarmed::Mode), "the idle path on the firmware's mode: {:?}", idleseam::of(&st));
    kassert!(depth <= STAGE_STACK, "the step reached the card {depth} bytes deep, more than a stage's {STAGE_STACK}");
    Ok(())
}
ktest::ktest!("gx.rdna4.dal.up", Safe, firmware);
