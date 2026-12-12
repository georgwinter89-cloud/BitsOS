//! Wave 46, item JB, on the host only: the frame's list (`jobguard`) against every frame `jobframe::schedule`
//! builds for random jobs on the six rings, and each write a frame must not make refused; the pure parts of the job
//! half (the room of a CP ring, the fence order over the wrapping sequence, the ring an entity lands on, the watch).

use super::rdna4cp::n_of;
use super::rdna4fix::*;
use super::rdna4sdma::sr;
use crate::rdna4::jobfuncs;
use crate::rdna4::jobguard::{self, Allowed, Engine};
use crate::rdna4::jobpick::{self, COMP_HIGH, GFX, SDMA0};
use crate::rdna4::jobring::{self, CREDIT, TIMEOUT_US};
use crate::rdna4::nbregs::NbRegs;
use amdgpu_fmt::jobframe::{self, Frame, Ib, Job, RingFuncs, RingNow};
use amdgpu_fmt::{gfx12, sdma, sdma7};
use drm::job::SchedPriority;
use drm::uapi::{AMDGPU_HW_IP_COMPUTE, AMDGPU_HW_IP_DMA, AMDGPU_HW_IP_GFX};
use rdna4_core::hub41::{self, Kind};
use rdna4_core::mes12::KERNEL_QUEUES;
use rdna4_core::vmid12;
use std::vec::Vec;

const FENCE: u64 = 0xFF_0000_1000;
const COND: u64 = 0xFF_0000_1020;
const UF: u64 = 0xFF_0000_1040;
const PD: u64 = 0x3_f7df_f001;

struct Regs {
    n: NbRegs,
    hdp: (u32, u32),
}

fn regs() -> Regs {
    let rig = Rig::new();
    Regs { n: n_of(&rig), hdp: sr(&rig).hdp_flush_dwords().unwrap() }
}

/// Ring `i` of the job half (the five kernel queues, then SDMA0): its engine and its frame functions.
fn ring(r: &Regs, i: usize) -> (Engine, std::boxed::Box<dyn RingFuncs>) {
    if i == SDMA0 {
        return (Engine::Sdma { me: 0 }, std::boxed::Box::new(jobfuncs::sdma(&r.n, r.hdp, 0, true).unwrap()));
    }
    let k = KERNEL_QUEUES[i];
    (Engine::Cp { gfx: k.gfx, me: k.me, pipe: k.pipe, queue: k.queue }, std::boxed::Box::new(jobfuncs::cp(&r.n, r.hdp, &k).unwrap()))
}

fn frame(f: &dyn RingFuncs, wptr: u64, seq: u32, vmid: u8, pasid: Option<u32>, ibs: &[Ib], uf: bool, mem_sync: bool, ctx: u64) -> Frame {
    let now = RingNow { wptr, sync_seq: seq, current_ctx: 1, fence_addr: FENCE, cond_exe_addr: COND };
    let job = Job { vmid, vm: true, ibs, ctx, explicit_sync: false, flush: Some(PD), pasid, cleaner: false, mem_sync, secure: false, user_fence: uf.then_some((UF, 0x1234)) };
    jobframe::schedule(f, &now, &job).unwrap()
}

fn allowed(r: &Regs, e: Engine, vmid: u8, pasid: Option<u32>) -> Allowed {
    jobguard::allowed(&r.n, r.hdp, e, vmid, Some(PD), pasid, &[FENCE, COND, UF]).unwrap()
}

