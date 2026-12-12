//! GX-10 wave 46 (JB): the card's engines with a client's IBs (`Engine::run_client_ibs`): inside an IB the ring's
//! own packet lists do not hold, a register write is the privileged write the card stops at, and the ring's frame
//! is held to the lists as before.

use std::vec::Vec;

use super::limits;
use crate::bus::SimMem;
use crate::sim::{Engine, Event, Hang, Isa, Stop};
use crate::{gfx12, pm4, ring, sdma, sdma7};

const RING: u64 = 0x10_0000;
const BUF: u64 = 0x20_0000;
const IB: u64 = 0x30_0000;
const VMID: u8 = 7;
/// A register the bus models (so a write reaching it would show), in the config space.
const REG: u32 = 0x2100;

fn engine(isa: Isa, mem: &mut SimMem) -> Engine {
    mem.map(0, RING, 1024 * 4).unwrap();
    mem.map(VMID, IB, 0x1000).unwrap();
    mem.map(VMID, BUF, 0x1000).unwrap();
    mem.set_reg(REG, 0x1111);
    let mut e = Engine::new(isa, RING, 1024, 0, limits()).unwrap();
    match isa {
        Isa::Pm4 => e.speak_gfx12(gfx12::Gfx12Ring::Compute),
        Isa::Sdma => e.speak_sdma7(),
    }
    e.run_client_ibs();
    e
}

/// The ring calls `ib` in the client's VMID.
fn call(mem: &mut SimMem, e: &mut Engine, isa: Isa, ib: &[u32]) -> crate::sim::Report {
    mem.poke_dwords(VMID, IB, ib).unwrap();
    let mut v = Vec::new();
    match isa {
        Isa::Pm4 => gfx12::ib_compute(&mut v, IB, ib.len() as u32, VMID).unwrap(),
        Isa::Sdma => sdma::indirect(&mut v, VMID, IB, ib.len() as u32, 0).unwrap(),
    }
    mem.poke_dwords(0, RING, &v).unwrap();
    e.run(mem, v.len() as u64)
}

#[test]
fn a_clients_state_packets_run_where_the_rings_list_would_halt() {
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Pm4, &mut mem);
    let mut ib = Vec::new();
    // radeonsi's state for a dispatch: none of these is a packet the kernel's compute ring writes.
    ib.extend_from_slice(&[pm4::packet3(pm4::op::SET_SH_REG, 1), 0x10, 5]);
    ib.extend_from_slice(&[pm4::packet3(pm4::op::SET_CONTEXT_REG, 1), 0x20, 6]);
    ib.extend_from_slice(&[pm4::packet3(pm4::op::EVENT_WRITE, 0), 0]);
    gfx12::ib_test(&mut ib, BUF).unwrap();
    let rep = call(&mut mem, &mut e, Isa::Pm4, &ib);
    assert_eq!(rep.stop, Stop::Idle, "{:?}", rep.events);
    assert_eq!(mem.peek_u32(VMID, BUF), Some(gfx12::RING_TEST_VALUE));
    assert!(!rep.events.iter().any(|x| matches!(x, Event::RegWrite { .. })), "user state reached the bus: {:?}", rep.events);
}

