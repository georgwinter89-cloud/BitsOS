//! Wave 45 in the kernel, item FR: one job frame on each of the five kernel rings and on SDMA0 of the model
//! (`rdna4::jobrungs`), after the chain, `sdmatest` and `ringtest`, under the kernel's own locks, clock and klog:
//! every rung passes, each ring flushed the client VMID on its own engine; another ring's engine is refused and
//! halts the queue; the rungs refuse before `ringtest`. QEMU has no RX 9070 XT: the model stands in for it. Each
//! test reports how deep below its start the rungs reached the card.

use crate::attach::Gop;
use crate::devs::Key;
use crate::gpucore::psp::Timeouts;
use crate::rdna4::Card;
use crate::rdna4::fakecard::FakeCard;
use crate::rdna4::fakefiles::{PICTURE, Stick, model};
use crate::rdna4::fakemodel::{Model, STAGE_STACK, stack_at};
use crate::rdna4::guard::Mc;
use crate::rdna4::jobrungs::{self, Plan, RUNGS, VMID};
use crate::rdna4::nbregs::NbRegs;
use crate::rdna4::regs14::Regs14;
use crate::rdna4::sdmaregs::SdmaRegs;
use crate::rdna4::stage::{self, Ctx, Opts, Session, SessionSlot, Stage};
use crate::rdna4::{jobfuncs, ringops};
use alloc::vec::Vec;
use amdgpu_fmt::jobframe::{self, Ib, Job, RingNow};
use ktest::kassert;
use rdna4_core::card::CARD_A;
use rdna4_core::gc12ring as rg;

type Rig = (crate::rdna4::attach::PciFacts, crate::rdna4::attach::Attached);

fn rig() -> Result<Rig, &'static str> {
    let (card, _) = Card::attach(crate::ktests_devs::card_facts(Key::new(0, 4, 0, 0)), FakeCard::measured());
    let facts = card.facts;
    card.state.map(|a| (facts, a)).map_err(|_| "the measured card did not attach")
}

fn ctx(r: &Rig) -> Ctx<'_> {
    Ctx { index: 0, display: true, facts: &r.0, att: &r.1, gop: Some(Gop { phys: CARD_A.bar0_base, bytes: PICTURE }), inherited: None, t: Timeouts::LINUX }
}

fn regs(r: &Rig) -> Result<(NbRegs, (u32, u32)), &'static str> {
    let n = Regs14::from(&r.1.discovery).and_then(|x| NbRegs::from(&r.1.discovery, &x)).ok_or("the table does not name the registers")?;
    let hdp = SdmaRegs::from(&r.1.discovery).and_then(|x| x.hdp_flush_dwords()).ok_or("NBIF's HDP flush registers")?;
    Ok((n, hdp))
}

/// The chain on the cold model, then the stages `extra`, every one passed.
fn up(c: &Ctx, s: &mut Session, extra: &[Stage]) -> Result<Model, &'static str> {
    let mut m = model();
    for st in Stage::CHAIN.iter().chain(extra) {
        let (d, back) = stage::run(s, Opts { stage: *st }, c, m, &mut Stick::full());
        m = back;
        if !d.pass {
            return Err("the chain, sdmatest or ringtest did not pass on the model");
        }
    }
    m.refused.clear();
    Ok(m)
}

/// The rungs' window with its client VM written into the model through the card at MC addresses.
#[inline(never)]
fn plan(s: &mut Session, m: Model, r: &Rig) -> Result<(Plan, Model), &'static str> {
    let (n, _) = regs(r)?;
    let l = s.layout.clone().ok_or("no layout")?;
    let mut card = Mc { hw: m, base: l.mc_base, bytes: l.vram_bytes };
    let p = jobrungs::plan(s, &mut card, &n).ok_or("no VRAM for the job rungs, or its tables were not written")?;
    Ok((p, card.hw))
}