#[test]
fn every_frame_the_builder_makes_for_random_jobs_passes_the_list() {
    let r = regs();
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for n in 0..3000 {
        let i = (next() % 6) as usize;
        let (e, f) = ring(&r, i);
        let vmid = 1 + (next() % 7) as u8;
        let pasid = (next() % 2 == 0).then_some((next() % 0xFFFF) as u32 + 1);
        let ibs: Vec<Ib> = (0..1 + next() % 4).map(|k| Ib { addr: 0x1_0000_0000 + k * 0x100, len_dw: 8 + (next() % 64) as u32 }).collect();
        let wptr = (next() % 1000) * if i == SDMA0 { 16 } else { 256 };
        let seq = next() as u32;
        let fr = frame(&*f, wptr, seq, vmid, pasid, &ibs, next() % 2 == 0, next() % 2 == 0, next() % 3);
        let a = allowed(&r, e, vmid, pasid);
        assert_eq!(jobguard::check(e, &fr.words, &a), Ok(()), "job {n} on ring {i}");
    }
}

/// A frame of ring `i` with `extra` put in front of its words.
fn with(r: &Regs, i: usize, extra: &[u32]) -> Result<(), std::string::String> {
    let (e, f) = ring(r, i);
    let ibs = [Ib { addr: 0x1_0000_0000, len_dw: 16 }];
    let fr = frame(&*f, 0, 10, 7, Some(2), &ibs, false, false, 3);
    let mut words = extra.to_vec();
    words.extend_from_slice(&fr.words);
    jobguard::check(e, &words, &allowed(r, e, 7, Some(2)))
}

#[test]
fn a_frame_writing_what_its_job_may_not_is_refused() {
    let r = regs();
    let dw = |reg| r.n.byte(reg).unwrap() / 4;
    let wd = |reg: u32, v: u32| {
        let mut w = Vec::new();
        gfx12::frame::wreg(&mut w, gfx12::Gfx12Ring::Compute, reg, v);
        w
    };
    let (lo7, _) = vmid12::base_regs(&hub41::GC, 7);
    let (lo6, _) = vmid12::base_regs(&hub41::GC, 6);
    let (lo0, _) = vmid12::base_regs(&hub41::GC, 0);
    let (req4, ack1) = (vmid12::engine_regs(&hub41::GC, 4).1, vmid12::engine_regs(&hub41::GC, 1).2);
    let scratch = dw(rdna4_core::gc12cp::SCRATCH_REG0);
    // comp_1.0.0 (engine 1): each of these is refused.
    let cases: [(&str, Vec<u32>); 7] = [
        ("another VMID's base", wd(dw(lo6), PD as u32)),
        ("context 0's base", wd(dw(lo0), PD as u32)),
        ("the job VMID's base with another directory", wd(dw(lo7), 0x1000)),
        ("another ring's engine request", wd(dw(req4), vmid12::inv_req(Kind::Gc, 7, 0))),
        ("an acknowledgement written", wd(dw(ack1), 0)),
        ("an unlisted register", wd(scratch, 1)),
        ("WRITE_DATA from the PFP on compute", {
            let mut w = Vec::new();
            gfx12::frame::wreg(&mut w, gfx12::Gfx12Ring::Gfx, dw(vmid12::lut_reg(Kind::Gc, 7)), 2);
            w
        }),
    ];
    assert_eq!(with(&r, COMP_HIGH, &[]), Ok(()));
    for (what, w) in cases {
        assert!(with(&r, COMP_HIGH, &w).is_err(), "{what} passed");
    }
    // An IB of the kernel's VMID 0, and an IB of another VMID.
    for vmid in [0u8, 6] {
        let mut w = Vec::new();
        gfx12::ib_compute(&mut w, 0x1_0000_0000, 16, vmid).unwrap();
        assert!(with(&r, COMP_HIGH, &w).is_err(), "an IB in VMID {vmid}");
    }
    // A fence into memory that is not the ring's.
    let mut w = Vec::new();
    gfx12::fence(&mut w, 0xFF_0000_2000, 5, false, true).unwrap();
    assert!(with(&r, COMP_HIGH, &w).is_err(), "a fence elsewhere");
    // The gfx ring's own PFP writes pass there.
    assert_eq!(with(&r, GFX, &[]), Ok(()));
}

