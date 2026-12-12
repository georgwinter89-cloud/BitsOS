//! Wave 45, item FR: one job frame on each of the five kernel rings and on SDMA0 of the model, after `ringtest` and
//! `sdmatest`: the fences reach their numbers, two entries arrive per job (the VM fence's and the job's), the hub
//! holds the page-table base and the acknowledged request on each ring's own engine, the IB runs in the client
//! VMID; and what the model refuses: another ring's engine (5, 6 and 17 among them), a request that is not
//! GFXHUB's for one VMID, a VMID without its flush, a gfx-only packet on a compute ring, 6.0's register write on
//! SDMA 7, a second call after a halt, the rungs before `ringtest` and `sdmatest`.

use super::rdna4cp::n_of;
use super::rdna4cpeng::{kq, submit};
use super::rdna4fix::*;
use super::rdna4sdma::sr;
use crate::rdna4::fakemodel::Model;
use crate::rdna4::guard::Mc;
use crate::rdna4::jobrungs::{self, PASID, Plan, RUNGS, VMID};
use crate::rdna4::stage::{Session, Stage};
use crate::rdna4::{jobfuncs, ringih};
use amdgpu_fmt::jobframe::{self, Ib, Job, RingNow};
use rdna4_core::gc12ring as rg;
use rdna4_core::mes12::KERNEL_QUEUES;
use std::string::String;
use std::vec::Vec;

/// The chain, then `sdmatest` and `ringtest`, every stage passed.
pub(super) fn ready() -> (Rig, Session, Model) {
    let rig = Rig::new();
    let mut s = Session::default();
    let (_, m) = rig.pass(&mut s, model(), &mut Stick::full(), &Stage::CHAIN);
    let (_, mut m) = rig.pass(&mut s, m, &mut Stick::full(), &[Stage::SdmaTest, Stage::RingTest]);
    m.refused.clear();
    (rig, s, m)
}

/// The rungs' window with its client VM written into the model (VRAM by MC address, as a stage's `Io`).
pub(super) fn plan(rig: &Rig, s: &mut Session, m: &mut Model) -> Plan {
    let l = s.layout.clone().unwrap();
    let mut card = Mc { hw: core::mem::replace(m, model()), base: l.mc_base, bytes: l.vram_bytes };
    let p = jobrungs::plan(s, &mut card, &n_of(rig)).unwrap();
    *m = card.hw;
    p
}

/// The rungs' record, the result (the plain and the technical line of a stop), the lines.
pub(super) type Ran = (Vec<(&'static str, bool)>, Result<(), (&'static str, String)>, Vec<String>);

pub(super) fn rungs(rig: &Rig, s: &mut Session, m: &mut Model, p: &Plan) -> Ran {
    let (n, hdp) = (n_of(rig), sr(rig).hdp_flush_dwords().unwrap());
    let mut out = Vec::new();
    // The card as a stage's `Io` hands it: VRAM by MC address.
    let l = s.layout.clone().unwrap();
    let mut card = Mc { hw: core::mem::replace(m, model()), base: l.mc_base, bytes: l.vram_bytes };
    let (done, r) = jobrungs::run(s, &mut card, &n, hdp, p, &mut out);
    *m = card.hw;
    (done, r.map_err(|e| (e.0, e.1)), out)
}