/// The rungs on the model as a stage's `Io` hands the card (VRAM by MC address), and how deep they reached it.
fn rungs(s: &mut Session, m: Model, r: &Rig, p: &Plan) -> Result<(Vec<(&'static str, bool)>, bool, Model, usize), &'static str> {
    let (n, hdp) = regs(r)?;
    let l = s.layout.clone().ok_or("no layout")?;
    let mut card = Mc { hw: m, base: l.mc_base, bytes: l.vram_bytes };
    card.hw.deepest = usize::MAX;
    let top = stack_at();
    let mut out = Vec::new();
    let (done, res) = jobrungs::run(s, &mut card, &n, hdp, p, &mut out);
    let deep = top.saturating_sub(card.hw.deepest);
    Ok((done, res.is_ok(), card.hw, deep))
}

pub(crate) fn job_rungs() -> ktest::TestResult {
    let r = rig()?;
    let c = ctx(&r);
    let slot = SessionSlot::new();
    let mut s = slot.0.lock();
    let m = up(&c, &mut s, &[Stage::SdmaTest, Stage::RingTest])?;
    let (p, m) = plan(&mut s, m, &r)?;
    let (done, ok, m, deep) = rungs(&mut s, m, &r, &p)?;
    kassert!(ok && m.refused.is_empty() && done.len() == RUNGS.len() && done.iter().all(|x| x.1), "{done:?} {:?}", m.refused);
    let vm = &m.gc.vm;
    kassert!(vm.ring_flushes[..] == [(0, VMID), (1, VMID), (4, VMID), (7, VMID), (8, VMID), (9, VMID)], "{:?}", vm.ring_flushes);
    kassert!(vm.taken(VMID) == p.pd && u32::from(vm.lut[0][usize::from(VMID)]) == jobrungs::PASID, "{:#x} {:?}", vm.taken(VMID), vm.lut[0]);
    kassert!(deep <= STAGE_STACK, "the job rungs reached the card {deep} bytes deep");
    klog::event!(Info, "gx", "rdna4.job.depth", deep = deep as u64; "job rungs: deepest card access below the test");
    Ok(())
}
ktest::ktest!("gx.rdna4.job.rungs", Safe, job_rungs);

/// A frame for comp_1.0.0 that asks the gfx ring's engine: refused, the queue halted with the privileged-register
/// entry; and the rungs before `ringtest` refuse without touching the card.
pub(crate) fn job_refusals() -> ktest::TestResult {
    let r = rig()?;
    let c = ctx(&r);
    let (n, hdp) = regs(&r)?;
    let slot = SessionSlot::new();
    let mut s = slot.0.lock();
    let mut m = up(&c, &mut s, &[Stage::SdmaTest, Stage::RingTest])?;
    let mes = s.mes.up.as_ref().ok_or("MES")?;
    let q = crate::rdna4::meskq::KernelQueue::of(mes, 0).ok_or("queue")?;
    let mut f = jobfuncs::cp(&n, hdp, &q.kq).ok_or("registers")?;
    f.vm.inv_eng = 0;
    let ibs = [Ib { addr: jobrungs::VA, len_dw: 5 }];
    let job = Job { vmid: 3, vm: true, ibs: &ibs, ctx: 9, explicit_sync: false, flush: Some(0x1001), pasid: None, cleaner: false, mem_sync: false, secure: false, user_fence: None };
    let now = RingNow { wptr: s.rings.wptr[0], sync_seq: s.rings.seq[0], current_ctx: 0, fence_addr: mes.place.slot_mc(q.slots.fence), cond_exe_addr: mes.place.slot_mc(q.slots.cond_exe) };
    let fr = jobframe::schedule(&f, &now, &job).map_err(|_| "the frame")?;
    let w = ringops::commit(&mut m, &mes.place, &q, now.wptr, &fr.words).map_err(|_| "the commit")?;
    s.rings.wptr[0] = w;
    kassert!(m.refused.iter().any(|x| x.contains("asked engine 0")) && m.cp.raised.iter().any(|x| x.0 == rg::SRC_PRIV_REG) && m.gc.vm.ring_flushes.is_empty(), "{:?}", m.refused);
    // The second session's lock has the same class: holding both is a same-class nesting for the lock checker.
    drop(m);
    drop(s);
    // Before ringtest: refused at once, nothing flushed.
    let slot2 = SessionSlot::new();
    let mut s2 = slot2.0.lock();
    let m2 = up(&c, &mut s2, &[])?;
    let (p, m2) = plan(&mut s2, m2, &r)?;
    let (done, ok, m2, _) = rungs(&mut s2, m2, &r, &p)?;
    kassert!(!ok && done.is_empty() && m2.gc.vm.ring_flushes.is_empty(), "{done:?}");
    Ok(())
}
ktest::ktest!("gx.rdna4.job.refusals", Safe, job_refusals);