#[test]
fn an_sdma_frame_writing_what_its_job_may_not_is_refused() {
    let r = regs();
    let dw = |reg| r.n.byte(reg).unwrap() / 4;
    let (lo6, _) = vmid12::base_regs(&hub41::GC, 6);
    let (lo7, _) = vmid12::base_regs(&hub41::GC, 7);
    let w7 = |reg: u32, v: u32| {
        let mut w = Vec::new();
        sdma7::frame::wreg(&mut w, reg, v).unwrap();
        w
    };
    assert_eq!(with(&r, SDMA0, &[]), Ok(()));
    // 6.0's form of the same write (byte enables, a dword number).
    let six = std::vec![sdma::header(sdma::op::SRBM_WRITE, 0) | 0xF << 28, dw(lo7), PD as u32];
    for (what, w) in [("another VMID's base", w7(dw(lo6), PD as u32)), ("sdma1's engine", w7(dw(vmid12::engine_regs(&hub41::GC, 10).1), vmid12::inv_req(Kind::Gc, 7, 0))), ("6.0's register write", six)] {
        assert!(with(&r, SDMA0, &w).is_err(), "{what} passed");
    }
    let mut w = Vec::new();
    sdma::indirect(&mut w, 0, 0x1_0000_0000, 16, 0).unwrap();
    assert!(with(&r, SDMA0, &w).is_err(), "an IB in VMID 0");
}

#[test]
fn a_cp_rings_room_counts_the_read_pointer_over_its_32_bit_wrap() {
    let ring = crate::rdna4::ringops::RING_DW;
    assert_eq!(jobring::free_dw(0x500, 0x500), ring);
    assert_eq!(jobring::free_dw(0x1_0000_0010, 0xFFFF_FFF0), ring - 0x20);
    assert_eq!(jobring::free_dw(0x5_0000_0800, 0x0000_0000), 0, "the whole ring in flight");
    assert_eq!(jobring::free_dw(0x900, 0x0), 0, "a read pointer behind the ring's size is garbage: no room");
    assert_eq!(jobring::free_dw(0x500, 0x600), 0, "a read pointer ahead of the write pointer: no room");
    // Two of the largest frames fill the ring exactly, a third never fits.
    assert_eq!(2 * jobframe::MAX_DW, ring);
}

#[test]
fn a_fence_counts_as_signalled_over_the_32_bit_wrap() {
    assert!(jobring::ended(5, 5) && jobring::ended(6, 5) && !jobring::ended(4, 5));
    assert!(jobring::ended(1, u32::MAX) && jobring::ended(0, u32::MAX - 1) && !jobring::ended(u32::MAX, 1));
}

#[test]
fn an_entity_lands_on_linuxs_rings_for_its_priority_and_the_least_busy_one() {
    assert_eq!(jobpick::candidates(AMDGPU_HW_IP_GFX, SchedPriority::High), &[GFX]);
    assert_eq!(jobpick::candidates(AMDGPU_HW_IP_COMPUTE, SchedPriority::High), &[COMP_HIGH]);
    assert_eq!(jobpick::candidates(AMDGPU_HW_IP_COMPUTE, SchedPriority::Normal), &[1, 2, 3]);
    assert_eq!(jobpick::candidates(AMDGPU_HW_IP_DMA, SchedPriority::Normal), &[SDMA0]);
    assert!(jobpick::candidates(3, SchedPriority::Normal).is_empty(), "UVD has no ring here");
    let normal = jobpick::candidates(AMDGPU_HW_IP_COMPUTE, SchedPriority::Normal);
    // A tie goes to the first of the list (comp_1.1.0), then the least busy, never a ring that stopped.
    assert_eq!(jobpick::best(normal, |_| true, |_| 0), Some(1));
    assert_eq!(jobpick::best(normal, |_| true, |r| if r == 1 { 1 } else { 0 }), Some(2));
    assert_eq!(jobpick::best(normal, |r| r != 1, |_| 0), Some(2));
    assert_eq!(jobpick::best(normal, |_| false, |_| 0), None);
}