#[test]
fn a_job_runs_on_every_kernel_ring_and_on_sdma0_with_its_flush_and_two_entries() {
    let (rig, mut s, mut m) = ready();
    let taken = s.bump.as_ref().unwrap().taken.clone();
    let eops: Vec<u64> = KERNEL_QUEUES.iter().map(|k| ringih::eops(s.nb.ih.as_ref().unwrap(), k)).collect();
    let p = plan(&rig, &mut s, &mut m);
    let (done, r, out) = rungs(&rig, &mut s, &mut m, &p);
    assert!(r.is_ok() && m.refused.is_empty(), "{r:?}\n{}\n{:?}", out.join("\n"), m.refused);
    assert_eq!(done, RUNGS.map(|n| (n, true)));
    // Each ring flushed VMID 7 on its own engine, in the rungs' order (gfx first, then comp_1.0.0 .. comp_1.1.1,
    // then SDMA0): the engines of the card's dmesg.
    assert_eq!(m.gc.vm.ring_flushes, [(0, VMID), (1, VMID), (4, VMID), (7, VMID), (8, VMID), (9, VMID)]);
    assert_eq!((m.gc.vm.taken(7), u32::from(m.gc.vm.lut[0][7]), p.pd & 1), (p.pd, PASID, 1), "the base with its VALID bit, as the trace's 0x3f7dff001");
    // The VM's own page-directory address is the one the hub's sequences make of its root (`hubseq::pd_addr`).
    assert_eq!(p.pd, rdna4_core::hubseq::pd_addr(&s.nb.gart.as_ref().unwrap().l, p.tables.start));
    // Two end-of-pipe entries per CP job, by the ring's id.
    for (k, before) in KERNEL_QUEUES.iter().zip(&eops) {
        assert_eq!(ringih::eops(s.nb.ih.as_ref().unwrap(), k) - before, 2, "{k:?}");
    }
    assert!(out.iter().any(|l| l.starts_with("rung job-sdma0: PASS: ") && l.contains("traps 2 (want 2)")), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("rung job-gfx: PASS: ") && l.contains("and PASID entry")), "{out:?}");
    // Given back: the window's pages.
    assert_eq!(s.bump.as_ref().unwrap().taken, taken);
    assert_eq!(out.last().unwrap(), &std::format!("given back: the user fences' write-back slots, vram {:#x}..{:#x} and the tables {:#x}..{:#x}: yes", p.vram.start, p.vram.end, p.tables.start, p.tables.end));
    // The rings' state went on: a second round runs from where the first ended, without a PASID entry now
    // needed by nobody but the first job of the round.
    let p2 = plan(&rig, &mut s, &mut m);
    let (done, r, out) = rungs(&rig, &mut s, &mut m, &p2);
    assert!(r.is_ok() && done.iter().all(|x| x.1), "{r:?} {out:?}");
}

#[test]
fn without_the_vms_tables_the_ib_faults_and_the_rung_keeps_its_pages() {
    let (rig, mut s, mut m) = ready();
    let p = plan(&rig, &mut s, &mut m);
    // The frames give VMID 7 a directory with nothing in it: the tables' last page, which the VM never took.
    let empty = Plan { pd: rdna4_core::hubseq::pd_addr(&s.nb.gart.as_ref().unwrap().l, p.tables.end - 4096), ..p.clone() };
    let raised = m.gc.faults_raised[0];
    let (done, r, out) = rungs(&rig, &mut s, &mut m, &empty);
    let e = r.unwrap_err();
    assert!(e.0.contains("nicht beendet") && done.is_empty(), "{e:?} {done:?}");
    assert!(m.refused.iter().any(|x| x.contains("CP queue at doorbell") && x.contains("Fault")), "{:?}", m.refused);
    // GFXHUB raised the fault (the stage's IH reader took and cleared it).
    assert_eq!(m.gc.faults_raised[0], raised + 1);
    assert!(s.bump.as_ref().unwrap().taken.iter().any(|t| t.1 == p.vram), "kept");
    assert!(out.last().unwrap().starts_with("kept after the failed rung"));
    // A second call with the VM's own directory: the gfx queue halted at the fault and runs nothing more, so the
    // first rung fails again with the same plain line, and no flush happens.
    assert!(m.cp.queues.iter().find(|q| q.at.gfx).is_some_and(|q| q.halted.is_some()));
    let flushes = m.gc.vm.ring_flushes.len();
    let (done, r, _) = rungs(&rig, &mut s, &mut m, &p);
    assert!(done.is_empty() && r.unwrap_err().0.contains("nicht beendet"));
    assert_eq!(m.gc.vm.ring_flushes.len(), flushes);
}

/// A frame for kernel queue `i` with these VM registers, committed and run.
pub(super) fn frame_on(s: &mut Session, m: &mut Model, rig: &Rig, i: usize, vmid: u8, flush: bool, edit: impl Fn(&mut amdgpu_fmt::gfx12::frame::Gfx12Funcs)) -> bool {
    let (n, hdp) = (n_of(rig), sr(rig).hdp_flush_dwords().unwrap());
    let q = kq(s, i);
    let mut f = jobfuncs::cp(&n, hdp, &q.kq).unwrap();
    edit(&mut f);
    let up = s.mes.up.as_ref().unwrap();
    let ibs = [Ib { addr: jobrungs::VA + 0x1000, len_dw: 5 }];
    let job = Job { vmid, vm: vmid != 0, ibs: &ibs, ctx: 9, explicit_sync: false, flush: flush.then_some(0x1001), pasid: None, cleaner: false, mem_sync: false, secure: false, user_fence: None };
    let now = RingNow { wptr: s.rings.wptr[i], sync_seq: s.rings.seq[i], current_ctx: 0, fence_addr: up.place.slot_mc(q.slots.fence), cond_exe_addr: up.place.slot_mc(q.slots.cond_exe) };
    let fr = jobframe::schedule(&f, &now, &job).unwrap();
    let (ok, w) = submit(s, m, i, now.wptr, &fr.words);
    s.rings.wptr[i] = w;
    ok
}