/// radeonsi's GFX 12 state packets, as its first IB on the fake card has them (dword 5 of its first
/// gfx IB: SET_UCONFIG_REG_PAIRS with two pairs; 0xEF with 0xfff), run as no-effect work in a client's IB and still
/// halt the kernel's own ring.
#[test]
fn radeonsis_gfx12_state_packets_run_in_a_clients_ib_and_never_on_the_ring() {
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Pm4, &mut mem);
    let mut ib = Vec::new();
    ib.extend_from_slice(&[0xc003be00, 0x380, 0x0100_2000, 0x381, 0x80]);
    ib.extend_from_slice(&[pm4::packet3(gfx12::SET_CONTEXT_REG_PAIRS, 1), 0x20, 6]);
    ib.extend_from_slice(&[pm4::packet3(gfx12::SET_SH_REG_PAIRS, 3), 0x10, 5, 0x11, 7]);
    ib.extend_from_slice(&[0xc000ef00, 0xfff]);
    gfx12::ib_test(&mut ib, BUF).unwrap();
    let rep = call(&mut mem, &mut e, Isa::Pm4, &ib);
    assert_eq!(rep.stop, Stop::Idle, "{:?}", rep.events);
    assert_eq!(mem.peek_u32(VMID, BUF), Some(gfx12::RING_TEST_VALUE));
    assert_eq!(rep.events.iter().filter(|x| matches!(x, Event::NoEffect { .. })).count(), 4, "{:?}", rep.events);
    assert!(!rep.events.iter().any(|x| matches!(x, Event::RegWrite { .. })), "user state reached the bus: {:?}", rep.events);
    for op in gfx12::CLIENT_STATE_OPCODES {
        assert!(!gfx12::emitted_on(gfx12::Gfx12Ring::Gfx, pm4::packet3(op, 0)) && !gfx12::emitted_on(gfx12::Gfx12Ring::Compute, pm4::packet3(op, 0)), "{op:#x} on a ring");
    }
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Pm4, &mut mem);
    mem.poke_dwords(0, RING, &[0xc000ef00, 0xfff]).unwrap();
    let rep = e.run(&mut mem, 2);
    assert!(matches!(rep.stop, Stop::Hang(Hang::Unsupported { header: 0xc000ef00 })), "the ring took it: {:?}", rep.stop);
}

/// COPY_DATA, which the kernel's rings never carry on this card (the KIQ's `emit_rreg`), is a program's packet:
/// radeonsi's queries copy with it. In a client's IB a copy into memory runs (the immediate and the memory source),
/// a copy into a register is the privileged write, and the kernel's own ring still halts at it.
#[test]
fn copy_data_in_a_clients_ib_copies_into_memory_and_halts_at_a_register() {
    const COPY: u32 = 0xc004_4000;
    assert_eq!(pm4::packet3(pm4::op::COPY_DATA, 4), COPY);
    let (imm, mem_src, to_mem, to_reg) = (5u32, 1u32, 5u32 << 8, 0u32);
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Pm4, &mut mem);
    mem.poke_dwords(VMID, BUF + 0x100, &[0x0BAD_CAFE]).unwrap();
    let mut ib = std::vec![COPY, imm | to_mem, 0x1234_5678, 0, BUF as u32 + 0x40, 0];
    ib.extend_from_slice(&[COPY, mem_src | to_mem, BUF as u32 + 0x100, 0, BUF as u32 + 0x44, 0]);
    gfx12::ib_test(&mut ib, BUF).unwrap();
    let rep = call(&mut mem, &mut e, Isa::Pm4, &ib);
    assert_eq!(rep.stop, Stop::Idle, "{:?}", rep.events);
    assert_eq!((mem.peek_u32(VMID, BUF + 0x40), mem.peek_u32(VMID, BUF + 0x44)), (Some(0x1234_5678), Some(0x0BAD_CAFE)));
    assert_eq!(mem.peek_u32(VMID, BUF), Some(gfx12::RING_TEST_VALUE));
    // Into a register: halted there, the register untouched, nothing behind it ran.
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Pm4, &mut mem);
    let mut ib = std::vec![COPY, imm | to_reg, 0x2222, 0, REG, 0];
    gfx12::ib_test(&mut ib, BUF).unwrap();
    let rep = call(&mut mem, &mut e, Isa::Pm4, &ib);
    assert!(matches!(rep.stop, Stop::Hang(Hang::BadField { what: "a register write from a client IB", .. })), "{:?}", rep.stop);
    assert!(rep.events.iter().any(|x| matches!(x, Event::RegWrite { reg: REG, value: 0x2222, modelled: false })), "{:?}", rep.events);
    assert_eq!((mem.reg(REG), mem.peek_u32(VMID, BUF)), (Some(0x1111), Some(0)));
    // On the kernel's ring it is still the KIQ's packet.
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Pm4, &mut mem);
    mem.poke_dwords(0, RING, &[COPY, imm | to_mem, 1, 0, BUF as u32, 0]).unwrap();
    assert_eq!(e.run(&mut mem, 6).stop, Stop::Hang(Hang::Unsupported { header: COPY }));
}

