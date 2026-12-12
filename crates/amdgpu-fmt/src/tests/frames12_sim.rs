//! Wave 45, item FR: the GFX 12 and SDMA 7 engines run the job frames: the flush's registers are written and its
//! acknowledgement polled, the IB runs in its VMID, the fences land and each raises its interrupt; a packet Linux
//! never sends to that kind of ring halts the engine at it.

use std::vec::Vec;

use super::frames12::{COND_AT, CTX0_HI, CTX0_LO, ENG0_ACK, ENG0_REQ, FENCE_AT, HDP_DONE, HDP_REQ, LUT, PD, gfx, job, now, req, sdma};
use super::limits;
use crate::bus::SimMem;
use crate::gfx12::{self, Gfx12Ring};
use crate::jobframe::{self, Ib, Job, RingFuncs};
use crate::sdma;
use crate::sim::{Engine, Event, Hang, IntSrc, Isa, Report, Stop, WaitOn};

const RING: u64 = 0x10_0000;
const RING_DW: u64 = 2048;
const IB_VA: u64 = 0x1_0000_1000;
const DST_VA: u64 = 0x1_0000_1800;
const UF: u64 = 0x2_0000_0100;

fn mem(vmid: u8, inv_eng: u32) -> SimMem {
    let mut m = SimMem::new();
    m.map(0, RING, RING_DW as usize * 4).unwrap();
    m.map(0, FENCE_AT & !0xFFF, 0x1000).unwrap();
    m.map(0, UF & !0xFFF, 0x1000).unwrap();
    m.map(vmid, IB_VA, 0x1000).unwrap();
    m.poke(0, COND_AT, &1u32.to_le_bytes()).unwrap();
    // The hub acknowledges what is requested, NBIF flushes what is asked.
    m.mirror(ENG0_REQ + inv_eng, ENG0_ACK + inv_eng);
    m.mirror(HDP_REQ, HDP_DONE);
    m
}

fn run(m: &mut SimMem, e: &mut Engine, at: u64, words: &[u32]) -> Report {
    m.poke_dwords(0, RING + (at % RING_DW) * 4, words).unwrap();
    e.run(m, at + words.len() as u64)
}

fn eops(r: &Report, src: IntSrc) -> usize {
    r.events.iter().filter(|e| matches!(e, Event::Interrupt { src: s, .. } if *s == src)).count()
}

fn cp(ring: Gfx12Ring) -> Engine {
    let mut e = Engine::new(Isa::Pm4, RING, RING_DW, 0x200, limits()).unwrap();
    e.speak_gfx12(ring);
    e
}

fn ib_job(vmid: u8, ibs: &[Ib]) -> Job<'_> {
    Job { ctx: 1, flush: Some(PD), pasid: Some(9), user_fence: Some((UF, 0x77)), ..job(vmid, ibs) }
}

#[test]
fn both_command_processor_rings_run_their_frame_with_the_flush_and_two_fences() {
    for (ring, eng, vmid) in [(Gfx12Ring::Gfx, 0, 3u8), (Gfx12Ring::Compute, 4, 7)] {
        let mut m = mem(vmid, eng);
        let mut ib = Vec::new();
        gfx12::ib_test(&mut ib, DST_VA).unwrap();
        m.poke_dwords(vmid, IB_VA, &ib).unwrap();
        let ibs = [Ib { addr: IB_VA, len_dw: ib.len() as u32 }];
        let f = jobframe::schedule(&gfx(ring, eng, 1), &now(0x200, 10, 0), &ib_job(vmid, &ibs)).unwrap();
        // The frame's pipeline sync waits for the ring's last fence: the jobs before it are done.
        m.poke(0, FENCE_AT, &10u32.to_le_bytes()).unwrap();
        let mut e = cp(ring);
        let rep = run(&mut m, &mut e, 0x200, &f.words);
        assert_eq!(rep.stop, Stop::Idle, "{ring:?} {:?}", rep.events);
        let v = u32::from(vmid);
        assert_eq!((m.reg(CTX0_LO + 2 * v), m.reg(CTX0_HI + 2 * v), m.reg(ENG0_REQ + eng), m.reg(LUT + v)), (Some(0xF7DF_F001), Some(3), Some(req(v)), Some(9)), "{ring:?}");
        assert_eq!((m.peek_u32(vmid, DST_VA), m.peek_u32(0, FENCE_AT), m.peek_u64(0, UF)), (Some(0xDEAD_BEEF), Some(12), Some(0x77)), "{ring:?}");
        // The VM fence and the job fence: two end-of-pipe interrupts, as the trace counts two per VM job.
        assert_eq!(eops(&rep, IntSrc::EndOfPipe), 2, "{ring:?}");
        assert!(rep.events.iter().any(|x| matches!(x, Event::Ib { vmid: w, .. } if *w == vmid)));
        assert_eq!(e.rptr(), f.after.wptr);
    }
}