#[test]
fn another_rings_engine_or_a_foreign_request_is_refused_and_halts_the_queue() {
    for (eng, req) in [(0, false), (5, false), (6, false), (17, false), (1, true)] {
        let (rig, mut s, mut m) = ready();
        // comp_1.0.0's engine is 1.
        assert!(frame_on(&mut s, &mut m, &rig, 0, 3, true, |f| {
            f.vm.inv_eng = eng;
            if req {
                f.vm.req = |v| (1 << v) | 0x0008_0000;
            }
        }));
        let why = if req { "not Linux's request for one client VMID" } else { "asked engine" };
        assert!(m.refused.iter().any(|x| x.contains(why)), "{eng}: {:?}", m.refused);
        assert!(m.cp.queues.iter().any(|q| q.halted.is_some()), "{eng}");
        assert!(m.cp.raised.iter().any(|x| x.0 == rg::SRC_PRIV_REG), "{eng}: the privileged-register entry");
        assert!(m.gc.vm.ring_flushes.is_empty());
    }
}

#[test]
fn a_client_vmid_without_its_flush_reaches_nothing() {
    let (rig, mut s, mut m) = ready();
    let p = plan(&rig, &mut s, &mut m);
    // VMID 9 is given the window's tables by a ring, but no invalidation ever took that base: its IB fetch faults.
    let n = n_of(&rig);
    let (lo, hi) = rdna4_core::vmid12::base_regs(&rdna4_core::hub41::GC, 9);
    let who = crate::rdna4::fakevm12::Who::Cp { me: 1, pipe: 0, queue: 1 };
    for (r, v) in [(lo, p.pd as u32), (hi, (p.pd >> 32) as u32)] {
        assert_eq!(m.vm_ring_write(who, n.byte(r).unwrap() / 4, v), Some(true));
    }
    assert!(frame_on(&mut s, &mut m, &rig, 4, 9, false, |_| {}));
    assert_eq!((m.gc.vm.taken(9), m.gc.vm.base(9)), (0, p.pd));
    assert!(m.refused.iter().any(|x| x.contains("Fault") && x.contains("vmid: 9")), "{:?}", m.refused);
}

#[test]
fn a_gfx_only_packet_on_a_compute_ring_halts_it_with_the_bad_opcode_entry() {
    let (_, s, mut m) = ready();
    let mut v = Vec::new();
    amdgpu_fmt::gfx12::pfp_sync_me(&mut v);
    let (ok, _) = submit(&s, &mut m, 1, s.rings.wptr[1], &v);
    assert!(ok && m.cp.raised.iter().any(|x| x.0 == rg::SRC_BAD_OPCODE), "{:?}", m.cp.raised);
    assert!(m.refused.iter().any(|x| x.contains("Unsupported")), "{:?}", m.refused);
}

#[test]
fn sdma_7_halts_at_6_0s_register_write_and_at_a_register_it_does_not_know() {
    for words in [std::vec![0xF000_000E, 0x2900, 1], std::vec![amdgpu_fmt::sdma7::frame::WREG, 0x10 << 2, 1]] {
        let (_, mut s, mut m) = ready();
        let p = s.sdma.up.as_ref().unwrap().place;
        let q = &mut s.sdma.up.as_mut().unwrap().q[0];
        q.read_rptr(&mut m, &p).unwrap();
        q.submit(&mut m, &p, &words).unwrap();
        assert!(m.sdma.e[0].halted.is_some(), "{words:x?} {:?}", m.refused);
    }
}

#[test]
fn the_job_rungs_stand_on_ringtest_and_sdmatest() {
    let rig = Rig::new();
    let mut s = Session::default();
    let (_, mut m) = rig.pass(&mut s, model(), &mut Stick::full(), &Stage::CHAIN);
    let p = plan(&rig, &mut s, &mut m);
    let (done, r, _) = rungs(&rig, &mut s, &mut m, &p);
    let e = r.unwrap_err();
    assert!(done.is_empty() && e.0.contains("zuerst die Befehlsringe und die Kopiereinheit erproben"), "{e:?}");
    assert!(m.gc.vm.ring_flushes.is_empty());
}