#[test]
fn a_register_write_in_a_clients_ib_halts_there_and_never_reaches_the_bus() {
    for kind in ["write_data", "write_wait", "config"] {
        let mut mem = SimMem::new();
        let mut e = engine(Isa::Pm4, &mut mem);
        let mut ib = Vec::new();
        match kind {
            "write_data" => gfx12::frame::wreg(&mut ib, gfx12::Gfx12Ring::Compute, REG, 0x2222),
            "write_wait" => gfx12::frame::reg_write_reg_wait(&mut ib, gfx12::Gfx12Ring::Compute, REG, REG + 1, 0x2222, 1).unwrap(),
            _ => ib.extend_from_slice(&[pm4::packet3(pm4::op::SET_CONFIG_REG, 1), REG - pm4::RegSpace::Config.start(), 0x2222]),
        }
        // Behind it a write the halt must keep from running.
        gfx12::ib_test(&mut ib, BUF).unwrap();
        let rep = call(&mut mem, &mut e, Isa::Pm4, &ib);
        assert!(matches!(rep.stop, Stop::Hang(Hang::BadField { what: "a register write from a client IB", .. })), "{kind}: {:?}", rep.stop);
        assert!(rep.events.iter().any(|x| matches!(x, Event::RegWrite { modelled: false, value: 0x2222, .. })), "{kind}: {:?}", rep.events);
        assert_eq!(mem.reg(REG), Some(0x1111), "{kind}: the write reached the bus");
        assert_eq!(mem.peek_u32(VMID, BUF), Some(0), "{kind}: a packet behind the halt ran");
    }
}

#[test]
fn the_rings_own_frame_still_writes_registers_and_a_ce_packet_still_halts_an_ib() {
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Pm4, &mut mem);
    let mut v = Vec::new();
    gfx12::frame::wreg(&mut v, gfx12::Gfx12Ring::Compute, REG, 0x3333);
    mem.poke_dwords(0, RING, &v).unwrap();
    assert_eq!(e.run(&mut mem, v.len() as u64).stop, Stop::Idle);
    assert_eq!(mem.reg(REG), Some(0x3333), "the kernel's frame writes its register");
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Pm4, &mut mem);
    let ce = pm4::packet3(gfx12::CE_OPCODES[0], 0);
    let rep = call(&mut mem, &mut e, Isa::Pm4, &[ce, 0]);
    assert_eq!(rep.stop, Stop::Hang(Hang::Unsupported { header: ce }));
}

#[test]
fn an_srbm_write_in_a_clients_sdma_ib_halts_the_engine() {
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Sdma, &mut mem);
    let mut ib = Vec::new();
    sdma7::frame::wreg(&mut ib, REG, 0x4444).unwrap();
    sdma::write_linear(&mut ib, BUF, &[0x55]).unwrap();
    ring::pad_ib(ring::Kind::Sdma { burst_nop: true }, &mut ib, ring::SDMA_IB_ALIGN_DW).unwrap();
    let rep = call(&mut mem, &mut e, Isa::Sdma, &ib);
    assert!(matches!(rep.stop, Stop::Hang(Hang::BadField { what: "a register write from a client IB", .. })), "{:?}", rep.stop);
    assert_eq!((mem.reg(REG), mem.peek_u32(VMID, BUF)), (Some(0x1111), Some(0)));
    // A copy of the client's own runs.
    let mut mem = SimMem::new();
    let mut e = engine(Isa::Sdma, &mut mem);
    let mut ib = Vec::new();
    sdma::write_linear(&mut ib, BUF, &[0x55]).unwrap();
    ring::pad_ib(ring::Kind::Sdma { burst_nop: true }, &mut ib, ring::SDMA_IB_ALIGN_DW).unwrap();
    assert_eq!(call(&mut mem, &mut e, Isa::Sdma, &ib).stop, Stop::Idle);
    assert_eq!(mem.peek_u32(VMID, BUF), Some(0x55));
}