#[test]
fn the_watch_is_linuxs_two_seconds_with_two_jobs_in_flight() {
    let c = jobring::watch_cfg("comp_1.0.1", amdgpu_fmt::ring::Kind::Gfx, 0x300);
    assert_eq!((c.timeout_us, c.max_in_flight, c.size_dw, c.start), (2_000_000, 2, 2048, 0x300));
    assert_eq!((TIMEOUT_US, CREDIT), (2_000_000, 2));
    assert!(!c.kill_waves && c.queue == amdgpu_fmt::watch::QueueReset::None, "no recovery of any kind (Georg 20.11.)");
    // The 780M's classes stay as they were.
    assert_eq!(amdgpu_fmt::watch::TimeoutClass::Compute.linux_us(), 60_000_000);
}

/// One refusal per arm of `check_cp`'s list: each packet kind a kernel frame may carry, made to name what its job
/// may not (an unlisted opcode, memory or a register that is not the job's, the PFP on compute, IB control bits).
#[test]
fn every_kind_of_cp_packet_naming_what_its_job_may_not_is_refused() {
    use amdgpu_fmt::pm4::{self, RegSpace, dst_sel};
    let r = regs();
    let dw = |reg| r.n.byte(reg).unwrap() / 4;
    let scratch = dw(rdna4_core::gc12cp::SCRATCH_REG0);
    let (done, req) = r.hdp;
    let k = KERNEL_QUEUES[COMP_HIGH];
    let bit = rdna4_core::gc12ring::hdp_flush_mask(false, k.pipe).0;
    let elsewhere: u64 = 0xFF_0000_2000;
    let b = |f: &dyn Fn(&mut Vec<u32>)| {
        let mut w = Vec::new();
        f(&mut w);
        w
    };
    // The same HDP flush the frame makes passes on engine 0; the cases below differ from it in one field.
    assert_eq!(with(&r, COMP_HIGH, &b(&|w| gfx12::hdp_flush(w, 0, req, done, bit).unwrap())), Ok(()));
    assert_eq!(with(&r, COMP_HIGH, &b(&|w| gfx12::ib_compute(w, 0x1_0000_0000, 16, 7).unwrap())), Ok(()));
    assert_eq!(with(&r, GFX, &b(&|w| gfx12::ib_gfx(w, 0x1_0000_0000, 16, 7).unwrap())), Ok(()));
    let cases: [(&str, usize, Vec<u32>); 14] = [
        ("an unlisted opcode (EVENT_WRITE)", COMP_HIGH, std::vec![pm4::packet3(pm4::op::EVENT_WRITE, 0), 0]),
        ("WRITE_DATA to memory, even the ring's fence slot", COMP_HIGH, b(&|w| pm4::write_data(w, dst_sel::MEM, FENCE, pm4::WR_CONFIRM, &[1]).unwrap())),
        ("SET_SH_REG", COMP_HIGH, b(&|w| pm4::set_reg(w, RegSpace::Sh, RegSpace::Sh.start() + 4, &[1]).unwrap())),
        ("SET_CONFIG_REG", GFX, b(&|w| pm4::set_reg(w, RegSpace::Config, RegSpace::Config.start() + 4, &[1]).unwrap())),
        ("COND_EXEC on memory that is not the ring's", COMP_HIGH, b(&|w| pm4::cond_exec(w, elsewhere, 4).unwrap())),
        ("WAIT_REG_MEM on memory that is not the ring's", COMP_HIGH, b(&|w| gfx12::wait_reg_mem(w, 0, true, 0, elsewhere as u32, (elsewhere >> 32) as u32, 1, !0, 4).unwrap())),
        ("WAIT_REG_MEM on an unlisted register", COMP_HIGH, b(&|w| gfx12::wait_reg_mem(w, 0, false, 0, scratch, 0, 1, !0, 4).unwrap())),
        ("the HDP flush with another ring's bit", COMP_HIGH, b(&|w| gfx12::hdp_flush(w, 0, req, done, bit << 1).unwrap())),
        ("the HDP flush on the PFP of a compute ring", COMP_HIGH, b(&|w| gfx12::hdp_flush(w, 1, req, done, bit).unwrap())),
        ("a compute IB without VALID", COMP_HIGH, b(&|w| gfx12::ib_gfx(w, 0x1_0000_0000, 16, 7).unwrap())),
        ("a gfx IB with VALID", GFX, b(&|w| gfx12::ib_compute(w, 0x1_0000_0000, 16, 7).unwrap())),
        ("an IB with preemption enabled", COMP_HIGH, b(&|w| pm4::indirect_buffer(w, 0x1_0000_0000, 16, 7, false, pm4::IB_VALID | 1 << 21).unwrap())),
        ("an IB with PRE_RESUME", GFX, b(&|w| pm4::indirect_buffer(w, 0x1_0000_0000, 16, 7, false, 1 << 30).unwrap())),
        ("INDIRECT_BUFFER_CNST", GFX, b(&|w| pm4::indirect_buffer(w, 0x1_0000_0000, 16, 7, true, 0).unwrap())),
    ];
    for (what, ring, w) in cases {
        assert!(with(&r, ring, &w).is_err(), "{what} passed");
    }
}