#[test]
fn an_sdma_frame_runs_with_its_flush_its_ib_in_the_vmid_and_one_trap_per_fence() {
    for (burst, at) in [(true, 0x40), (false, 0x43), (true, 0x47)] {
        let (vmid, eng) = (2u8, 9);
        let mut m = mem(vmid, eng);
        let mut ib = Vec::new();
        sdma::write_linear(&mut ib, DST_VA, &[0xC0DE_0001]).unwrap();
        crate::ring::pad_ib(crate::ring::Kind::Sdma { burst_nop: burst }, &mut ib, 8).unwrap();
        m.poke_dwords(vmid, IB_VA, &ib).unwrap();
        let ibs = [Ib { addr: IB_VA, len_dw: ib.len() as u32 }];
        let f = jobframe::schedule(&sdma(burst, eng), &now(at, 30, 0), &ib_job(vmid, &ibs)).unwrap();
        m.poke(0, FENCE_AT, &30u32.to_le_bytes()).unwrap();
        let mut e = Engine::new(Isa::Sdma, RING, RING_DW, at, limits()).unwrap();
        e.speak_sdma7();
        let rep = run(&mut m, &mut e, at, &f.words);
        assert_eq!(rep.stop, Stop::Idle, "{at:#x} {:?}", rep.events);
        assert_eq!((m.reg(CTX0_LO + 4), m.reg(CTX0_HI + 4), m.reg(ENG0_REQ + eng), m.reg(LUT + 2)), (Some(0xF7DF_F001), Some(3), Some(req(2)), Some(9)));
        assert_eq!((m.peek_u32(vmid, DST_VA), m.peek_u32(0, FENCE_AT), m.peek_u64(0, UF)), (Some(0xC0DE_0001), Some(32), Some(0x77)));
        assert_eq!(eops(&rep, IntSrc::Trap), 2);
        assert_eq!(rep.events.iter().filter(|x| matches!(x, Event::HdpFlush)).count(), 1);
    }
}

#[test]
fn without_the_hubs_answer_the_engine_waits_at_the_flush_and_runs_no_ib() {
    // No acknowledgement: the request lands, the ack register is not modelled.
    let mut m = SimMem::new();
    m.map(0, RING, RING_DW as usize * 4).unwrap();
    m.map(0, FENCE_AT & !0xFFF, 0x1000).unwrap();
    m.poke(0, COND_AT, &1u32.to_le_bytes()).unwrap();
    m.poke(0, FENCE_AT, &10u32.to_le_bytes()).unwrap();
    let ibs = [Ib { addr: IB_VA, len_dw: 5 }];
    let f = jobframe::schedule(&gfx(Gfx12Ring::Gfx, 0, 1), &now(0x200, 10, 0), &ib_job(3, &ibs)).unwrap();
    let mut e = cp(Gfx12Ring::Gfx);
    let rep = run(&mut m, &mut e, 0x200, &f.words);
    assert!(matches!(rep.stop, Stop::Wait(WaitOn::Reg { reg, value: None, .. }) if reg == ENG0_ACK), "{:?}", rep.stop);
    assert_eq!(m.reg(ENG0_REQ), Some(req(3)));
    assert!(!rep.events.iter().any(|x| matches!(x, Event::Ib { .. } | Event::Interrupt { .. })));
}

#[test]
fn a_cond_exe_slot_of_0_skips_both_halves_of_the_frame() {
    for ring in [Gfx12Ring::Gfx, Gfx12Ring::Compute] {
        let mut m = mem(3, 0);
        m.poke(0, COND_AT, &0u32.to_le_bytes()).unwrap();
        m.poke(0, FENCE_AT, &10u32.to_le_bytes()).unwrap();
        let mut ib = Vec::new();
        gfx12::ib_test(&mut ib, DST_VA).unwrap();
        m.poke_dwords(3, IB_VA, &ib).unwrap();
        let ibs = [Ib { addr: IB_VA, len_dw: 5 }];
        let f = jobframe::schedule(&gfx(ring, 0, 1), &now(0x200, 10, 0), &ib_job(3, &ibs)).unwrap();
        let rep = run(&mut m, &mut cp(ring), 0x200, &f.words);
        let skips = rep.events.iter().filter(|x| matches!(x, Event::CondSkip { .. })).count();
        if ring == Gfx12Ring::Gfx {
            // Each count reaches exactly to its half's end: nothing of either half ran.
            assert_eq!((rep.stop, skips, m.peek_u32(0, FENCE_AT), eops(&rep, IntSrc::EndOfPipe)), (Stop::Idle, 2, Some(10), 0));
        } else {
            // A compute ring has no conditional execution: the slot does not matter.
            assert_eq!((skips, m.peek_u32(0, FENCE_AT)), (0, Some(12)));
        }
    }
    let mut m = mem(2, 9);
    m.poke(0, COND_AT, &0u32.to_le_bytes()).unwrap();
    let f = jobframe::schedule(&sdma(true, 9), &now(0, 1, 0), &ib_job(2, &[Ib { addr: IB_VA, len_dw: 8 }])).unwrap();
    let mut e = Engine::new(Isa::Sdma, RING, RING_DW, 0, limits()).unwrap();
    e.speak_sdma7();
    let rep = run(&mut m, &mut e, 0, &f.words);
    assert_eq!((rep.stop, m.peek_u32(0, FENCE_AT), eops(&rep, IntSrc::Trap)), (Stop::Idle, Some(0), 0));
}

