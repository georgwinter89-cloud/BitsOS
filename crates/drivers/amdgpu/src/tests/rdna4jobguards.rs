//! Wave 45, item FR: each refusal of the job rungs and of the model's client contexts on its own: the rungs without
//! `sdmatest`, without `ringtest` or after a failed rung of either; a ring writing context 0's base or GFXHUB's
//! acknowledgement; SDMA0 asking SDMA1's engine; a flush of a client context that is off.

use super::rdna4cp::n_of;
use super::rdna4fix::*;
use super::rdna4jobs::{frame_on, plan, ready, rungs};
use super::rdna4sdma::sr;
use crate::gpucore::psp::Hw;
use crate::rdna4::fakemodel::Model;
use crate::rdna4::jobfuncs;
use crate::rdna4::jobrungs::{self, VMID};
use crate::rdna4::stage::{Session, Stage};
use amdgpu_fmt::jobframe::{self, Ib, Job, RingNow};
use amdgpu_fmt::ring::Kind;
use rdna4_core::gc12ring as rg;
use rdna4_core::hub41;
use rdna4_core::nbreg::member;

const FIRST: &str = "zuerst die Befehlsringe und die Kopiereinheit erproben";

/// The rungs must refuse at once: nothing done, nothing flushed, the plain line.
fn refused_at_once(rig: &Rig, s: &mut Session, m: &mut Model, what: &str) {
    let p = plan(rig, s, m);
    let (done, r, _) = rungs(rig, s, m, &p);
    let e = r.unwrap_err();
    assert!(done.is_empty() && e.0 == FIRST, "{what}: {e:?} {done:?}");
    assert!(m.gc.vm.ring_flushes.is_empty(), "{what}");
}

#[test]
fn the_rungs_refuse_without_either_test_or_after_a_failed_rung_of_one() {
    for only in [Stage::SdmaTest, Stage::RingTest] {
        let rig = Rig::new();
        let mut s = Session::default();
        let (_, m) = rig.pass(&mut s, model(), &mut Stick::full(), &Stage::CHAIN);
        let (_, mut m) = rig.pass(&mut s, m, &mut Stick::full(), &[only]);
        refused_at_once(&rig, &mut s, &mut m, &std::format!("only {only:?}"));
    }
    let edits: [(&str, fn(&mut Session)); 3] = [
        ("a failed ringtest rung", |s| s.rings.rungs[0].1 = false),
        ("a failed sdmatest rung", |s| s.sdma.rungs[0].1 = false),
        ("the end-of-pipe enables off", |s| s.rings.eop_on = false),
    ];
    for (what, edit) in edits {
        let (rig, mut s, mut m) = ready();
        edit(&mut s);
        refused_at_once(&rig, &mut s, &mut m, what);
    }
}

#[test]
fn a_ring_writing_context_0s_base_or_the_hubs_acknowledgement_is_refused_and_halts_the_queue() {
    let cases: [(&str, fn(&mut amdgpu_fmt::gfx12::frame::Gfx12Funcs)); 2] = [
        // The frame's base write of VMID 3 aimed at context 0's.
        ("context 0's page table base", |f| (f.vm.ctx0_base_lo, f.vm.ctx0_base_hi) = (f.vm.ctx0_base_lo - 6, f.vm.ctx0_base_hi - 6)),
        // ... aimed at engine 0's acknowledgement.
        ("acknowledgement of engine 0", |f| f.vm.ctx0_base_lo = f.vm.eng0_ack - 6),
    ];
    for (why, edit) in cases {
        let (rig, mut s, mut m) = ready();
        let before = m.cp.raised.len();
        assert!(frame_on(&mut s, &mut m, &rig, 0, 3, true, edit));
        assert!(m.refused.iter().any(|x| x.contains(why)), "{why}: {:?}", m.refused);
        assert!(m.cp.queues.iter().any(|q| q.halted.as_ref().is_some_and(|h| h.contains("Illegal register access"))), "{why}: {:?}", m.refused);
        // The halt's one entry, and no end-of-pipe entry of the VM fence behind the refused write.
        assert_eq!(m.cp.raised[before..].iter().map(|x| x.0).collect::<std::vec::Vec<_>>(), [rg::SRC_PRIV_REG], "{why}");
        // Nothing of the refused write was kept, and no fault was raised for the IB behind it.
        assert_eq!((m.gc.vm.base(0), m.gc.vm.ack(0)), (0, 0), "{why}");
        assert_eq!(m.gc.faults_raised[0], 0, "{why}");
    }
}

#[test]
fn sdma0_asking_sdma1s_engine_is_refused_and_halts_without_a_flush() {
    let (rig, mut s, mut m) = ready();
    let (n, hdp) = (n_of(&rig), sr(&rig).hdp_flush_dwords().unwrap());
    let place = s.sdma.up.as_ref().unwrap().place;
    let q = &mut s.sdma.up.as_mut().unwrap().q[0];
    q.read_rptr(&mut m, &place).unwrap();
    let mut f = jobfuncs::sdma(&n, hdp, 0, matches!(q.kind(), Kind::Sdma { burst_nop: true })).unwrap();
    f.vm.inv_eng = rdna4_core::vmid12::sdma_engine(1).unwrap();
    let ibs = [Ib { addr: jobrungs::VA + 0x1000, len_dw: 8 }];
    let job = Job { vmid: 3, vm: true, ibs: &ibs, ctx: 9, explicit_sync: false, flush: Some(0x1001), pasid: None, cleaner: false, mem_sync: false, secure: false, user_fence: None };
    let now = RingNow { wptr: q.wptr(), sync_seq: q.seq, current_ctx: 0, fence_addr: place.slot_mc(q.slots.fence), cond_exe_addr: place.slot_mc(q.slots.cond_exe) };
    let fr = jobframe::schedule(&f, &now, &job).unwrap();
    q.submit(&mut m, &place, &fr.words).unwrap();
    assert!(m.refused.iter().any(|x| x.contains("Sdma(0) asked engine 10")), "{:?}", m.refused);
    assert!(m.sdma.e[0].halted.is_some() && m.gc.vm.ring_flushes.is_empty());
}

#[test]
fn a_client_context_the_hubs_start_left_off_reaches_nothing() {
    let (rig, mut s, mut m) = ready();
    let p = plan(&rig, &mut s, &mut m);
    // VMID 7's context switched off by MMIO: the hub refuses the flush of a context that is off (the joined fake,
    // `fakevm12`), the queue halts there, and nothing reaches the VMID's pages.
    let n = n_of(&rig);
    let cntl = n.byte(member(hub41::GC.context0_cntl, u32::from(VMID), 1)).unwrap();
    assert!(m.reg_write(cntl, 0));
    let (done, r, _) = rungs(&rig, &mut s, &mut m, &p);
    assert!(done.is_empty() && r.unwrap_err().0.contains("nicht beendet"));
    assert!(m.refused.iter().any(|x| x.contains("invalidation of VMID 7 whose context is off")), "{:?}", m.refused);
    assert!(m.refused.iter().any(|x| x.contains("Illegal register access")), "{:?}", m.refused);
    assert!(m.gc.vm.ring_flushes.is_empty());
    assert_eq!(m.vm_hit(VMID, p.va, false, true), Err(crate::rdna4::fakevm12::Why::Off));
}