/// One refusal per arm of `check_sdma`'s list.
#[test]
fn every_kind_of_sdma_packet_naming_what_its_job_may_not_is_refused() {
    let r = regs();
    let dw = |reg| r.n.byte(reg).unwrap() / 4;
    let scratch = dw(rdna4_core::gc12cp::SCRATCH_REG0);
    let (done, req) = r.hdp;
    let bit = rdna4_core::sdma7::hdp_flush_bit(0);
    let elsewhere: u64 = 0xFF_0000_2000;
    let b = |f: &dyn Fn(&mut Vec<u32>)| {
        let mut w = Vec::new();
        f(&mut w);
        w
    };
    let poll = |hdp_flush: bool, mem: bool, addr_lo: u32, addr_hi: u32, reference: u32| {
        let p = sdma::PollRegMem { hdp_flush, mem, function: 3, addr_lo, addr_hi, reference, mask: if hdp_flush { reference } else { !0 }, interval: 10, retry: 0xFFF };
        b(&|w| sdma::poll_regmem(w, &p).unwrap())
    };
    assert_eq!(with(&r, SDMA0, &poll(true, false, done << 2, req << 2, bit)), Ok(()), "the frame's own HDP flush");
    let cases: [(&str, Vec<u32>); 8] = [
        ("a FENCE into memory that is not the ring's", b(&|w| sdma::fence(w, elsewhere, 5).unwrap())),
        ("COND_EXE on memory that is not the ring's", b(&|w| sdma::cond_exe(w, elsewhere, 1, 0).unwrap())),
        ("POLL_REGMEM on memory that is not the ring's", poll(false, true, elsewhere as u32, (elsewhere >> 32) as u32, 1)),
        ("POLL_REGMEM on an unlisted register", poll(false, false, scratch << 2, 0, 1)),
        ("the HDP flush with another engine's bit", poll(true, false, done << 2, req << 2, rdna4_core::sdma7::hdp_flush_bit(1))),
        ("the HDP flush with its registers swapped", poll(true, false, req << 2, done << 2, bit)),
        ("a COPY", b(&|w| sdma7::copy_linear(w, 0x1_0000_0000, 0x1_0000_1000, 64).unwrap())),
        ("a WRITE", b(&|w| sdma::write_linear(w, FENCE, &[1]).unwrap())),
    ];
    for (what, w) in cases {
        assert!(with(&r, SDMA0, &w).is_err(), "{what} passed");
    }
}