#[test]
fn a_packet_linux_never_sends_to_that_ring_halts_it_there() {
    let g = gfx(Gfx12Ring::Gfx, 0, 1);
    let mut cases: Vec<(Gfx12Ring, Vec<u32>, bool)> = Vec::new();
    // The gfx ring's own packets on a compute ring: COND_EXEC, CONTEXT_CONTROL, PFP_SYNC_ME (unlisted there).
    let mut v = Vec::new();
    g.init_cond_exec(&mut v, COND_AT).unwrap();
    cases.push((Gfx12Ring::Compute, v, true));
    let mut v = Vec::new();
    g.cntxcntl(&mut v, true);
    cases.push((Gfx12Ring::Compute, v, true));
    let mut v = Vec::new();
    gfx12::pfp_sync_me(&mut v);
    cases.push((Gfx12Ring::Compute, v, true));
    // A gfx IB on compute, a compute IB on gfx, the PFP named on compute (a field Linux never sets there).
    let mut v = Vec::new();
    gfx12::ib_gfx(&mut v, IB_VA, 4, 1).unwrap();
    cases.push((Gfx12Ring::Compute, v, false));
    let mut v = Vec::new();
    gfx12::ib_compute(&mut v, IB_VA, 4, 1).unwrap();
    cases.push((Gfx12Ring::Gfx, v, false));
    let mut v = Vec::new();
    gfx12::frame::wreg(&mut v, Gfx12Ring::Gfx, CTX0_LO, 1);
    cases.push((Gfx12Ring::Compute, v, false));
    let mut v = Vec::new();
    gfx12::frame::reg_write_reg_wait(&mut v, Gfx12Ring::Gfx, ENG0_REQ, ENG0_ACK, 1, 1).unwrap();
    cases.push((Gfx12Ring::Compute, v, false));
    for (ring, words, unlisted) in cases {
        let mut m = mem(1, 0);
        let mut e = cp(ring);
        let rep = run(&mut m, &mut e, 0x200, &words);
        match rep.stop {
            Stop::Hang(Hang::Unsupported { header }) if unlisted => assert_eq!(header, words[0]),
            Stop::Hang(Hang::BadField { header, .. }) if !unlisted => assert_eq!(header, words[0]),
            s => panic!("{ring:?} {:#x}: {s:?}", words[0]),
        }
        assert_eq!(e.rptr(), 0x200, "the read pointer stays at the packet");
    }
    // SDMA 7: 6.0's SRBM_WRITE (byte enables, a dword number) and a register write not on a dword.
    for words in [{
        let mut v = Vec::new();
        sdma::srbm_write(&mut v, CTX0_LO, 1).unwrap();
        v
    }, std::vec![crate::sdma7::frame::WREG, (CTX0_LO << 2) | 2, 1]] {
        let mut m = mem(1, 0);
        let mut e = Engine::new(Isa::Sdma, RING, RING_DW, 0, limits()).unwrap();
        e.speak_sdma7();
        let rep = run(&mut m, &mut e, 0, &words);
        assert!(matches!(rep.stop, Stop::Hang(Hang::BadField { .. })), "{:?}", rep.stop);
        assert_eq!(m.reg(CTX0_LO), None);
    }
    // 7.0's form on a 6.0 engine lands four times too far: the reason 6.0's packet is not reused.
    let mut m = mem(1, 0);
    let mut e = Engine::new(Isa::Sdma, RING, RING_DW, 0, limits()).unwrap();
    let mut v = Vec::new();
    crate::sdma7::frame::wreg(&mut v, CTX0_LO, 5).unwrap();
    assert_eq!(run(&mut m, &mut e, 0, &v).stop, Stop::Idle);
    assert_eq!((m.reg(CTX0_LO), m.reg((CTX0_LO << 2) & 0x3FFFF)), (None, Some(5)));
}
